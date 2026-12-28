//! For tests: a device that is none, whose sound can be read.

use std::path::Path;
use std::sync::Arc;

use kira::backend::{Backend, Renderer};
use kira::{AudioManager, AudioManagerSettings};

use crate::Volumes;
use crate::bank::Bank;
use crate::mixer::Mixer;

/// Frames per second.
pub const RATE: u32 = 22_050;

pub struct Probe {
    pub renderer: Option<Renderer>,
}

impl Backend for Probe {
    type Settings = ();
    type Error = std::convert::Infallible;

    fn setup((): (), _: usize) -> Result<(Self, u32), Self::Error> {
        Ok((Self { renderer: None }, RATE))
    }

    fn start(&mut self, renderer: Renderer) -> Result<(), Self::Error> {
        self.renderer = Some(renderer);
        Ok(())
    }
}

/// A mixer with the sounds of the base pack.
pub fn mixer() -> Mixer<Probe> {
    let settings = AudioManagerSettings::<Probe>::default();
    let Ok(manager) = AudioManager::new(settings);
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Mixer::new(manager, Bank::load(&[pack]), Arc::<Volumes>::default())
}

/// The next `frames` of the two ears, as a device would ask for them.
pub fn render(mixer: &mut Mixer<Probe>, frames: usize) -> Vec<[f32; 2]> {
    let mut samples = vec![0.0; 2 * frames];
    let renderer = mixer.backend().renderer.as_mut().expect("it was started");
    for part in samples.chunks_mut(2 * 256) {
        renderer.on_start_processing();
        renderer.process(part, 2);
    }
    samples.as_chunks::<2>().0.to_vec()
}
