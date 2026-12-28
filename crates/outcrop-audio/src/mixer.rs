//! What the audio thread does: starts sounds, keeps each as loud and as far to one side as where
//! the listener is calls for, and stops the least audible when there are too many.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use glam::DVec3;
use kira::backend::Backend;
use kira::sound::PlaybackState;
use kira::sound::static_sound::StaticSoundHandle;
use kira::{AudioManager, Decibels, Panning, Tween};

use crate::bank::Bank;
use crate::mix::{distance_gain, loop_reach, panning, reach};
use crate::voices::{MAX_VOICES, Voices};
use crate::{Command, Group, Listener, Loop, SoundId, Volumes};

/// What is quieter than this, -60 dB, is not heard: kira takes it for silence.
const AUDIBLE: f32 = 0.001;
/// How far the pitch of a sound in the world varies from one time to the next.
const PITCH: f64 = 0.06;

/// A change that comes with the movement of the listener.
const FOLLOW: Duration = Duration::from_millis(40);
/// A loop that comes or goes.
const FADE: Duration = Duration::from_millis(400);
/// A voice that has to make room.
const DROP: Duration = Duration::from_millis(15);
/// Everything, when the world that is heard goes away.
pub const HUSH: Duration = Duration::from_millis(60);

fn over(duration: Duration) -> Tween {
    Tween {
        duration,
        ..Tween::default()
    }
}

fn decibels(gain: f32) -> Decibels {
    if gain <= AUDIBLE {
        Decibels::SILENCE
    } else {
        Decibels(20.0 * gain.log10())
    }
}

/// How loud a sound is heard, and how far to a side.
fn heard(
    listener: &Listener,
    volumes: &Volumes,
    id: SoundId,
    at: Option<DVec3>,
    level: f32,
) -> (f32, f32) {
    let volume = volumes.amplitude(id.group());
    let gain = level.clamp(0.0, 1.0) * volume * distance_gain(listener, at, reach(id));
    // `clamp` keeps what is no number.
    let gain = if gain.is_finite() { gain } else { 0.0 };
    (gain, panning(listener, at))
}

struct Voice {
    handle: StaticSoundHandle,
    id: SoundId,
    at: Option<DVec3>,
    level: f32,
    /// As it was last told to kira.
    gain: f32,
    pan: f32,
}

#[derive(Default)]
struct Looped {
    level: f32,
    at: Option<DVec3>,
    /// While it plays.
    handle: Option<StaticSoundHandle>,
    gain: f32,
    pan: f32,
}

pub struct Mixer<B: Backend> {
    /// The open device. Without one, what is to go on is kept, and nothing is played.
    manager: Option<AudioManager<B>>,
    bank: Bank,
    volumes: Arc<Volumes>,
    listener: Listener,
    voices: Voices<Voice>,
    /// In the order of [`Loop::ALL`].
    loops: [Looped; Loop::ALL.len()],
    /// Which variant of each sound was heard last.
    last: HashMap<SoundId, usize>,
    random: u64,
}

impl<B: Backend> Mixer<B> {
    pub fn new(bank: Bank, volumes: Arc<Volumes>) -> Self {
        Self {
            manager: None,
            bank,
            volumes,
            listener: Listener::default(),
            voices: Voices::new(),
            loops: Default::default(),
            last: HashMap::new(),
            random: 0x2545_F491_4F6C_DD1D,
        }
    }

    /// Plays on `manager` from now on. The loops take up where they were.
    pub fn connect(&mut self, manager: AudioManager<B>) {
        self.disconnect();
        self.manager = Some(manager);
        self.follow();
    }

    /// Lets the device go, and with it all that was playing.
    pub fn disconnect(&mut self) {
        self.voices.retain(|_| false);
        for looped in &mut self.loops {
            looped.handle = None;
        }
        self.manager = None;
    }

    /// The device, if one is open.
    pub fn backend(&mut self) -> Option<&mut B> {
        self.manager.as_mut().map(AudioManager::backend_mut)
    }

    /// Ends everything, softly: for when the world that was heard goes away.
    pub fn hush(&mut self) {
        while let Some(mut voice) = self.voices.over(0) {
            voice.handle.stop(over(HUSH));
        }
        for looped in &mut self.loops {
            looped.level = 0.0;
            if let Some(mut handle) = looped.handle.take() {
                handle.stop(over(HUSH));
            }
        }
    }

