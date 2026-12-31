//! The wgpu renderer.
//!
//! [`Renderer`] owns a short list of [`Pass`]es and draws them in [`Stage`] order to a window or
//! to an [`Offscreen`] target. To add one:
//!
//! 1. Write a type that builds its pipelines from a [`PassSetup`] and implements [`Pass`].
//!    [`DebugBoxes`] is a complete, small example.
//! 2. Compile its shader with [`PassSetup::shader`], which declares the frame uniform `frame`.
//!    In bind group 0 the renderer always binds that uniform; the pass has groups 1 and up.
//! 3. Use [`depth_test`] for the pipeline's depth state: **depth is reversed**.
//! 4. Cull with [`Prepare::frustum`], and send positions to the GPU as whole blocks plus a
//!    small offset, for `camera_relative` in the shader.
//! 5. Register it with [`Renderer::add`], and reach it later through [`Renderer::pass_mut`].

mod boxes;
mod camera;
mod crack;
mod frame;
mod gpu;
mod image;
mod item;
mod moving;
mod offscreen;
mod outline;
#[cfg(feature = "debug-ui")]
mod overlay;
mod pass;
mod renderer;
mod sky;
mod surface;
mod terrain;
mod test_pattern;
pub mod testing;
mod timing;
mod translucent;
mod ui;

pub use boxes::{DebugBox, DebugBoxes};
pub use camera::{Camera, Frustum};
pub use crack::{Crack, Cracks};
pub use frame::{FluidView, Fog, FrameInput, FrameStats, OverlayInput, PassStats};
pub use gpu::{Gpu, GpuError};
pub use image::{Image, ImageError};
pub use item::{ICON_SIZE, Icons, Items, LyingItem};
pub use moving::{MovingBlock, MovingBlocks};
pub use offscreen::Offscreen;
pub use outline::{Outline, OutlineBox};
pub use pass::{DEPTH_FORMAT, Pass, PassSetup, Prepare, Stage, depth_test};
pub use renderer::Renderer;
pub use sky::{Sky, SkyInput};
pub use surface::WindowSurface;
pub use terrain::{CullingView, SectionGraph, Terrain, TerrainStats};
pub use test_pattern::TestPattern;
pub use translucent::{Translucent, TranslucentStats};
pub use ui::UiPass;
// Callers name wgpu types through the renderer, so only one version is ever in play.
pub use wgpu;
