use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use outcrop_types::BlockPos;

use crate::{Pass, PassSetup, Prepare, Stage, depth_test};

const BOXES_WGSL: &str = include_str!("shaders/boxes.wgsl");

/// An axis-aligned box in one colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebugBox {
    /// The corner with the lowest coordinates.
    pub min: BlockPos,
    /// In blocks.
    pub size: Vec3,
    /// Linear RGB.
    pub colour: Vec3,
}

/// Draws solid boxes. A stand-in until there is terrain, and the smallest complete example of a
/// [`Pass`]: frame uniform, depth test, camera-relative positions, fog.
#[derive(Debug)]
pub struct DebugBoxes {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    count: u32,
}

/// `Box` in `shaders/boxes.wgsl`. The layouts are compared in a test.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct BoxData {
    min: [i32; 3],
    _pad0: u32,
    size: [f32; 3],
    _pad1: u32,
    colour: [f32; 3],
    _pad2: u32,
}

impl DebugBoxes {
    pub fn new(setup: &PassSetup<'_>, boxes: &[DebugBox]) -> Self {
        use wgpu::util::DeviceExt as _;

        let device = &setup.gpu.device;
        let mut data: Vec<BoxData> = boxes
            .iter()
            .map(|b| BoxData {
                min: [b.min.x, b.min.y, b.min.z],
                size: b.size.to_array(),
                colour: b.colour.to_array(),
                ..BoxData::zeroed()
            })
            .collect();
        if data.is_empty() {
            // Bindings cannot be empty.
            data.push(BoxData::zeroed());
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("boxes"),
            contents: bytemuck::cast_slice(&data),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("boxes"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(size_of::<BoxData>() as u64),
                },
                count: None,
            }],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("boxes"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let shader = setup.shader("boxes", BOXES_WGSL);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("boxes"),
            bind_group_layouts: &[Some(setup.frame_layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("boxes"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(depth_test(true)),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(setup.color_format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            group,
            count: boxes.len() as u32,
        }
    }
}

impl Pass for DebugBoxes {
    fn name(&self) -> &'static str {
        "boxes"
    }

    fn stage(&self) -> Stage {
        Stage::Opaque
    }

    fn prepare(&mut self, _: &mut Prepare<'_>) {}

    fn visible(&self) -> bool {
        self.count > 0
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(1, &self.group, &[]);
        render_pass.draw(0..36, 0..self.count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FRAME_WGSL, layout};

    #[test]
    fn box_layout_matches_the_shader() {
        let source = [FRAME_WGSL, BOXES_WGSL].concat();
        let rust = layout::rust!(BoxData: min, size, colour);
        assert_eq!(layout::wgsl(&source, "Box"), rust);
    }
}
