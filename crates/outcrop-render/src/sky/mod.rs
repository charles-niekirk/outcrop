//! The sky behind everything: a gradient by the height of the sun, square sun and moon, and
//! stars that turn with them.
//!
//! The gradient is `sky_colour` in `shaders/frame.wgsl`, which fog uses too, so that terrain
//! that is all fog looks exactly like the sky behind it. Sun, moon and stars are drawn here
//! only. All of it is computed in the shader; there are no textures.

mod atmosphere;

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Vec3};
use outcrop_types::{DAY_TICKS, WorldTime};

pub(crate) use atmosphere::Atmosphere;

use crate::{Camera, DEPTH_FORMAT, Pass, PassSetup, Prepare, Stage};

const SKY_WGSL: &str = include_str!("../shaders/sky.wgsl");

/// Says that a frame has a sky, and what about it the time of day does not say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkyInput {
    /// The day the moon goes by. It shows a new phase each night, and is full on day 0 and every
    /// eighth after it. From [`SkyInput::at`].
    pub day: u64,
}

impl SkyInput {
    /// The sky's day runs from noon to noon, so that the moon changes while it is down, and not at
    /// sunrise, when it is still on the horizon. The first morning counts as day 0.
    pub fn at(time: WorldTime) -> Self {
        let since_noon = time.0.saturating_sub(DAY_TICKS / 4);
        Self {
            day: since_noon / DAY_TICKS,
        }
    }
}

/// Fills what terrain left open with the sky of [`FrameInput::sky`](crate::FrameInput::sky).
/// Without one it draws nothing.
#[derive(Debug)]
pub struct Sky {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    visible: bool,
}

/// `Sky` in `shaders/sky.wgsl`. The layouts are compared in a test.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct SkyUniform {
    /// A pixel at `(x, y)` in clip space looks along `forward + x * right + y * up`.
    right: [f32; 3],
    moon_phase: u32,
    up: [f32; 3],
    stars: f32,
    forward: [f32; 3],
    /// The angle between two pixels, in radians.
    pixel: f32,
    sun: [f32; 3],
    _pad0: u32,
    along: [f32; 3],
    _pad1: u32,
    axis: [f32; 3],
    _pad2: u32,
}

impl SkyUniform {
    fn new(camera: &Camera, time_of_day: f32, sky: SkyInput, height: u32) -> Self {
        let atmosphere = Atmosphere::at(time_of_day);
        let half = (camera.fov_y / 2.0).tan();
        // Back from the camera's view to the world: `Camera::view_projection` the other way.
        let turn = Mat3::from_rotation_y(-camera.yaw) * Mat3::from_rotation_x(camera.pitch);
        Self {
            right: (turn * Vec3::X * half * camera.aspect).to_array(),
            moon_phase: (sky.day % 8) as u32,
            up: (turn * Vec3::Y * half).to_array(),
            stars: atmosphere.stars,
            forward: (turn * Vec3::NEG_Z).to_array(),
            pixel: 2.0 * half / height.max(1) as f32,
            sun: atmosphere.sun.to_array(),
            along: atmosphere.along.to_array(),
            axis: atmosphere.axis.to_array(),
            ..Zeroable::zeroed()
        }
    }
}

impl Sky {
    pub fn new(setup: &PassSetup<'_>) -> Self {
        let device = &setup.gpu.device;
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sky"),
            size: size_of::<SkyUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sky"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(size_of::<SkyUniform>() as u64),
                },
                count: None,
            }],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let shader = setup.shader("sky", SKY_WGSL);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sky"),
            bind_group_layouts: &[Some(setup.frame_layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sky"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            // At depth 0, which is where nothing has been drawn.
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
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
            uniform,
            group,
            visible: false,
        }
    }
}

impl Pass for Sky {
    fn name(&self) -> &'static str {
        "sky"
    }

    fn stage(&self) -> Stage {
        Stage::Sky
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        self.visible = ctx.frame.sky.is_some();
        if let Some(sky) = ctx.frame.sky {
            let frame = ctx.frame;
            let uniform = SkyUniform::new(&frame.camera, frame.time_of_day, sky, ctx.size.1);
            ctx.gpu
                .queue
                .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        }
    }

    fn visible(&self) -> bool {
        self.visible
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(1, &self.group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;
    use proptest::prelude::*;

    use super::*;
    use crate::frame::{FRAME_WGSL, layout};

    #[test]
    fn the_moon_changes_at_noon_and_each_night_keeps_its_phase() {
        let day = |tick| SkyInput::at(WorldTime(tick)).day;
        for night in 0..10 {
            let sunrise = night * DAY_TICKS;
            // The moon is up from sunset to sunrise, and still in sight a little after that.
            for tick in (sunrise + DAY_TICKS / 2..sunrise + DAY_TICKS + 1000).step_by(100) {
                assert_eq!(day(tick), night, "at {tick}");
            }
            let noon = sunrise + DAY_TICKS + DAY_TICKS / 4;
            assert_eq!((day(noon - 1), day(noon)), (night, night + 1));
        }
        assert_eq!(day(0), 0);
    }

    #[test]
    fn uniform_layout_matches_the_shader() {
        let rust = layout::rust!(
            SkyUniform: right,
            moon_phase,
            up,
            stars,
            forward,
            pixel,
            sun,
            along,
            axis,
        );
        // The padding at the end of each vector is not named in the shader.
        let source = [FRAME_WGSL, SKY_WGSL].concat();
        assert_eq!(layout::wgsl(&source, "Sky"), rust);
    }

    proptest! {
        /// The rays through the corners of the screen are those that the camera projects there.
        #[test]
        fn rays_go_where_the_camera_projects(
            yaw in -7.0_f32..7.0,
            pitch in -1.5_f32..1.5,
            fov_y in 0.5_f32..2.0,
            aspect in 0.5_f32..3.0,
            x in -1.0_f32..1.0,
            y in -1.0_f32..1.0,
        ) {
            let camera = Camera { position: DVec3::ZERO, yaw, pitch, fov_y, aspect };
            let sky = SkyUniform::new(&camera, 0.3, SkyInput::default(), 720);
            let ray = Vec3::from(sky.forward)
                + x * Vec3::from(sky.right)
                + y * Vec3::from(sky.up);
            let projected = camera.view_projection().project_point3(ray * 100.0);
            prop_assert!((projected.x - x).abs() < 1e-4, "{projected} for {x} {y}");
            prop_assert!((projected.y - y).abs() < 1e-4, "{projected} for {x} {y}");
        }
    }
}
