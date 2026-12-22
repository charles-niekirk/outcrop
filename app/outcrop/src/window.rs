use std::sync::Arc;

use anyhow::{Context as _, Result};
use outcrop_render::{Gpu, TestPattern, WindowSurface};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

struct View {
    window: Arc<Window>,
    gpu: Gpu,
    surface: WindowSurface,
    pattern: TestPattern,
}

struct App {
    view: Option<View>,
    frames_left: Option<u32>,
    /// winit callbacks cannot return errors, so the first one is kept and returned from `run`.
    error: Option<anyhow::Error>,
}

/// Opens the window and runs until it closes, or until `frames` frames were drawn.
pub fn run(frames: Option<u32>) -> Result<()> {
    let event_loop = EventLoop::new().context("no display")?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        view: None,
        frames_left: frames,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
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
    let pattern = TestPattern::new(&gpu, surface.format());
    Ok(View {
        window,
        gpu,
        surface,
        pattern,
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
            WindowEvent::Resized(size) => view.surface.resize(&view.gpu, size.width, size.height),
            WindowEvent::RedrawRequested => {
                if let Some(frame) = view.surface.acquire(&view.gpu) {
                    let target = frame.texture.create_view(&Default::default());
                    view.pattern.draw(&view.gpu, &target);
                    view.window.pre_present_notify();
                    view.gpu.queue.present(frame);
                }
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
}
