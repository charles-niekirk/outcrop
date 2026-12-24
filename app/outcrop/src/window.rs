use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow};
use glam::{DVec3, Vec3};
use outcrop_render::{
    Camera, DebugBox, DebugBoxes, Fog, FrameInput, Gpu, OverlayInput, Renderer, WindowSurface,
    wgpu::TextureFormat,
};
use outcrop_types::BlockPos;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

/// How long to wait before trying to draw again when a frame could not be drawn, for example
/// because the window is hidden.
const RETRY: Duration = Duration::from_millis(100);
/// With `--frames`, give up when nothing could be drawn for this long.
const STALLED: Duration = Duration::from_secs(10);

struct View {
    window: Arc<Window>,
    gpu: Gpu,
    surface: WindowSurface,
    renderer: Renderer,
    opened: Instant,
}

struct App {
    view: Option<View>,
    /// Counts only frames that were drawn.
    frames_left: Option<u32>,
    last_drawn: Instant,
    retry_at: Instant,
    /// winit callbacks cannot return errors, so the first one is kept and returned from `run`.
    error: Option<anyhow::Error>,
}

/// Opens the window and runs until it closes, or until `frames` frames were drawn.
pub fn run(frames: Option<u32>) -> Result<()> {
    let event_loop = EventLoop::new().context("no display")?;
    let mut app = App {
        view: None,
        frames_left: frames,
        last_drawn: Instant::now(),
        retry_at: Instant::now(),
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

/// A ring of boxes to look at until there is a world.
pub fn scene(gpu: &Gpu, format: TextureFormat, size: (u32, u32)) -> Renderer {
    let mut boxes = vec![DebugBox {
        min: BlockPos::new(-32, -1, -32),
        size: Vec3::new(64.0, 1.0, 64.0),
        colour: Vec3::new(0.10, 0.25, 0.06),
    }];
    boxes.extend((0..12).map(|i| {
        let (sin, cos) = (i as f32 * std::f32::consts::TAU / 12.0).sin_cos();
        let height = 2 + i % 4;
        DebugBox {
            min: BlockPos::new((sin * 14.0) as i32 - 1, 0, (cos * 14.0) as i32 - 1),
            size: Vec3::new(3.0, height as f32, 3.0),
            colour: Vec3::new(0.35 + 0.1 * sin, 0.25, 0.25 + 0.1 * cos),
        }
    }));
    let mut renderer = Renderer::new(gpu, format, size);
    let pass = DebugBoxes::new(&renderer.setup(), &boxes);
    renderer.add(pass);
    renderer
}

/// The middle of [`scene`], turned by `yaw`.
pub fn view(yaw: f32, aspect: f32) -> FrameInput<'static> {
    FrameInput {
        fog: Fog {
            start: 16.0,
            end: 48.0,
            ..Fog::default()
        },
        ..FrameInput::new(Camera {
            position: DVec3::new(0.5, 5.0, 0.5),
            yaw,
            pitch: -0.2,
            fov_y: 70_f32.to_radians(),
            aspect,
        })
    }
}

fn open(event_loop: &ActiveEventLoop) -> Result<View> {
    let attributes = Window::default_attributes()
        .with_title("Outcrop")
        .with_inner_size(LogicalSize::new(1280, 720));
    let window = Arc::new(event_loop.create_window(attributes)?);
    let size = window.inner_size();
    let (gpu, surface) = WindowSurface::open(
        Arc::clone(&window),
        Box::new(event_loop.owned_display_handle()),
        size.width,
        size.height,
    )?;
    let renderer = scene(&gpu, surface.format(), surface.size());
    Ok(View {
        window,
        gpu,
        surface,
        renderer,
        opened: Instant::now(),
    })
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.view.is_some() {
            return;
        }
        match open(event_loop) {
            Ok(view) => {
                view.window.request_redraw();
                self.view = Some(view);
                self.last_drawn = Instant::now();
            }
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(view) = &mut self.view else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                view.surface.resize(&view.gpu, size.width, size.height);
                view.renderer.resize(view.surface.size());
            }
            WindowEvent::RedrawRequested => {
                let frame = view.surface.acquire(&view.gpu);
                self.retry_at = Instant::now() + RETRY;
                let Some(frame) = frame else {
                    // `about_to_wait` tries again later. Asking for a redraw here would spin.
                    return;
                };
                let target = frame.texture.create_view(&Default::default());
                let yaw = view.opened.elapsed().as_secs_f32() * 0.2;
                let mut input = self::view(yaw, view.renderer.aspect());
                input.overlay = Some(OverlayInput {
                    scale: view.window.scale_factor() as f32,
                    text: "",
                });
                view.renderer.render(&target, &input);
                view.window.pre_present_notify();
                view.gpu.queue.present(frame);

                self.last_drawn = Instant::now();
                if let Some(left) = &mut self.frames_left {
                    *left = left.saturating_sub(1);
                    if *left == 0 {
                        event_loop.exit();
                    }
                }
                view.window.request_redraw();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(view) = &self.view else { return };
        let now = Instant::now();
        if self.frames_left.is_some_and(|left| left > 0) && now - self.last_drawn > STALLED {
            self.error.get_or_insert_with(|| {
                anyhow!("nothing could be drawn for {STALLED:?}. Is the window hidden?")
            });
            event_loop.exit();
            return;
        }
        if now >= self.retry_at {
            self.retry_at = now + RETRY;
            view.window.request_redraw();
        }
        // A redraw that was asked for wakes the loop earlier.
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.retry_at));
    }
}
