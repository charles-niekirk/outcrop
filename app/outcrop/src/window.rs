//! The game in a window.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow};
use outcrop_audio::AudioEngine;
use outcrop_render::{Gpu, WindowSurface};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{DeviceEvent, DeviceId, ElementState, Ime, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::PhysicalKey,
    window::{CursorGrabMode, Window, WindowId},
};

use crate::shell::{Options, Shell, Start};

/// How long to wait before trying to draw again when a frame could not be drawn, for example
/// because the window is hidden.
const RETRY: Duration = Duration::from_millis(100);
/// With `--frames`, give up when nothing could be drawn for this long.
const STALLED: Duration = Duration::from_secs(10);
/// The most time that passes in the game between two frames, however long it really was.
const LONGEST_STEP: Duration = Duration::from_millis(100);

/// Whether the window should capture the mouse (`true`) or let go of it. `None` leaves it as it
/// is.
///
/// Only a window with focus may have it. macOS passes clicks to windows in the background too,
/// and from there nobody could give the mouse back: Escape would go to another program.
fn mouse_change(wanted: bool, has_focus: bool, captured: bool) -> Option<bool> {
    let wanted = wanted && has_focus;
    (wanted != captured).then_some(wanted)
}

/// How far a touchpad scrolls for one notch of a wheel, in logical pixels.
const NOTCH: f64 = 40.0;

/// Notches of the wheel, positive away from the player.
fn notches(delta: MouseScrollDelta, scale: f64) -> f64 {
    match delta {
        // macOS reports a tenth for a slow notch and many for a fast one.
        MouseScrollDelta::LineDelta(_, 0.0) => 0.0,
        MouseScrollDelta::LineDelta(_, lines) => f64::from(lines.signum()),
        MouseScrollDelta::PixelDelta(by) => by.to_logical::<f64>(scale).y / NOTCH,
    }
}

/// The seconds that the game advances when the last frame was this long ago.
fn step(since_last: Duration) -> f64 {
    since_last.min(LONGEST_STEP).as_secs_f64()
}

struct View {
    // Goes before what it draws to.
    shell: Option<Shell>,
    surface: WindowSurface,
    gpu: Gpu,
    window: Arc<Window>,
    /// Whether the mouse turns the view.
    captured: bool,
    /// Where text is being typed, as the input method was last told.
    typing: Option<[u32; 4]>,
}

struct App {
    /// Taken when the window opens.
    game: Option<(Options, Start)>,
    view: Option<View>,
    /// Counts only frames that were drawn.
    frames_left: Option<u32>,
    last_drawn: Instant,
    retry_at: Instant,
    /// winit callbacks cannot return errors, so the first one is kept and returned from `run`.
    error: Option<anyhow::Error>,
}

