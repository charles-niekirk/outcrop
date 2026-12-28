//! For tests: a device that is none, whose sound can be read.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use kira::backend::{Backend, Renderer};
use kira::{AudioManager, AudioManagerSettings};

use crate::Volumes;
use crate::bank::Bank;
use crate::device::Device;
use crate::mixer::Mixer;

/// Frames per second, unless a card says otherwise. That of the files of the base pack.
pub const RATE: u32 = 22_050;

/// The hardware behind a [`Probe`]: the test holds it too.
#[derive(Default)]
pub struct Card {
    /// 0 for [`RATE`].
    pub rate: u32,
    renderer: Mutex<Option<Renderer>>,
    /// It no longer asks for sound, as a device that was pulled out.
    pub stalled: AtomicBool,
    /// The probe has been let go.
    pub closed: AtomicBool,
}

impl Card {
    /// The next `frames` of the two ears, as a device would ask for them.
    pub fn render(&self, frames: usize) -> Vec<[f32; 2]> {
        let mut samples = vec![0.0; 2 * frames];
        self.with_renderer(|renderer| {
            for part in samples.chunks_mut(2 * 256) {
                renderer.on_start_processing();
                renderer.process(part, 2);
            }
        });
        samples.as_chunks::<2>().0.to_vec()
    }

    pub fn with_renderer<T>(&self, work: impl FnOnce(&mut Renderer) -> T) -> T {
        let mut renderer = self.renderer.lock().unwrap_or_else(PoisonError::into_inner);
        work(renderer.as_mut().expect("it was started"))
    }
}

pub struct Probe {
    pub card: Arc<Card>,
}

impl Backend for Probe {
    type Settings = Arc<Card>;
    type Error = std::convert::Infallible;

    fn setup(card: Arc<Card>, _: usize) -> Result<(Self, u32), Self::Error> {
        let rate = if card.rate == 0 { RATE } else { card.rate };
        Ok((Self { card }, rate))
    }

    fn start(&mut self, renderer: Renderer) -> Result<(), Self::Error> {
        *(self.card.renderer.lock()).unwrap_or_else(PoisonError::into_inner) = Some(renderer);
        Ok(())
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.card.closed.store(true, Ordering::SeqCst);
    }
}

impl Device for Probe {
    fn was_asked(&mut self) -> bool {
        !self.card.stalled.load(Ordering::SeqCst)
    }

    fn complaint(&mut self) -> Option<String> {
        None
    }
}

/// A device that is open, on `card`.
pub fn manager(card: Arc<Card>) -> AudioManager<Probe> {
    let settings = AudioManagerSettings::<Probe> {
        backend_settings: card,
        ..AudioManagerSettings::default()
    };
    let Ok(manager) = AudioManager::new(settings);
    manager
}

/// A mixer with the sounds of the base pack.
pub fn mixer() -> Mixer<Probe> {
    mixer_at(RATE)
}

pub fn mixer_at(rate: u32) -> Mixer<Probe> {
    let card = Arc::new(Card {
        rate,
        ..Card::default()
    });
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    let mut mixer = Mixer::new(Bank::load(&[pack]), Arc::<Volumes>::default());
    mixer.connect(manager(card));
    mixer
}

/// The next `frames` of the two ears of `mixer`'s device.
pub fn render(mixer: &mut Mixer<Probe>, frames: usize) -> Vec<[f32; 2]> {
    mixer.backend().expect("it is open").card.render(frames)
}
