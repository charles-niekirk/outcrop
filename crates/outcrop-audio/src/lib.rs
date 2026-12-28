//! Positional sound on top of kira.
//!
//! [`AudioEngine`] is what the game holds. It only posts small messages to a thread of its own,
//! which opens the audio device, reads the sounds of the packs and keeps track of what is
//! playing. So the game never waits for the device, not even while it opens, and calls that are
//! made in every frame allocate nothing. Without a device, or with [`AudioEngine::silent`], all
//! calls do nothing.
//!
//! The mixing itself is kira's, in the callback of the device: that thread only ever reads the
//! samples that are in memory already, and neither allocates nor locks.

mod bank;
mod mix;
mod mixer;
mod voices;
mod wav;

#[cfg(test)]
mod allocation;
#[cfg(test)]
mod probe;

use std::fmt::Display;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread;

use glam::DVec3;
use kira::backend::Backend;
use kira::{AudioManager, AudioManagerSettings, DefaultBackend};
use outcrop_content::Material;

use bank::Bank;
use mixer::Mixer;

pub use voices::MAX_VOICES;

/// Messages that may wait for the audio thread. Far more than a frame makes; what does not fit
/// is not heard.
const QUEUE: usize = 256;

/// A sound that is played once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SoundId {
    /// A foot on a material. [`Material::None`] is silent.
    Step(Material),
    /// A block of a material coming apart.
    Break(Material),
    /// A block of a material set down.
    Place(Material),
    /// Something falling into water.
    Splash,
    /// A drop in a cave.
    Drip,
    /// What the menus click with.
    Click,
}

impl SoundId {
    /// The volume it goes by.
    pub fn group(self) -> Group {
        match self {
            Self::Step(_) | Self::Break(_) | Self::Place(_) | Self::Splash => Group::Blocks,
            Self::Drip => Group::Ambience,
            Self::Click => Group::Ui,
        }
    }
}

/// A sound that goes on for as long as it is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loop {
    /// Water nearby.
    Water,
    /// The air of a cave.
    Cave,
}

impl Loop {
    pub const ALL: [Self; 2] = [Self::Water, Self::Cave];
}

/// Volumes that can be set. [`Group::Master`] counts for every sound, along with its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Master,
    Blocks,
    Creatures,
    Ambience,
    Ui,
}

impl Group {
    pub const ALL: [Self; 5] = [
        Self::Master,
        Self::Blocks,
        Self::Creatures,
        Self::Ambience,
        Self::Ui,
    ];
}

/// Where sounds are heard from: the eye, and which way it looks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Listener {
    pub position: DVec3,
    /// Radians, as the camera's: 0 looks to -Z and it grows towards +X.
    pub yaw: f32,
}

/// What can be told to play. [`AudioEngine`] is one; tests have their own, to hear what was
/// played.
pub trait Speaker {
    /// Where the listener is now. Call once per frame.
    fn listen(&mut self, listener: Listener);
    /// Plays a sound at a place, or right in the ears with `None`. `level` scales it, from 0 to
    /// 1.
    fn play_at(&mut self, id: SoundId, at: Option<DVec3>, level: f32);
    /// Keeps a loop going at `level`, from a place or all around. At 0 it stops.
    fn set_loop(&mut self, which: Loop, level: f32, at: Option<DVec3>);
}

/// What the audio thread is told.
#[derive(Clone, Copy, Debug)]
enum Command {
    Listen(Listener),
    Play {
        id: SoundId,
        at: Option<DVec3>,
        level: f32,
    },
    Loop {
        which: Loop,
        level: f32,
        at: Option<DVec3>,
    },
    /// A volume has changed.
    Volumes,
}

/// The volumes, apart from the messages so that no change of one can be lost.
#[derive(Debug)]
struct Volumes([AtomicU32; Group::ALL.len()]);

impl Default for Volumes {
    fn default() -> Self {
        Self(std::array::from_fn(|_| AtomicU32::new(1.0f32.to_bits())))
    }
}

impl Volumes {
    fn set(&self, group: Group, level: f32) {
        let level = if level.is_finite() { level } else { 0.0 };
        self.0[group as usize].store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    fn get(&self, group: Group) -> f32 {
        f32::from_bits(self.0[group as usize].load(Ordering::Relaxed))
    }

    /// How much a sound of `group` is turned down. The ear goes by ratios, so the levels are
    /// squared: half way is a quarter of the amplitude, -12 dB.
    fn amplitude(&self, group: Group) -> f32 {
        let master = self.get(Group::Master);
        let own = match group {
            Group::Master => 1.0,
            group => self.get(group),
        };
        master * master * own * own
    }
}

/// The game's end of the sound. Cheap to call: see the [crate](self).
pub struct AudioEngine {
    volumes: Arc<Volumes>,
    /// `None` if nothing will ever be heard.
    commands: Option<SyncSender<Command>>,
}

impl AudioEngine {
    /// Plays nothing and opens no device: for headless runs, scripts, benchmarks and tests.
    pub fn silent() -> Self {
        Self {
            volumes: Arc::default(),
            commands: None,
        }
    }

    /// Plays the sounds in the `sounds` folders of `packs`, where a later pack overrides an
    /// earlier one, on the default device. Returns at once: the device opens meanwhile. Without
    /// one, a warning is logged and the game goes on in silence.
    pub fn open(packs: &[PathBuf]) -> Self {
        Self::start(packs.to_vec(), || {
            AudioManager::<DefaultBackend>::new(AudioManagerSettings::default())
        })
    }

