use std::{any::Any, time::Instant};

use smallvec::SmallVec;

use crate::{
    FrameInput, FrameStats, Gpu, PassStats,
    frame::FrameUniform,
    pass::{DEPTH_FORMAT, MAX_TIMED_PASSES, Pass, PassSetup, Prepare, Stage},
    timing::GpuTimer,
};

/// Draws frames by running a short, ordered list of [`Pass`]es.
///
/// It does not know whether it draws to a window or to an [`Offscreen`](crate::Offscreen).
pub struct Renderer {
    gpu: Gpu,
    color_format: wgpu::TextureFormat,
    size: (u32, u32),
    depth: wgpu::TextureView,
    frame_buffer: wgpu::Buffer,
    frame_layout: wgpu::BindGroupLayout,
    frame_group: wgpu::BindGroup,
    /// Sorted by stage.
    passes: Vec<Box<dyn Pass>>,
    timer: Option<GpuTimer>,
    /// Whether the caller asked for GPU times.
    timing: bool,
    /// When the previous frame began.
    previous: Option<Instant>,
    stats: FrameStats,
}

impl Renderer {
    /// A renderer without passes, apart from the overlay. `format` and `size` are those of the
    /// targets it will draw to.
    pub fn new(gpu: &Gpu, format: wgpu::TextureFormat, size: (u32, u32)) -> Self {
        let device = &gpu.device;
        let size = (size.0.max(1), size.1.max(1));
        let frame_size = wgpu::BufferSize::new(size_of::<FrameUniform>() as u64);
        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: frame_size,
                },
                count: None,
            }],
        });
        let frame_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame"),
            layout: &frame_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buffer.as_entire_binding(),
            }],
        });
        #[cfg_attr(not(feature = "debug-ui"), expect(unused_mut))]
        let mut renderer = Self {
            gpu: gpu.clone(),
            color_format: format,
            size,
            depth: depth_buffer(device, size),
            frame_buffer,
            frame_layout,
            frame_group,
            passes: Vec::new(),
            timer: GpuTimer::new(gpu),
            timing: false,
            previous: None,
            stats: FrameStats::default(),
        };
        #[cfg(feature = "debug-ui")]
        renderer.add(crate::overlay::DebugOverlay::new(&renderer.setup()));
        renderer
    }

    /// What a pass needs to build its pipelines.
    pub fn setup(&self) -> PassSetup<'_> {
        PassSetup {
            gpu: &self.gpu,
            color_format: self.color_format,
            frame_layout: &self.frame_layout,
        }
    }

    /// Adds a pass behind the others of its stage. Only the developer overlay stays on top.
    pub fn add(&mut self, pass: impl Pass) {
        let stage = pass.stage();
        #[cfg_attr(not(feature = "debug-ui"), expect(unused_mut))]
        let mut at = self.passes.partition_point(|p| p.stage() <= stage);
        #[cfg(feature = "debug-ui")]
        if at > 0 {
            let last: &dyn Any = self.passes[at - 1].as_ref();
            at -= usize::from(last.is::<crate::overlay::DebugOverlay>());
        }
        self.passes.insert(at, Box::new(pass));
    }

    /// The pass of type `P`, to hand it data between frames.
    pub fn pass_mut<P: Pass>(&mut self) -> Option<&mut P> {
        self.passes.iter_mut().find_map(|pass| {
            let pass: &mut dyn Any = pass.as_mut();
            pass.downcast_mut()
        })
    }

    /// Follows a change of the target's size. Zero counts as one.
    pub fn resize(&mut self, size: (u32, u32)) {
        let size = (size.0.max(1), size.1.max(1));
        if size != self.size {
            self.size = size;
            self.depth = depth_buffer(&self.gpu.device, size);
        }
    }

    /// Width divided by height, for [`Camera::aspect`](crate::Camera::aspect).
    pub fn aspect(&self) -> f32 {
        self.size.0 as f32 / self.size.1 as f32
    }

    /// Asks for GPU times in [`FrameStats`], where the adapter has them. Off by default; frames
    /// that show the developer overlay are timed either way.
    ///
    /// Timestamps can only be taken around whole render passes. With timing on, every [`Pass`]
    /// therefore gets a render pass of its own, which costs a tile-based GPU a round trip to
    /// memory each. With timing off, they share one. The picture is the same.
    pub fn set_gpu_timing(&mut self, on: bool) {
        self.timing = on;
    }

    /// Draws one frame to `target`, which must have the format and size given to the renderer.
    ///
    /// Never waits for the GPU, except as far as `wgpu` does to limit memory.
    pub fn render(&mut self, target: &wgpu::TextureView, frame: &FrameInput<'_>) -> FrameStats {
        let started = Instant::now();
        let interval = self.previous.replace(started).map(|p| started - p);
        let Gpu { device, queue, .. } = &self.gpu;

        let uniform = FrameUniform::new(frame);
        queue.write_buffer(&self.frame_buffer, 0, bytemuck::bytes_of(&uniform));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame"),
        });

        // Visible passes: their place in the list and what they cost.
        let mut drawn = SmallVec::<[(usize, PassStats); MAX_TIMED_PASSES]>::new();
        let frustum = frame.camera.frustum();
        for (i, pass) in self.passes.iter_mut().enumerate() {
            let began = Instant::now();
            pass.prepare(&mut Prepare {
                gpu: &self.gpu,
                encoder: &mut encoder,
                frame,
                frustum: &frustum,
                size: self.size,
                stats: &self.stats,
            });
            if pass.visible() {
                let stats = PassStats {
                    name: pass.name(),
                    cpu: began.elapsed(),
                    gpu: None,
                };
                drawn.push((i, stats));
            }
        }

        let timing = self.timing || (cfg!(feature = "debug-ui") && frame.overlay.is_some());
        let mut timer = self.timer.as_mut();
        if let Some(timer) = &mut timer {
            if timing {
                timer.begin(device, &mut encoder);
            } else {
                timer.clear();
            }
        }
        let mut timer = timer.filter(|_| timing);

        // One render pass per group. The first clears, even if there is nothing to draw.
        let passes = &self.passes;
        let is_overlay = |&(i, _): &(usize, PassStats)| passes[i].stage() == Stage::Overlay;
        let scene_end = drawn.partition_point(|entry| !is_overlay(entry));
        let mut at = 0;
        loop {
            let overlay = at >= scene_end && at < drawn.len();
            let limit = if overlay { drawn.len() } else { scene_end };
            let end = if timer.as_ref().is_some_and(|t| t.is_active()) {
                limit.min(at + 1)
            } else {
                limit
            };
            let label = match &drawn[at..end] {
                [(_, only)] => only.name,
                _ if overlay => "overlay",
                _ => "scene",
            };
            let depth = wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: if at == 0 {
                        wgpu::LoadOp::Clear(0.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    // Nothing reads depth after the scene, so it need not leave the GPU's tiles.
                    store: if end == scene_end {
                        wgpu::StoreOp::Discard
                    } else {
                        wgpu::StoreOp::Store
                    },
                }),
                stencil_ops: None,
            };
            let fog = glam::Vec3::from(uniform.fog_colour).as_dvec3();
            let background = wgpu::Color {
                r: fog.x,
                g: fog.y,
                b: fog.z,
                a: 1.0,
            };
            let mut render_pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if at == 0 {
                                wgpu::LoadOp::Clear(background)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: (!overlay).then_some(depth),
                    timestamp_writes: timer.as_mut().and_then(|t| t.pass(label)),
                    ..Default::default()
                })
                .forget_lifetime();
            let (width, height) = self.size;
            for (i, stats) in &mut drawn[at..end] {
                let began = Instant::now();
                // The pass before may have changed these.
                render_pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
                render_pass.set_scissor_rect(0, 0, width, height);
                render_pass.set_bind_group(0, &self.frame_group, &[]);
                self.passes[*i].draw(&mut render_pass);
                stats.cpu += began.elapsed();
            }
            at = end;
            if at == drawn.len() {
                break;
            }
        }

        queue.submit([encoder.finish()]);
        if let Some(timer) = &mut timer {
            timer.submitted(queue);
        }

        let times = timer.map(|t| t.latest());
        self.stats = FrameStats {
            interval,
            cpu: started.elapsed(),
            gpu: times.and_then(|t| t.total),
            passes: drawn
                .into_iter()
                .map(|(_, stats)| PassStats {
                    gpu: times.and_then(|t| t.pass(stats.name)),
                    ..stats
                })
                .collect(),
        };
        self.stats.clone()
    }
}

fn depth_buffer(device: &wgpu::Device, (width, height): (u32, u32)) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}
