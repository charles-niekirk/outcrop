//! The audio thread and its device, which may come and go while the game runs.
//!
//! kira 0.12 starts a lost stream again only if there is a default device at that moment, and
//! otherwise never. So a device that stops asking for sound is let go here, and a new one is
//! opened when there is one. The attempts grow further apart, as some systems offer a device that
//! is none, and complain on their own each time it is opened.

use std::fmt::Display;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use kira::backend::Backend;
use kira::{AudioManager, DefaultBackend};

use crate::bank::Bank;
use crate::mixer::{HUSH, Mixer};
use crate::{Command, Volumes};

/// Checks in a row without being asked for sound, after which a device that has been asking
/// counts as lost.
const LOST_AFTER: u32 = 4;
/// The same for a device that has not asked yet: some take seconds to start.
const STARTS_WITHIN: u32 = 20;

/// What is asked of an open device now and then.
pub trait Device: Backend {
    /// Whether it has asked for sound since this was last called.
    fn was_asked(&mut self) -> bool;
    /// What it has complained of since this was last called, the latest of it.
    fn complaint(&mut self) -> Option<String>;
}

impl Device for DefaultBackend {
    fn was_asked(&mut self) -> bool {
        // kira reports the load of the device's thread once for every time it is asked.
        std::iter::from_fn(|| self.pop_cpu_usage()).count() > 0
    }

    fn complaint(&mut self) -> Option<String> {
        let error = std::iter::from_fn(|| self.pop_error()).last();
        error.map(|error| error.to_string())
    }
}

/// How often the device is looked after.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// From one look at an open device to the next.
    pub check: Duration,
    /// From one attempt to open a device to the next: at first, and at most.
    pub retry: Duration,
    pub slowest: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            check: Duration::from_millis(500),
            retry: Duration::from_secs(2),
            slowest: Duration::from_secs(30),
        }
    }
}

/// How long to bear with a device, and with there being none.
struct Patience {
    pace: Pace,
    /// The open device has asked for sound.
    worked: bool,
    /// Checks in a row in which it has not.
    silent: u32,
    /// To wait before the next attempt to open one.
    retry: Duration,
}

impl Patience {
    fn new(pace: Pace) -> Self {
        Self {
            pace,
            worked: false,
            silent: 0,
            retry: pace.retry,
        }
    }

    /// A device has been opened.
    fn opened(&mut self) {
        (self.worked, self.silent) = (false, 0);
    }

    /// One check of the open device. Whether to give it up.
    fn gives_up(&mut self, asked: bool) -> bool {
        if asked {
            (self.worked, self.silent, self.retry) = (true, 0, self.pace.retry);
            return false;
        }
        self.silent += 1;
        let most = if self.worked {
            LOST_AFTER
        } else {
            STARTS_WITHIN
        };
        self.silent >= most
    }

    /// How long to wait before the next attempt. The one after that waits twice as long, until a
    /// device has worked again.
    fn wait(&mut self) -> Duration {
        let now = self.retry;
        self.retry = (2 * now).min(self.pace.slowest);
        now
    }
}