    pub fn handle(&mut self, command: Command) {
        match command {
            Command::Listen(listener) => {
                self.listener = listener;
                self.follow();
            }
            Command::Play { id, at, level } => self.play(id, at, level),
            Command::Loop { which, level, at } => {
                let looped = &mut self.loops[which as usize];
                looped.level = if level.is_finite() {
                    level.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                looped.at = at;
                self.follow_loop(which);
            }
            Command::Volumes => self.follow(),
            Command::Hush => self.hush(),
        }
    }

    fn forget_the_finished(&mut self) {
        self.voices
            .retain(|voice| voice.handle.state() != PlaybackState::Stopped);
    }

    fn play(&mut self, id: SoundId, at: Option<DVec3>, level: f32) {
        let (gain, pan) = heard(&self.listener, &self.volumes, id, at, level);
        let count = self.bank.variants(id).len();
        if gain <= AUDIBLE || count == 0 || self.manager.is_none() {
            return;
        }
        self.forget_the_finished();
        // Not the same one twice in a row.
        let variant = match self.last.get(&id) {
            Some(&last) if count > 1 => (last + 1 + self.below(count - 1)) % count,
            _ => self.below(count),
        };
        self.last.insert(id, variant);
        // The click of a menu always sounds the same.
        let pitch = match id {
            SoundId::Click => 1.0,
            _ => 1.0 + PITCH * (self.unit() * 2.0 - 1.0),
        };
        tracing::debug!(?id, gain, pan, "play");
        let data = self.bank.variants(id)[variant]
            .volume(decibels(gain))
            .panning(Panning(pan))
            .playback_rate(pitch);
        let limit = self.room_for_voices();
        let Some(manager) = &mut self.manager else {
            return;
        };
        let dropped = self.voices.admit(gain, limit, || {
            let handle = manager.play(data).ok()?;
            Some(Voice {
                handle,
                id,
                at,
                level,
                gain,
                pan,
            })
        });
        if let Some(mut voice) = dropped {
            voice.handle.stop(over(DROP));
        }
    }

    /// What the loops leave of the voices.
    fn room_for_voices(&self) -> usize {
        let loops = self.loops.iter().filter(|looped| looped.handle.is_some());
        MAX_VOICES - loops.count()
    }

    /// Brings everything that is playing up to date with the listener and the volumes.
    fn follow(&mut self) {
        self.forget_the_finished();
        let (listener, volumes) = (self.listener, &self.volumes);
        self.voices.update(|voice| {
            let (gain, pan) = heard(&listener, volumes, voice.id, voice.at, voice.level);
            if (gain - voice.gain).abs() > 0.002 || (gain == 0.0 && voice.gain > 0.0) {
                voice.handle.set_volume(decibels(gain), over(FOLLOW));
                voice.gain = gain;
            }
            if (pan - voice.pan).abs() > 0.01 {
                voice.handle.set_panning(Panning(pan), over(FOLLOW));
                voice.pan = pan;
            }
            gain
        });
        for which in Loop::ALL {
            self.follow_loop(which);
        }
    }

    /// Starts, adjusts or ends one loop.
    fn follow_loop(&mut self, which: Loop) {
        let looped = &self.loops[which as usize];
        let distance = distance_gain(&self.listener, looped.at, loop_reach(which));
        let gain = looped.level * self.volumes.amplitude(Group::Ambience) * distance;
        let pan = panning(&self.listener, looped.at);
        let data = self.bank.looped(which);
        let looped = &mut self.loops[which as usize];
        if gain <= AUDIBLE {
            if let Some(mut handle) = looped.handle.take() {
                handle.stop(over(FADE));
            }
            return;
        }
        if let Some(handle) = &mut looped.handle {
            if (gain - looped.gain).abs() > 0.002 {
                handle.set_volume(decibels(gain), over(FOLLOW));
                looped.gain = gain;
            }
            if (pan - looped.pan).abs() > 0.01 {
                handle.set_panning(Panning(pan), over(FOLLOW));
                looped.pan = pan;
            }
            return;
        }
        let (Some(data), Some(manager)) = (data, &mut self.manager) else {
            return;
        };
        tracing::debug!(?which, gain, pan, "loop");
        let data = data
            .loop_region(..)
            .volume(decibels(gain))
            .panning(Panning(pan))
            .fade_in_tween(over(FADE));
        looped.handle = manager.play(data).ok();
        (looped.gain, looped.pan) = (gain, pan);
        let limit = self.room_for_voices();
        while let Some(mut voice) = self.voices.over(limit) {
            voice.handle.stop(over(DROP));
        }
    }

    /// Xorshift: only for variety.
    fn next_random(&mut self) -> u64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random
    }

    fn below(&mut self, count: usize) -> usize {
        (self.next_random() % count.max(1) as u64) as usize
    }