    fn start<B: Backend, E: Display>(
        packs: Vec<PathBuf>,
        open: impl FnOnce() -> Result<AudioManager<B>, E> + Send + 'static,
    ) -> Self {
        let volumes = Arc::<Volumes>::default();
        let (commands, inbox) = sync_channel(QUEUE);
        let shared = Arc::clone(&volumes);
        // Nobody waits for it: a device may take seconds to open, or hang.
        let thread = thread::Builder::new()
            .name("audio".into())
            .spawn(move || run(&inbox, &packs, shared, open));
        if let Err(error) = &thread {
            tracing::warn!("no sound: the audio thread cannot start: {error}");
        }
        Self {
            volumes,
            commands: thread.is_ok().then_some(commands),
        }
    }

    /// Whether it is worth working out what to play: `false` for a silent engine. Whether a
    /// device has opened is not known here.
    pub fn is_on(&self) -> bool {
        self.commands.is_some()
    }

    /// Plays a sound at a place in the world, or right in the ears with `None`.
    pub fn play(&self, id: SoundId, at: Option<DVec3>) {
        self.send(Command::Play { id, at, level: 1.0 });
    }

    /// Sets a volume, from 0 for silent to 1 for full. See [`Group`].
    pub fn set_volume(&self, group: Group, level: f32) {
        self.volumes.set(group, level);
        self.send(Command::Volumes);
    }

    pub fn volume(&self, group: Group) -> f32 {
        self.volumes.get(group)
    }

    /// Never waits: what the thread has no room for is lost, and so is everything once the
    /// thread has given up.
    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.try_send(command);
        }
    }
}

impl Speaker for AudioEngine {
    fn listen(&mut self, listener: Listener) {
        self.send(Command::Listen(listener));
    }

    fn play_at(&mut self, id: SoundId, at: Option<DVec3>, level: f32) {
        self.send(Command::Play { id, at, level });
    }

    fn set_loop(&mut self, which: Loop, level: f32, at: Option<DVec3>) {
        self.send(Command::Loop { which, level, at });
    }
}

/// The audio thread: ends when the engine is dropped, or if there is no device.
fn run<B: Backend, E: Display>(
    inbox: &Receiver<Command>,
    packs: &[PathBuf],
    volumes: Arc<Volumes>,
    open: impl FnOnce() -> Result<AudioManager<B>, E>,
) {
    let bank = Bank::load(packs);
    let manager = match open() {
        Ok(manager) => manager,
        Err(error) => {
            tracing::warn!("no sound: the audio device cannot be opened: {error}");
            return;
        }
    };
    tracing::info!("sound is on");
    let mut mixer = Mixer::new(manager, bank, volumes);
    // What was to be played while the device opened is old news. The rest still holds.
    for command in inbox.try_iter() {
        if !matches!(command, Command::Play { .. }) {
            mixer.handle(command);
        }
    }
    for command in inbox {
        mixer.handle(command);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;
    use crate::probe::Probe;

    fn use_everything(engine: &mut AudioEngine) {
        for _ in 0..2 * QUEUE {
            engine.listen(Listener::default());
            engine.play(SoundId::Click, None);
            engine.play_at(SoundId::Step(Material::Stone), Some(DVec3::ONE), 0.5);
            engine.set_loop(Loop::Cave, 1.0, None);
            engine.set_volume(Group::Ui, 0.5);
        }
    }

    #[test]
    fn a_silent_engine_takes_everything_and_keeps_the_volumes() {
        let mut engine = AudioEngine::silent();
        assert!(!engine.is_on());
        use_everything(&mut engine);
        for group in Group::ALL {
            assert_eq!(
                engine.volume(group),
                if group == Group::Ui { 0.5 } else { 1.0 }
            );
        }
        for (set, kept) in [(2.0, 1.0), (-1.0, 0.0), (f32::NAN, 0.0), (0.25, 0.25)] {
            engine.set_volume(Group::Master, set);
            assert_eq!(engine.volume(Group::Master), kept);
        }
    }

    #[test]
    fn without_a_device_the_game_goes_on_in_silence() {
        let (failed, has_failed) = channel();
        let mut engine = AudioEngine::start(Vec::new(), move || {
            failed.send(()).unwrap();
            Err::<AudioManager<Probe>, _>("no device here")
        });
        has_failed.recv_timeout(Duration::from_secs(10)).unwrap();
        use_everything(&mut engine);
    }

    /// The device opens on the audio thread. Here it never does, until the test says so: every
    /// call still returns.
    #[test]
    fn the_game_never_waits_for_the_device() {
        let (gate, shut) = channel::<()>();
        let (done, finished) = channel();
        thread::spawn(move || {
            let mut engine = AudioEngine::start(Vec::new(), move || {
                let _ = shut.recv();
                Err::<AudioManager<Probe>, _>("late")
            });
            // Many more than can wait.
            use_everything(&mut engine);
            drop(engine);
            done.send(()).unwrap();
        });
        let waited = finished.recv_timeout(Duration::from_secs(10));
        assert!(waited.is_ok(), "a call waits for the device");
        drop(gate);
    }

    #[test]
    fn volumes_are_squared_and_the_master_counts_for_all() {
        let volumes = Volumes::default();
        volumes.set(Group::Master, 0.5);
        volumes.set(Group::Blocks, 0.5);
        assert_eq!(volumes.amplitude(Group::Blocks), 0.0625);
        assert_eq!(volumes.amplitude(Group::Ui), 0.25);
        assert_eq!(volumes.amplitude(Group::Master), 0.25);
    }
}
