//! The wgpu renderer, with an offscreen target for tests and screenshots.
//!
//! Phase 0 holds only device setup, a surface, an offscreen target and a test pattern, enough
//! to prove the toolchain. PR-103 builds the real frame structure on top.

mod gpu;
mod image;
mod offscreen;
mod surface;
mod test_pattern;
pub mod testing;

pub use gpu::{Gpu, GpuError};
pub use image::{Image, ImageError};
pub use offscreen::Offscreen;
pub use surface::WindowSurface;
pub use test_pattern::TestPattern;
// Callers name wgpu types through the renderer, so only one version is ever in play.
pub use wgpu;
