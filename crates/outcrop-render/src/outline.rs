use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use outcrop_types::BlockPos;

use crate::{Pass, PassSetup, Prepare, Stage, depth_test};

const OUTLINE_WGSL: &str = include_str!("shaders/outline.wgsl");

/// The height of a picture in which a pixel of the cross is one pixel.
const CROSS_HEIGHT: u32 = 720;

/// A box to draw the edges of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutlineBox {
    /// The block that it is around, or around a part of.
    pub pos: BlockPos,
    /// The lowest corner, counted from that of the block.
    pub min: Vec3,
    /// In blocks.
    pub size: Vec3,
}

/// Shows what the player points at: the edges of a block, and a cross in the middle of the
/// picture. Shows neither until told to.
#[derive(Debug)]
pub struct Outline {
    bars: wgpu::RenderPipeline,
    cross: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
    shown: Option<OutlineBox>,
    show_cross: bool,
}

/// `Outline` in `shaders/outline.wgsl`. The layouts are compared in a test.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct OutlineData {
    block: [i32; 3],
    scale: f32,
    min: [f32; 3],
    _pad0: u32,
    size: [f32; 3],
    _pad1: u32,
    target_size: [f32; 2],
    _pad2: [u32; 2],
}

impl Outline {
    pub fn new(setup: &PassSetup<'_>) -> Self {
        let device = &setup.gpu.device;
        let size = size_of::<OutlineData>() as u64;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("outline"),
            size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("outline"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(size),
                },
                count: None,
            }],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("outline"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let shader = setup.shader("outline", OUTLINE_WGSL);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("outline"),
            bind_group_layouts: &[Some(setup.frame_layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label, vertex, fragment, depth_write| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(depth_test(depth_write)),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: setup.color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            // Bars overlap where they meet. With depth, the second leaves the first alone.
            bars: pipeline("outline", "vs_bar", "fs_bar", true),
            cross: pipeline("cross", "vs_cross", "fs_cross", false),
            buffer,
            group,
            shown: None,
            show_cross: false,
        }
    }

    /// Draws the edges of this box from the next frame on, or none.
    pub fn show(&mut self, shown: Option<OutlineBox>) {
        self.shown = shown;
    }

    pub fn show_cross(&mut self, on: bool) {
        self.show_cross = on;
    }
}

impl Pass for Outline {
    fn name(&self) -> &'static str {
        "outline"
    }

    fn stage(&self) -> Stage {
        Stage::Translucent
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        if !self.visible() {
            return;
        }
        let (width, height) = ctx.size;
        let shown = self.shown.unwrap_or(OutlineBox {
            pos: BlockPos::default(),
            min: Vec3::ZERO,
            size: Vec3::ZERO,
        });
        let data = OutlineData {
            block: [shown.pos.x, shown.pos.y, shown.pos.z],
            // Whole pixels keep it sharp.
            scale: ((height + CROSS_HEIGHT / 2) / CROSS_HEIGHT).max(1) as f32,
            min: shown.min.to_array(),
            size: shown.size.to_array(),
            target_size: [width as f32, height as f32],
            ..OutlineData::zeroed()
        };
        let queue = &ctx.gpu.queue;
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&data));
    }

    fn visible(&self) -> bool {
        self.shown.is_some() || self.show_cross
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        render_pass.set_bind_group(1, &self.group, &[]);
        if self.shown.is_some() {
            render_pass.set_pipeline(&self.bars);
            render_pass.draw(0..36, 0..12);
        }
        if self.show_cross {
            render_pass.set_pipeline(&self.cross);
            render_pass.draw(0..6, 0..4);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FRAME_WGSL, layout};

    #[test]
    fn outline_layout_matches_the_shader() {
        let source = [FRAME_WGSL, OUTLINE_WGSL].concat();
        let rust = layout::rust!(OutlineData: block, scale, min, size, target_size);
        assert_eq!(layout::wgsl(&source, "Outline"), rust);
    }
}
