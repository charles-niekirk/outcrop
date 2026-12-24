use std::any::Any;

use crate::{FrameInput, FrameStats, Frustum, Gpu, frame::FRAME_WGSL};

/// Passes beyond this many are drawn but not timed.
pub(crate) const MAX_TIMED_PASSES: usize = 16;

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// When a pass is drawn. Within a stage, passes keep the order in which they were added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    /// Solid geometry. Tests and writes depth.
    Opaque,
    /// Fills what opaque geometry left open. Tests depth, which is still 0 there.
    Sky,
    /// Blended geometry, back to front. Tests depth.
    Translucent,
    /// On top of everything. **No depth buffer**: pipelines use `depth_stencil: None`.
    Overlay,
}

/// One kind of thing to draw. Register it with [`Renderer::add`](crate::Renderer::add).
///
/// Each frame the renderer calls `prepare` on every pass, then `draw` on the visible ones in
/// [`Stage`] order.
pub trait Pass: Any + Send {
    /// Shown in timings and graphics debuggers. Unique among the passes.
    fn name(&self) -> &'static str;

    /// Must not change.
    fn stage(&self) -> Stage;

    /// Culls, sorts and uploads. Runs before any pass is drawn.
    fn prepare(&mut self, ctx: &mut Prepare<'_>);

    /// Whether there is anything to draw. Asked after `prepare`.
    fn visible(&self) -> bool {
        true
    }

    /// Records draw calls. Bind group 0 holds the frame uniform, and viewport and scissor cover
    /// the target. The pass sets everything else: other state is left over from earlier passes.
    ///
    /// The render pass may be shared with other passes, so its attachments are never cleared
    /// here. It is `'static` because egui asks for that.
    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>);
}

/// What a pass can use in [`Pass::prepare`].
pub struct Prepare<'a> {
    pub gpu: &'a Gpu,
    /// Copies recorded here run before the frame is drawn.
    pub encoder: &'a mut wgpu::CommandEncoder,
    pub frame: &'a FrameInput<'a>,
    /// Of `frame.camera`.
    pub frustum: &'a Frustum,
    /// The target's size in pixels.
    pub size: (u32, u32),
    /// Of the previous frame.
    pub stats: &'a FrameStats,
}

/// What a pass needs to build its pipelines. From [`Renderer::setup`](crate::Renderer::setup).
#[derive(Clone, Copy, Debug)]
pub struct PassSetup<'a> {
    pub gpu: &'a Gpu,
    /// Of the colour target. Depth is [`DEPTH_FORMAT`], see [`depth_test`].
    pub color_format: wgpu::TextureFormat,
    /// Layout of bind group 0.
    pub frame_layout: &'a wgpu::BindGroupLayout,
}

impl PassSetup<'_> {
    /// Compiles `source` with `shaders/frame.wgsl` in front, which declares `frame`,
    /// `camera_relative` and `apply_fog`.
    pub fn shader(&self, label: &str, source: &str) -> wgpu::ShaderModule {
        let source = [FRAME_WGSL, source].concat();
        self.gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
    }
}

/// The depth state for every stage but [`Stage::Overlay`]: nearer wins, with reversed Z.
///
/// The sky, drawn at depth 0, has to pass where nothing was drawn: it needs `GreaterEqual`.
pub fn depth_test(write: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(wgpu::CompareFunction::Greater),
        stencil: Default::default(),
        bias: Default::default(),
    }
}