/// The audio thread: ends when the engine is dropped. `on` says whether a device is open.
pub fn run<D: Device, E: Display>(
    inbox: &Receiver<Command>,
    packs: &[PathBuf],
    volumes: Arc<Volumes>,
    on: &AtomicBool,
    pace: Pace,
    mut open: impl FnMut() -> Result<AudioManager<D>, E>,
) {
    let mut mixer = Mixer::<D>::new(Bank::load(packs), volumes);
    let mut patience = Patience::new(pace);
    let mut complaint = None;
    // Whether the trouble at hand has been logged: once is enough.
    let mut told = false;
    let mut due = Instant::now();
    loop {
        if Instant::now() >= due {
            if let Some(device) = mixer.backend() {
                complaint = device.complaint().or(complaint);
                let asked = device.was_asked();
                if asked && told {
                    tracing::info!("sound is back");
                    (told, complaint) = (false, None);
                }
                if patience.gives_up(asked) {
                    if !told {
                        let why = complaint.as_deref().unwrap_or("it asks for no sound");
                        tracing::warn!("no sound until there is a device again: {why}");
                        told = true;
                    }
                    mixer.disconnect();
                    on.store(false, Ordering::Relaxed);
                }
            } else {
                match open() {
                    Ok(manager) => {
                        if !told {
                            tracing::info!("sound is on");
                        }
                        patience.opened();
                        mixer.connect(manager);
                        // What was to be played meanwhile is old news. The rest still holds.
                        for command in inbox.try_iter() {
                            if !matches!(command, Command::Play { .. }) {
                                mixer.handle(command);
                            }
                        }
                        // Only now: what is played on seeing this is new.
                        on.store(true, Ordering::Relaxed);
                    }
                    Err(error) => {
                        if !told {
                            tracing::warn!("no sound: the audio device cannot be opened: {error}");
                            told = true;
                        }
                    }
                }
            }
            let wait = match mixer.backend() {
                Some(_) => pace.check,
                None => patience.wait(),
            };
            due = Instant::now() + wait;
        }
        match inbox.recv_timeout(due.saturating_duration_since(Instant::now())) {
            Ok(command) => mixer.handle(command),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // A stream that is dropped while it sounds ends in a click.
    if mixer.backend().is_some() {
        mixer.hush();
        thread::sleep(HUSH + Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::sync_channel;

    use super::*;
    use crate::probe::{Card, Probe, RATE, manager};
    use crate::{AudioEngine, Loop, SoundId, Speaker};

    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10), "no {what}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn loud(card: &Card) -> bool {
        card.render(2_048).iter().any(|frame| frame[0].abs() > 0.01)
    }

    /// An engine on a device that is there when `plugged` says so.
    fn engine(card: &Arc<Card>, plugged: &Arc<AtomicBool>) -> AudioEngine {
        let (card, plugged) = (Arc::clone(card), Arc::clone(plugged));
        let pace = Pace {
            check: Duration::from_millis(2),
            retry: Duration::from_millis(2),
            slowest: Duration::from_millis(8),
        };
        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        AudioEngine::start(vec![pack], pace, move || {
            plugged
                .load(Ordering::SeqCst)
                .then(|| manager(Arc::clone(&card)))
                .ok_or("no device here")
        })
    }

    #[test]
    fn a_device_has_ten_seconds_to_start_and_two_to_go_on() {
        let pace = Pace::default();
        let mut patience = Patience::new(pace);
        let lasts = |patience: &mut Patience| {
            let checks = (1..).find(|_| patience.gives_up(false)).unwrap_or(0);
            pace.check * checks
        };
        patience.opened();
        assert_eq!(lasts(&mut patience), Duration::from_secs(10));
        patience.opened();
        assert!(!patience.gives_up(true));
        assert_eq!(lasts(&mut patience), Duration::from_secs(2));
        // The next one is new, and has its time to start again.
        patience.opened();
        assert_eq!(lasts(&mut patience), Duration::from_secs(10));
    }

    #[test]
    fn attempts_grow_apart_until_a_device_has_worked() {
        let mut patience = Patience::new(Pace::default());
        let waits =
            |patience: &mut Patience| std::array::from_fn::<_, 6, _>(|_| patience.wait().as_secs());
        assert_eq!(waits(&mut patience), [2, 4, 8, 16, 30, 30]);
        // Opening one that never asks for anything is no success.
        patience.opened();
        assert!(!patience.gives_up(false));
        assert_eq!(patience.wait().as_secs(), 30);
        patience.opened();
        assert!(!patience.gives_up(true));
        assert_eq!(waits(&mut patience), [2, 4, 8, 16, 30, 30]);
    }

    #[test]
    fn a_device_that_is_lost_is_opened_again_when_one_is_back() {
        let card = Arc::new(Card::default());
        let plugged = Arc::new(AtomicBool::new(false));
        let mut engine = engine(&card, &plugged);
        // None at the start.
        engine.set_loop(Loop::Cave, 1.0, None);
        thread::sleep(Duration::from_millis(20));
        assert!(!engine.is_on());

        plugged.store(true, Ordering::SeqCst);
        wait_for("device", || engine.is_on());
        wait_for("loop", || loud(&card));

        // Pulled out: nothing asks for sound any more, and nothing is there to open.
        plugged.store(false, Ordering::SeqCst);
        card.stalled.store(true, Ordering::SeqCst);
        wait_for("loss", || !engine.is_on());
        assert!(card.closed.load(Ordering::SeqCst));
        engine.play(SoundId::Click, None);

        plugged.store(true, Ordering::SeqCst);
        card.stalled.store(false, Ordering::SeqCst);
        wait_for("return", || engine.is_on());
        // What was going on goes on.
        wait_for("loop again", || loud(&card));
    }

    #[test]
    fn dropping_or_hushing_the_engine_ends_the_sound() {
        for hush in [false, true] {
            let card = Arc::new(Card::default());
            let mut engine = engine(&card, &Arc::new(AtomicBool::new(true)));
            wait_for("device", || engine.is_on());
            engine.set_loop(Loop::Cave, 1.0, None);
            wait_for("loop", || loud(&card));
            if hush {
                engine.hush();
                wait_for("silence", || !loud(&card));
                assert!(engine.is_on());
            } else {
                drop(engine);
                wait_for("the end", || card.closed.load(Ordering::SeqCst));
                // The device plays what is left of the fade, and then nothing.
                let _ = card.render(RATE as usize / 5);
                assert!(!loud(&card));
            }
        }
    }

    #[test]
    fn a_device_is_left_alone_while_it_asks_for_sound() {
        let (commands, inbox) = sync_channel(1);
        let (card, on) = (Arc::new(Card::default()), Arc::new(AtomicBool::new(false)));
        let mut opened = 0;
        thread::scope(|scope| {
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(60));
                drop(commands);
            });
            let pace = Pace {
                check: Duration::from_millis(1),
                retry: Duration::from_millis(1),
                slowest: Duration::from_millis(1),
            };
            run::<Probe, &str>(&inbox, &[], Arc::default(), &on, pace, || {
                opened += 1;
                Ok(manager(Arc::clone(&card)))
            });
        });
        assert_eq!(opened, 1);
    }
}