/// Opens the window and runs until it closes, or until `frames` frames were drawn.
pub fn run(options: Options, start: Start, frames: Option<u32>) -> Result<()> {
    let event_loop = EventLoop::new().context("no display")?;
    let mut app = App {
        game: Some((options, start)),
        view: None,
        frames_left: frames,
        last_drawn: Instant::now(),
        retry_at: Instant::now(),
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

fn open(event_loop: &ActiveEventLoop, mut options: Options, start: Start) -> Result<View> {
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
    options.audio = AudioEngine::open(&options.packs);
    let shell = Shell::new(
        gpu.clone(),
        surface.format(),
        surface.size(),
        options,
        start,
    )?;
    Ok(View {
        shell: Some(shell),
        surface,
        gpu,
        window,
        captured: false,
        typing: None,
    })
}

impl View {
    fn capture_mouse(&mut self) {
        // Systems have one or the other. Both keep reporting motion.
        let grabbed = (self.window.set_cursor_grab(CursorGrabMode::Locked))
            .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined));
        match grabbed {
            Ok(()) => {
                self.window.set_cursor_visible(false);
                self.captured = true;
            }
            Err(error) => {
                tracing::warn!("the mouse cannot be captured: {error}");
                if let Some(shell) = &mut self.shell {
                    shell.mouse_refused();
                }
            }
        }
    }

    fn release_mouse(&mut self) {
        if !std::mem::take(&mut self.captured) {
            return;
        }
        if let Err(error) = self.window.set_cursor_grab(CursorGrabMode::None) {
            tracing::warn!("the mouse cannot be released: {error}");
        }
        self.window.set_cursor_visible(true);
    }

    /// Advances the game and shows a frame. Returns false if nothing could be drawn; then the
    /// game waits as well.
    fn frame(&mut self, since_last: Duration) -> Result<bool> {
        let Some(shell) = &mut self.shell else {
            return Ok(false);
        };
        let wanted = shell.wants_mouse();
        let vsync = shell.vsync();
        match mouse_change(wanted, self.window.has_focus(), self.captured) {
            Some(true) => self.capture_mouse(),
            Some(false) => self.release_mouse(),
            None => {}
        }
        if let Some(shell) = &mut self.shell {
            shell.set_captured(self.captured);
        }
        self.surface.set_vsync(&self.gpu, vsync);
        let Some(frame) = self.surface.acquire(&self.gpu) else {
            return Ok(false);
        };
        let target = frame.texture.create_view(&Default::default());
        let Some(shell) = &mut self.shell else {
            return Ok(false);
        };
        shell.frame(&target, step(since_last), self.window.scale_factor() as f32)?;
        let typing = shell.text_area();
        self.type_at(typing);
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        Ok(true)
    }

    /// Tells the input method where text is being typed, if it is.
    fn type_at(&mut self, area: Option<[u32; 4]>) {
        if area == self.typing {
            return;
        }
        if area.is_some() != self.typing.is_some() {
            self.window.set_ime_allowed(area.is_some());
        }
        if let Some([x, y, width, height]) = area {
            self.window.set_ime_cursor_area(
                PhysicalPosition::new(x, y),
                PhysicalSize::new(width, height),
            );
        }
        self.typing = area;
    }

    fn event(&mut self, event: WindowEvent) {
        let Some(shell) = &mut self.shell else { return };
        match event {
            WindowEvent::Resized(size) => {
                self.surface.resize(&self.gpu, size.width, size.height);
                shell.resize(self.surface.size());
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let is_down = event.state == ElementState::Pressed;
                    shell.key(code, is_down, event.repeat, event.text.as_deref());
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => shell.commit(&text),
            WindowEvent::Ime(Ime::Preedit(text, _)) => shell.preedit(&text),
            WindowEvent::CursorMoved { position, .. } => {
                shell.pointer(Some((position.x as f32, position.y as f32)));
            }
            WindowEvent::CursorLeft { .. } => shell.pointer(None),
            WindowEvent::MouseInput { state, button, .. } => {
                shell.mouse_button(button, state == ElementState::Pressed);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = self.window.scale_factor();
                shell.wheel(notches(delta, scale));
            }
            WindowEvent::Focused(false) => {
                shell.focus_lost();
                self.release_mouse();
            }
            _ => {}
        }
    }
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: anyhow::Error) {
        self.error.get_or_insert(error);
        event_loop.exit();
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(view) = &mut self.view else { return };
        let since_last = self.last_drawn.elapsed();
        let drawn = view.frame(since_last);
        let now = Instant::now();
        self.retry_at = now + RETRY;
        match drawn {
            // `about_to_wait` tries again later. Asking for a redraw here would spin.
            Ok(false) => return,
            Ok(true) => {}
            Err(error) => return self.fail(event_loop, error),
        }
        if view.shell.as_ref().is_some_and(Shell::wants_exit) {
            return event_loop.exit();
        }
        view.window.request_redraw();
        // The frame began this long ago, and the next one covers the time from there.
        self.last_drawn += since_last;
        if let Some(left) = &mut self.frames_left {
            *left = left.saturating_sub(1);
            if *left == 0 {
                event_loop.exit();
            }
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let Some((options, start)) = self.game.take() else {
            return;
        };
        match open(event_loop, options, start) {
            Ok(view) => {
                view.window.request_redraw();
                self.view = Some(view);
                self.last_drawn = Instant::now();
            }
            Err(error) => self.fail(event_loop, error),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            event => {
                if let Some(view) = &mut self.view {
                    view.event(event);
                }
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        // macOS reports motion to windows without focus too, but those never have the mouse.
        if let DeviceEvent::MouseMotion { delta: (x, y) } = event
            && let Some(view) = &mut self.view
            && view.captured
            && let Some(shell) = &mut view.shell
        {
            shell.mouse_motion(x, y);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(view) = &self.view else { return };
        let now = Instant::now();
        if self.frames_left.is_some_and(|left| left > 0) && now - self.last_drawn > STALLED {
            let error = anyhow!("nothing could be drawn for {STALLED:?}. Is the window hidden?");
            return self.fail(event_loop, error);
        }
        if now >= self.retry_at {
            self.retry_at = now + RETRY;
            view.window.request_redraw();
        }
        // A redraw that was asked for wakes the loop earlier.
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.retry_at));
    }

    /// The last call. Quitting from the menu on macOS ends the process right after it, so the
    /// world is closed here and not in `run`.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        let Some(mut view) = self.view.take() else {
            return;
        };
        view.release_mouse();
        let Some(shell) = view.shell.take() else {
            return;
        };
        let started = Instant::now();
        if let Err(error) = shell.close() {
            // If something went wrong before, this may be why.
            self.error = Some(match self.error.take() {
                Some(first) => error.context(format!("{first:#}")),
                None => error,
            });
        }
        tracing::info!("closed in {:.1?}", started.elapsed());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_window_with_focus_captures_the_mouse() {
        assert_eq!(mouse_change(true, true, false), Some(true));
        assert_eq!(mouse_change(true, false, false), None);
        assert_eq!(mouse_change(false, true, false), None);
        assert_eq!(mouse_change(false, true, true), Some(false));
        assert_eq!(mouse_change(true, true, true), None);
        // Even if nothing has said that the focus is gone.
        assert_eq!(mouse_change(true, false, true), Some(false));
    }

    #[test]
    fn every_report_of_a_wheel_is_a_notch_and_touchpads_add_up() {
        let lines = |y| notches(MouseScrollDelta::LineDelta(0.0, y), 2.0);
        assert_eq!([0.1, -7.0, 0.0].map(lines), [1.0, -1.0, 0.0]);
        let pixels = MouseScrollDelta::PixelDelta((0.0, -40.0).into());
        assert_eq!(notches(pixels, 2.0), -0.5);
    }

    #[test]
    fn a_long_pause_is_a_short_step() {
        assert_eq!(step(Duration::from_millis(8)), 0.008);
        assert_eq!(step(LONGEST_STEP), 0.1);
        assert_eq!(step(Duration::from_secs(3600)), 0.1);
    }
}