    /// From 0 up to 1.
    fn unit(&mut self) -> f64 {
        (self.next_random() >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::PI;
    use std::path::Path;

    use outcrop_content::Material;

    use super::*;
    use crate::bank::all_sounds;
    use crate::mix::NEAR;
    use crate::probe::{RATE, manager, mixer, mixer_at, render};

    const STONE: SoundId = SoundId::Break(Material::Stone);

    /// The peak of each ear over the next `seconds`.
    fn peaks<const N: usize>(mixer: &mut Mixer<crate::probe::Probe>, seconds: f64) -> [f32; N] {
        let frames = render(mixer, (seconds * f64::from(RATE)) as usize);
        std::array::from_fn(|ear| {
            frames
                .iter()
                .fold(0.0, |peak: f32, frame| peak.max(frame[ear].abs()))
        })
    }

    fn play(mixer: &mut Mixer<crate::probe::Probe>, at: Option<DVec3>) {
        mixer.handle(Command::Play {
            id: STONE,
            at,
            level: 1.0,
        });
    }

    fn listen(mixer: &mut Mixer<crate::probe::Probe>, yaw: f32) {
        let position = DVec3::ZERO;
        mixer.handle(Command::Listen(Listener { position, yaw }));
    }

    #[test]
    fn a_sound_comes_from_where_it_is() {
        let mut mixer = mixer();
        let east = Some(DVec3::new(6.0, 0.0, 0.0));
        play(&mut mixer, east);
        let [left, right] = peaks(&mut mixer, 1.0);
        assert!(right > 2.5 * left && right > 0.02, "{left} {right}");
        // Turned round, it is on the other side.
        listen(&mut mixer, PI);
        play(&mut mixer, east);
        let [left, right] = peaks(&mut mixer, 1.0);
        assert!(left > 2.5 * right && left > 0.02, "{left} {right}");
    }

    #[test]
    fn farther_is_quieter_and_out_of_reach_takes_no_voice() {
        let mut mixer = mixer();
        let mut at = |distance: f64| {
            mixer.last.clear();
            mixer.random = 1;
            play(&mut mixer, Some(DVec3::NEG_Z * distance));
            peaks::<2>(&mut mixer, 1.0)[0]
        };
        let [near, middle, far] = [2.0, 13.0, 30.0].map(&mut at);
        assert!((middle / near - 0.25).abs() < 0.03, "{near} {middle}");
        assert_eq!(far, 0.0);
        listen(&mut mixer, 0.0);
        play(&mut mixer, Some(DVec3::NEG_Z * 30.0));
        play(&mut mixer, Some(DVec3::splat(f64::NAN)));
        assert_eq!(mixer.voices.len(), 0);
    }

    #[test]
    fn a_volume_of_nothing_is_silence() {
        let mut mixer = mixer();
        for group in [Group::Master, Group::Blocks] {
            mixer.volumes.set(group, 0.0);
            play(&mut mixer, None);
            assert_eq!(peaks(&mut mixer, 0.5), [0.0, 0.0], "{group:?}");
            mixer.volumes.set(group, 1.0);
        }
        // A change while a sound plays reaches it.
        mixer.handle(Command::Loop {
            which: Loop::Cave,
            level: 1.0,
            at: None,
        });
        assert!(peaks::<2>(&mut mixer, 1.0)[0] > 0.01);
        mixer.volumes.set(Group::Ambience, 0.0);
        mixer.handle(Command::Volumes);
        let _ = peaks::<2>(&mut mixer, 1.0);
        assert_eq!(peaks(&mut mixer, 0.5), [0.0, 0.0]);
    }

    #[test]
    fn never_more_than_48_voices_and_the_nearest_are_kept() {
        let mut mixer = mixer();
        for i in 0..100 {
            // Ever farther away, then a few right here.
            play(&mut mixer, Some(DVec3::NEG_Z * (2.0 + 0.2 * f64::from(i))));
            assert!(mixer.voices.len() <= MAX_VOICES);
        }
        assert_eq!(mixer.voices.len(), MAX_VOICES);
        let farthest = |mixer: &Mixer<_>| {
            (mixer.voices.iter())
                .filter_map(|voice| voice.at)
                .fold(0.0, |far: f64, at| far.max(at.length()))
        };
        assert!((farthest(&mixer) - 11.4).abs() < 1.0e-9);
        for _ in 0..3 {
            play(&mut mixer, None);
        }
        assert_eq!(mixer.voices.len(), MAX_VOICES);
        assert!((farthest(&mixer) - 10.8).abs() < 1.0e-9);

        // The loops are among them.
        for which in Loop::ALL {
            let level = 0.5;
            mixer.handle(Command::Loop {
                which,
                level,
                at: None,
            });
        }
        assert_eq!(mixer.voices.len(), MAX_VOICES - 2);
        play(&mut mixer, None);
        assert_eq!(mixer.voices.len(), MAX_VOICES - 2);

        // When they are over, there is room again.
        let _ = peaks::<2>(&mut mixer, 1.0);
        play(&mut mixer, None);
        assert_eq!(mixer.voices.len(), 1);
    }

    #[test]
    fn a_loop_goes_on_until_it_is_turned_down_to_nothing() {
        let mut mixer = mixer();
        let water = |mixer: &mut Mixer<_>, level, at| {
            let which = Loop::Water;
            mixer.handle(Command::Loop { which, level, at });
        };
        water(&mut mixer, 1.0, Some(DVec3::new(0.0, -1.0, -3.0)));
        // Far past the three seconds of the file.
        for second in 0..8 {
            assert!(peaks::<2>(&mut mixer, 1.0)[0] > 0.01, "at {second} s");
        }
        water(&mut mixer, 0.0, None);
        let _ = peaks::<2>(&mut mixer, 1.0);
        assert_eq!(peaks(&mut mixer, 0.5), [0.0, 0.0]);
        // Hushed, it stays away until it is asked for again.
        water(&mut mixer, 1.0, None);
        play(&mut mixer, None);
        mixer.handle(Command::Hush);
        let _ = peaks::<2>(&mut mixer, 0.5);
        listen(&mut mixer, 1.0);
        assert_eq!(peaks(&mut mixer, 0.5), [0.0, 0.0]);
        assert_eq!(mixer.voices.len(), 0);
        // Out of reach is as good as off, and it comes back when the listener does.
        water(&mut mixer, 1.0, Some(DVec3::NEG_Z * 100.0));
        assert!(mixer.loops[0].handle.is_none());
        let position = DVec3::NEG_Z * 98.0;
        mixer.handle(Command::Listen(Listener { position, yaw: 0.0 }));
        assert!(mixer.loops[0].handle.is_some());
    }

    /// A device cuts off what goes beyond full scale. No sound of the pack gets there, even at
    /// its loudest: close by and to one side, where panning makes that ear louder.
    #[test]
    fn no_sound_of_the_pack_reaches_full_scale() {
        let mut mixer = mixer();
        let east = Some(DVec3::X * NEAR);
        for id in all_sounds() {
            // The click is of the menus, and has no place.
            let at = east.filter(|_| id != SoundId::Click);
            // Every variant comes up, each at some pitch.
            for _ in 0..12 {
                mixer.handle(Command::Play { id, at, level: 1.0 });
                let [_, right] = peaks(&mut mixer, 1.0);
                assert!(right > 0.05 && right < 0.99, "{id:?} peaks at {right}");
            }
        }
    }

    #[test]
    fn a_device_at_another_rate_than_the_files_plays_them_as_long_and_as_loud() {
        // The click has one variant and one pitch, and lasts 30 ms.
        let click = |rate: u32| {
            let mut mixer = mixer_at(rate);
            mixer.handle(Command::Play {
                id: SoundId::Click,
                at: None,
                level: 1.0,
            });
            let frames = render(&mut mixer, rate as usize / 2);
            let heard = |frame: &[f32; 2]| frame[0].abs() > 0.001;
            let first = frames.iter().position(heard).expect("it is heard");
            let last = frames.iter().rposition(heard).expect("it is heard");
            let seconds = (last - first) as f64 / f64::from(rate);
            let peak = frames.iter().fold(0.0, |p: f32, f| p.max(f[0].abs()));
            (seconds, peak)
        };
        let (seconds, peak) = click(RATE);
        for rate in [48_000, 44_100, 8_000] {
            let (other, other_peak) = click(rate);
            assert!((other - seconds).abs() < 0.004, "{rate}: {other} {seconds}");
            assert!(
                (other_peak / peak - 1.0).abs() < 0.3,
                "{rate}: {other_peak}"
            );
        }
    }

    #[test]
    fn without_a_device_the_loops_wait_for_one() {
        let mut mixer = mixer();
        mixer.disconnect();
        play(&mut mixer, None);
        mixer.handle(Command::Loop {
            which: Loop::Cave,
            level: 1.0,
            at: None,
        });
        assert_eq!(mixer.voices.len(), 0);
        assert!(mixer.loops.iter().all(|looped| looped.handle.is_none()));
        mixer.connect(manager(Default::default()));
        assert!(peaks::<2>(&mut mixer, 1.0)[0] > 0.01);
    }

    #[test]
    fn a_pack_without_sounds_is_silent() {
        let mut mixer = mixer();
        mixer.bank = Bank::load(&[Path::new("no/such/pack").to_owned()]);
        play(&mut mixer, None);
        mixer.handle(Command::Loop {
            which: Loop::Cave,
            level: 1.0,
            at: None,
        });
        assert_eq!(peaks(&mut mixer, 0.5), [0.0, 0.0]);
    }
}
