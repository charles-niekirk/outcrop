//! The game in a window.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow};
use outcrop_audio::AudioEngine;
use outcrop_client::{Action, ActionState, Button, Input};
use outcrop_render::{Gpu, WindowSurface};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{DeviceEvent, DeviceId, ElementState, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::PhysicalKey,
    window::{CursorGrabMode, Window, WindowId},
};

use crate::game::{Game, Setup};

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
fn mouse_change(actions: &ActionState, has_focus: bool, captured: bool) -> Option<bool> {
    let lets_go = !has_focus || actions.pressed(Action::ReleaseMouse);
    if captured {
        lets_go.then_some(false)
    } else {
        (!lets_go && actions.pressed(Action::CaptureMouse)).then_some(true)
    }
}

/// Keeps clicks from breaking and placing blocks unless the mouse was captured `before` them. The
/// click that captures it does neither, however long the button stays down.
fn hold_fire(input: &mut Input, before: bool) {
    if !before {
        input.cancel(Action::Break);
        input.cancel(Action::Place);
    }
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
    game: Game,
    surface: WindowSurface,
    gpu: Gpu,
    window: Arc<Window>,
    input: Input,
    /// Whether the mouse turns the view. Only ever begins with a click into the window.
    captured: bool,
}

struct App {
    /// Taken when the window opens.
    setup: Option<Setup>,
    view: Option<View>,
    /// Counts only frames that were drawn.
    frames_left: Option<u32>,
    last_drawn: Instant,
    retry_at: Instant,
    /// winit callbacks cannot return errors, so the first one is kept and returned from `run`.
    error: Option<anyhow::Error>,
}

/// Opens the window and runs until it closes, or until `frames` frames were drawn.
pub fn run(setup: Setup, frames: Option<u32>) -> Result<()> {
    let event_loop = EventLoop::new().context("no display")?;
    let mut app = App {
        setup: Some(setup),
        view: None,
        frames_left: frames,
        last_drawn: Instant::now(),
        retry_at: Instant::now(),
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

fn open(event_loop: &ActiveEventLoop, setup: Setup) -> Result<View> {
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
    let packs = setup.packs.clone();
    let mut game = Game::open(&gpu, surface.format(), surface.size(), setup)?;
    game.set_audio(AudioEngine::open(&packs));
    game.show_overlay(true);
    game.show_aim(true);
    // Whoever plays begins on foot. Scripts and benchmarks begin flying.
    game.client_mut().player.set_flying(false);
    Ok(View {
        game,
        surface,
        gpu,
        window,
        input: Input::default(),
        captured: false,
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
            Err(error) => tracing::warn!("the mouse cannot be captured: {error}"),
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
        let has_focus = self.window.has_focus();
        let before = self.captured;
        match mouse_change(self.input.actions(), has_focus, self.captured) {
            Some(true) => self.capture_mouse(),
            Some(false) => self.release_mouse(),
            None => {}
        }
        hold_fire(&mut self.input, before);
        let Some(frame) = self.surface.acquire(&self.gpu) else {
            return Ok(false);
        };
        let target = frame.texture.create_view(&Default::default());
        self.game.frame(
            &target,
            self.input.actions(),
            step(since_last),
            self.window.scale_factor() as f32,
        )?;
        self.input.end_frame();
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        Ok(true)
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
        let Some(setup) = self.setup.take() else {
            return;
        };
        match open(event_loop, setup) {
            Ok(view) => {
                view.window.request_redraw();
                self.view = Some(view);
                self.last_drawn = Instant::now();
            }
            Err(error) => self.fail(event_loop, error),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(view) = &mut self.view else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                view.surface.resize(&view.gpu, size.width, size.height);
                view.game.resize(view.surface.size());
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let is_down = event.state == ElementState::Pressed;
                    view.input.button(Button::Key(code), is_down);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let is_down = state == ElementState::Pressed;
                view.input.button(Button::Mouse(button), is_down);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = view.window.scale_factor();
                view.input.wheel(notches(delta, scale));
            }
            // Nobody will say which keys are released from now on.
            WindowEvent::Focused(false) => {
                view.input.release_all();
                view.release_mouse();
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        // macOS reports motion to windows without focus too, but those never have the mouse.
        if let DeviceEvent::MouseMotion { delta: (x, y) } = event
            && let Some(view) = &mut self.view
            && view.captured
        {
            view.input.mouse_motion(x, y);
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
        let started = Instant::now();
        if let Err(error) = view.game.close() {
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
    fn only_a_click_into_a_window_with_focus_captures_the_mouse() {
        let pressed = |actions: &[Action]| {
            let mut state = ActionState::default();
            actions.iter().for_each(|action| state.press(*action));
            state
        };
        let nothing = pressed(&[]);
        let click = pressed(&[Action::CaptureMouse]);
        let escape = pressed(&[Action::ReleaseMouse]);
        let both = pressed(&[Action::CaptureMouse, Action::ReleaseMouse]);

        assert_eq!(mouse_change(&click, true, false), Some(true));
        assert_eq!(mouse_change(&click, false, false), None);
        for actions in [&nothing, &escape, &both] {
            assert_eq!(mouse_change(actions, true, false), None);
        }

        for actions in [&escape, &both] {
            assert_eq!(mouse_change(actions, true, true), Some(false));
        }
        for actions in [&nothing, &click] {
            assert_eq!(mouse_change(actions, true, true), None);
            // Even if nothing has said that the focus is gone.
            assert_eq!(mouse_change(actions, false, true), Some(false));
        }
    }

    #[test]
    fn the_click_that_captures_the_mouse_does_not_dig() {
        let left = Button::Mouse(winit::event::MouseButton::Left);
        let mut input = Input::default();
        let digs = |input: &Input| {
            input.actions().pressed(Action::Break) || input.actions().held(Action::Break)
        };
        input.button(left, true);
        assert_eq!(mouse_change(input.actions(), true, false), Some(true));
        hold_fire(&mut input, false);
        assert!(!digs(&input));
        // Captured from here on, with the button still down.
        for _ in 0..3 {
            input.end_frame();
            hold_fire(&mut input, true);
            assert!(!digs(&input));
        }
        input.button(left, false);
        input.button(left, true);
        hold_fire(&mut input, true);
        assert!(digs(&input));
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
