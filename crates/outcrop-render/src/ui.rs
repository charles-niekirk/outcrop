//! Draws what the UI toolkit makes.

use bytemuck::{Pod, Zeroable};
use outcrop_ui::{Art, DrawList, Quad};

use crate::{Pass, PassSetup, Prepare, Stage};

const UI_WGSL: &str = include_str!("shaders/ui.wgsl");

/// Quads there is room for at first. A full screen has about this many.
const ROOM: usize = 4096;

/// The interface, over the world and below the developer overlay. Shows nothing until told to.
///
/// Everything is one draw call: the parts of lists that do not show are cut off in the shader, and
/// both textures are bound at once.
#[derive(Debug)]
pub struct UiPass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    view: wgpu::Buffer,
    interface: wgpu::TextureView,
    group: wgpu::BindGroup,
    buffer: wgpu::Buffer,
    /// How many quads the buffer has room for.
    room: usize,
    quads: Vec<Quad>,
    scale: u32,
}

/// `View` in `shaders/ui.wgsl`. The layouts are compared in a test.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct ViewData {
    target_size: [f32; 2],
    scale: f32,
    _pad: u32,
}

/// `Quad` in `shaders/ui.wgsl`: corner and size, the same in the texture, the clip, colour, sheet.
const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Sint16x4,
    1 => Uint16x4,
    2 => Sint16x4,
    3 => Unorm8x4,
    4 => Uint32,
];

impl UiPass {
    pub fn new(setup: &PassSetup<'_>, art: &Art) -> Self {
        let device = &setup.gpu.device;
        let view_size = size_of::<ViewData>() as u64;
        let view = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui view"),
            size: view_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(view_size),
                    },
                    count: None,
                },
                texture(1),
                texture(2),
            ],
        });
        let shader = setup.shader("ui", UI_WGSL);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui"),
            bind_group_layouts: &[Some(setup.frame_layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ui"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_quad"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Quad>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATTRIBUTES,
                })],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_quad"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: setup.color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let interface = upload(setup, art.size(), art.rgba());
        // Until there are icons, one pixel of nothing.
        let icons = upload(setup, (1, 1), &[0; 4]);
        let group = group(device, &layout, &view, &interface, &icons);
        Self {
            pipeline,
            view,
            interface,
            group,
            layout,
            buffer: instances(device, ROOM),
            room: ROOM,
            quads: Vec::with_capacity(ROOM),
            scale: 1,
        }
    }

    /// The texture that [`Icon`](outcrop_ui::Icon)s are parts of. It is read pixel by pixel, without
    /// filtering, and its colours have to be linear, so its format has to be an sRGB one. They are
    /// multiplied with their alpha, as those of [`Items::icons`](crate::Items::icons).
    pub fn set_icons(&mut self, device: &wgpu::Device, icons: &wgpu::TextureView) {
        self.group = group(device, &self.layout, &self.view, &self.interface, icons);
    }

    /// Shows this from the next frame on, and nothing else. An empty list hides the interface.
    pub fn show(&mut self, list: &DrawList) {
        self.quads.clear();
        self.quads.extend_from_slice(list.quads());
        self.scale = list.scale();
    }
}

fn instances(device: &wgpu::Device, room: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ui quads"),
        size: (room * size_of::<Quad>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::Buffer,
    interface: &wgpu::TextureView,
    icons: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ui"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: view.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(interface),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(icons),
            },
        ],
    })
}

fn upload(setup: &PassSetup<'_>, (width, height): (u32, u32), rgba: &[u8]) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = setup.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ui"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    setup.gpu.queue.write_texture(
        texture.as_image_copy(),
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: None,
        },
        size,
    );
    texture.create_view(&Default::default())
}

impl Pass for UiPass {
    fn name(&self) -> &'static str {
        "ui"
    }

    fn stage(&self) -> Stage {
        Stage::Overlay
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        if !self.visible() {
            return;
        }
        if self.quads.len() > self.room {
            self.room = self.quads.len().next_power_of_two();
            self.buffer = instances(&ctx.gpu.device, self.room);
        }
        let (width, height) = ctx.size;
        let view = ViewData {
            target_size: [width as f32, height as f32],
            scale: self.scale as f32,
            _pad: 0,
        };
        let queue = &ctx.gpu.queue;
        queue.write_buffer(&self.view, 0, bytemuck::bytes_of(&view));
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.quads));
    }

    fn visible(&self) -> bool {
        !self.quads.is_empty()
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(1, &self.group, &[]);
        render_pass.set_vertex_buffer(0, self.buffer.slice(..));
        render_pass.draw(0..6, 0..self.quads.len() as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FRAME_WGSL, layout};
    use std::mem::offset_of;

    #[test]
    fn layouts_match_the_shader() {
        let source = [FRAME_WGSL, UI_WGSL].concat();
        let rust = layout::rust!(ViewData: target_size, scale);
        assert_eq!(layout::wgsl(&source, "View"), rust);

        // Each attribute covers a pair of fields, or one.
        let begins = [
            offset_of!(Quad, min),
            offset_of!(Quad, from),
            offset_of!(Quad, clip_min),
            offset_of!(Quad, colour),
            offset_of!(Quad, sheet),
        ];
        assert_eq!(ATTRIBUTES.map(|a| a.offset as usize), begins);
        let ends = ATTRIBUTES.map(|a| (a.offset + a.format.size()) as usize);
        assert_eq!(ends[..4], begins[1..]);
        assert_eq!(ends[4], size_of::<Quad>());
    }
}
