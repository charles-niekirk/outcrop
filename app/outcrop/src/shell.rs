//! The game as a player has it: the menus, the worlds behind them and the settings.
//!
//! The window hands on what the player does and calls [`Shell::frame`]. Tests do the same without
//! a window. Whatever takes time with a world goes to the [`Worker`].

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{Context as _, Result};
use outcrop_audio::{AudioEngine, Group, SoundId};
use outcrop_client::{
    Action, ActionState, Button, Controls, FIELD_OF_VIEW, Input, MenuAction, Notch, SENSITIVITY,
    Settings, SettingsFile, VIEW_DISTANCE, VOLUME, ViewDistance,
};
use outcrop_content::Content;
use outcrop_render::{Camera, Fog, FrameInput, Gpu, Renderer, UiPass, wgpu};
use outcrop_save::{Problem, WorldEntry};
use outcrop_sim::TransportKind;
use outcrop_types::{BlockPos, DAY_TICKS, GameMode, WorldTime};
use outcrop_ui::screens::death::Death;
use outcrop_ui::screens::menu::{
    KeyRow, Limits, Message, Pause, Request, RowProblem, Title, Values, Wait, WaitFor, Waiting,
    WorldRow, Worlds,
};
use outcrop_ui::{
    Art, EditKey, Hud, Lang, PointerButton, ScreenCtx, ScreenStack, Slot, Ui, UiEvent, Way,
    scale_for,
};
use winit::{event::MouseButton, keyboard::KeyCode};

use crate::{
    game::{Game, NEW_WORLD, Setup, Vantage},
    host::Timing,
    worker::{Done, Folders, Task, Tools, Which, Worker},
};

/// The world behind the title screen: any will do, as long as it looks inviting.
const TITLE_SEED: u64 = 1;
/// It is only there to be looked at, so it costs little.
const TITLE_VIEW: u8 = 6;
/// Mid-morning.
const TITLE_TIME: WorldTime = WorldTime(DAY_TICKS / 8);
/// How far above the ground it is looked at, and where the view points.
const TITLE_VANTAGE: Vantage = Vantage {
    rise: 22.0,
    yaw: 0.6,
    pitch: -0.28,
};
/// Radians a second.
const TITLE_TURN: f32 = 0.04;

/// Seconds before the wait screen shows itself. Most things are over by then.
const QUIET: f64 = 0.25;
/// Seconds without an answer from the server after which the wait screen says so.
const SLOW: f64 = 15.0;
/// Columns around the player that are there before a world is shown.
const NEAR: u8 = 2;
/// Seconds after those that are enough to draw them, if meshing goes on further out.
const DRAWN: f64 = 1.0;
/// Seconds after which a world is shown however much of it is missing.
const LOADING: f64 = 10.0;

/// What is shown first.
pub enum Start {
    /// The title screen.
    Title,
    /// A world right away, as the command line says.
    World(Box<Setup>),
}

pub struct Options {
    pub packs: Vec<PathBuf>,
    pub content: Arc<Content>,
    /// `None` reads and writes neither worlds nor settings. Then there is no title screen.
    pub folders: Option<Folders>,
    pub transport: TransportKind,
    /// In place of the view distance of the settings, until the player changes that.
    pub view: Option<ViewDistance>,
    /// Silent in tests.
    pub audio: AudioEngine,
}

/// The game that runs.
struct Running {
    game: Game,
    /// Behind the title screen, and not for playing.
    title: bool,
}

/// What the player is at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// The title screen, and whatever was opened from it.
    Menu,
    /// The worker is opening a world.
    Opening,
    /// The world is there but not yet to be seen. `near` is for how long its middle has been.
    Loading {
        near: Option<f64>,
    },
    Playing,
    /// The worker is saving a world that was left.
    Leaving {
        quit: bool,
    },
}

/// What the worker is asked for besides opening and closing.
enum Busy {
    /// The list, to show it.
    Listing,
    Deleting,
    /// The list again, after a world was moved to here.
    Refreshing(String),
}

pub struct Shell {
    gpu: Gpu,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    packs: Vec<PathBuf>,
    content: Arc<Content>,
    transport: TransportKind,
    art: Art,
    ui: Ui,
    screens: ScreenStack,
    hud: Hud,
    ctx: ScreenCtx,
    /// Draws the menus while there is no world.
    bare: Renderer,
    running: Option<Running>,
    /// `None` keeps nothing.
    worker: Option<Worker>,
    state: State,
    /// Whether the player has been shown that they died.
    died: bool,
    busy: Option<Busy>,
    /// Seconds since [`Self::state`] or [`Self::busy`] last changed.
    since: f64,
    /// What the worker listed last.
    listed: Vec<WorldEntry>,
    /// Messages that wait until nothing else is on top of the screens. See [`Self::complain`].
    held: Vec<Message>,
    settings: Settings,
    /// Whether the settings are different from their file.
    unsaved: bool,
    view_override: Option<ViewDistance>,
    input: Input,
    /// While no world is being played, which has it otherwise.
    audio: Option<AudioEngine>,
    /// Which of [`Action::REBINDABLE`] waits for a button.
    capture: Option<usize>,
    /// Whether the inventory has been opened and the server not yet told that it is closed.
    inventory: bool,
    /// What the inventory has asked of the client, for tests to count.
    #[cfg(test)]
    asked: Vec<outcrop_protocol::InventoryAction>,
    shift: bool,
    /// The command key, or the one with the system's logo. Not Control, which some keyboards
    /// report while AltGr types a character, and whose shortcuts give no characters anyway.
    command: bool,
    pointer: Option<(f32, f32)>,
    wants_mouse: bool,
    /// Whether the window has the mouse, which it may not have even if it is wanted.
    captured: bool,
    exit: bool,
    /// Of the title screen's view.
    yaw: f32,
    /// Something went wrong on the way out.
    failure: Option<anyhow::Error>,
}

impl Shell {
    pub fn new(
        gpu: Gpu,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        options: Options,
        start: Start,
    ) -> Result<Self> {
        let Options {
            packs,
            content,
            folders,
            transport,
            view,
            audio,
        } = options;
        let art = Art::load(&packs)?;
        let ui = Ui::new(&art, Lang::load(&packs, "en")?);
        let mut bare = Renderer::new(&gpu, format, size);
        let pass = UiPass::new(&bare.setup(), &art);
        bare.add(pass);
        let (worker, settings) = match folders {
            Some(folders) => {
                let (file, settings) = SettingsFile::load(&folders.config);
                let tools = Tools {
                    packs: packs.clone(),
                    content: Arc::clone(&content),
                    folders,
                    file,
                };
                (Some(Worker::start(tools)?), settings)
            }
            None => (None, Settings::default()),
        };
        let mut shell = Self {
            gpu,
            format,
            size,
            packs,
            content,
            transport,
            art,
            ui,
            screens: ScreenStack::new(),
            hud: Hud::default(),
            ctx: ScreenCtx::default(),
            bare,
            running: None,
            worker,
            state: State::Menu,
            died: false,
            busy: None,
            since: 0.0,
            listed: Vec::new(),
            held: Vec::new(),
            settings,
            unsaved: false,
            view_override: view,
            input: Input::default(),
            audio: Some(audio),
            capture: None,
            inventory: false,
            #[cfg(test)]
            asked: Vec::new(),
            shift: false,
            command: false,
            pointer: None,
            wants_mouse: false,
            captured: false,
            exit: false,
            yaw: TITLE_VANTAGE.yaw,
            failure: None,
        };
        shell.input.set_bindings(shell.settings.controls.bindings());
        shell.apply_volumes();
        shell.describe_keys();
        match start {
            Start::Title => shell.show_title(),
            Start::World(mut setup) => {
                setup.view = shell.view();
                shell.play(*setup)?;
                shell.state = State::Playing;
            }
        }
        Ok(shell)
    }

    // What the window asks.

    /// Whether the mouse should turn the view.
    pub fn wants_mouse(&self) -> bool {
        self.wants_mouse && self.screens.is_empty() && self.state == State::Playing
    }

    /// Says whether the mouse is captured now.
    pub fn set_captured(&mut self, captured: bool) {
        self.captured = captured;
    }

    /// The window could not take the mouse. The next click asks again.
    pub fn mouse_refused(&mut self) {
        self.wants_mouse = false;
    }

    pub fn vsync(&self) -> bool {
        self.settings.video.vsync
    }

    pub fn wants_exit(&self) -> bool {
        self.exit
    }

    /// Where text is being typed, in pixels: see [`Ui::text_area`].
    pub fn text_area(&self) -> Option<[u32; 4]> {
        self.ui.text_area()
    }

    // What the player does.

    /// Whether what the player does goes to a menu and not into the world.
    fn in_menu(&self) -> bool {
        !self.screens.is_empty() || self.state != State::Playing
    }

    pub fn key(&mut self, key: KeyCode, is_down: bool, repeat: bool, text: Option<&str>) {
        match key {
            KeyCode::ShiftLeft | KeyCode::ShiftRight => {
                self.shift = is_down;
                if self.in_menu() {
                    self.ui.push(UiEvent::Shift(is_down));
                }
            }
            KeyCode::SuperLeft | KeyCode::SuperRight => self.command = is_down,
            _ => {}
        }
        // A release is always heard, or a key that was down when a menu opened would stay down.
        if !is_down {
            self.input.button(Button::Key(key), false);
            return;
        }
        if !self.in_menu() {
            // A key that repeats was pressed before. If a menu has closed since, it holds what it
            // does but does not begin it again.
            if repeat {
                self.input.hold(Button::Key(key));
            } else {
                self.input.button(Button::Key(key), true);
            }
            return;
        }
        if self.capture.is_some() && key != KeyCode::Escape {
            if !repeat {
                self.bind(Button::Key(key));
            }
            return;
        }
        let typing = self.ui.text_area().is_some();
        // Before what the key does in menus: see `kept_by_inventory` for which of them do.
        if !typing && self.inventory_button(Button::Key(key), repeat) {
            return;
        }
        if let Some(action) = MenuAction::of(key, self.shift, typing) {
            if repeat && !action.repeats() {
                return;
            }
            self.ui.push(event(action, repeat));
        } else if typing
            && !self.command
            && let Some(text) = text
        {
            text.chars()
                .filter(|c| !c.is_control())
                .for_each(|c| self.ui.push(UiEvent::Text(c)));
        }
    }

    /// Text that an input method has finished.
    pub fn commit(&mut self, text: &str) {
        self.ui.set_preedit("");
        if self.in_menu() {
            self.ui.push_text(text);
        }
    }

    pub fn preedit(&mut self, text: &str) {
        self.ui.set_preedit(text);
    }

    pub fn mouse_button(&mut self, button: MouseButton, is_down: bool) {
        if !is_down {
            self.input.button(Button::Mouse(button), false);
        }
        if !self.in_menu() {
            if is_down {
                self.input.button(Button::Mouse(button), true);
            }
            return;
        }
        // The left button uses the menu, so it is bound by a button of the menu.
        if self.capture.is_some() && button != MouseButton::Left {
            if is_down {
                self.bind(Button::Mouse(button));
            }
            return;
        }
        let button = match button {
            MouseButton::Left => PointerButton::Primary,
            MouseButton::Right => PointerButton::Secondary,
            other => {
                if is_down {
                    self.inventory_button(Button::Mouse(other), false);
                }
                return;
            }
        };
        self.ui.push(if is_down {
            UiEvent::Press(button)
        } else {
            UiEvent::Release(button)
        });
    }

    /// Notches of the wheel, positive away from the player.
    pub fn wheel(&mut self, notches: f64) {
        if !self.in_menu() {
            self.input.wheel(notches);
        } else if self.capture.is_some() {
            if notches != 0.0 {
                let notch = if notches > 0.0 {
                    Notch::Up
                } else {
                    Notch::Down
                };
                self.bind(Button::Wheel(notch));
            }
        } else {
            self.ui.push(UiEvent::Scroll(notches as f32));
        }
    }

    /// Where the pointer is, in pixels of the picture.
    pub fn pointer(&mut self, at: Option<(f32, f32)>) {
        self.pointer = at;
        if self.in_menu() {
            self.ui.push(match at {
                Some((x, y)) => UiEvent::Pointer { x, y },
                None => UiEvent::PointerGone,
            });
        }
    }

    /// The mouse has moved while it was captured.
    pub fn mouse_motion(&mut self, x: f64, y: f64) {
        if self.wants_mouse() {
            self.input.mouse_motion(x, y);
        }
    }

    /// The window has lost the focus: nobody will say which keys are released from now on.
    pub fn focus_lost(&mut self) {
        self.input.release_all();
        (self.shift, self.command) = (false, false);
        self.ui.push(UiEvent::Shift(false));
        // A button of the mouse may come up where nobody hears of it, which ends a drag.
        self.ui.push(UiEvent::PointerGone);
        if self.state == State::Playing && self.screens.is_empty() {
            self.open_pause();
        }
    }

    pub fn resize(&mut self, size: (u32, u32)) {
        self.size = size;
        self.bare.resize(size);
        if let Some(running) = &mut self.running {
            running.game.resize(size);
        }
    }

    // A frame.

    /// Advances everything by `dt` seconds and draws it to `target`. `scale` is that of the
    /// window.
    pub fn frame(&mut self, target: &wgpu::TextureView, dt: f64, scale: f32) -> Result<()> {
        self.since += dt;
        while let Some(done) = self.worker.as_ref().and_then(Worker::answer) {
            self.answered(done);
        }
        if let State::Loading { near } = self.state {
            self.load(near, dt);
        }
        self.show_held();
        self.watch_health();
        if self.state == State::Playing
            && self.screens.is_empty()
            && in_world(&mut self.input, &mut self.wants_mouse, self.captured)
        {
            self.open_pause();
        }
        self.open_inventory();
        self.run_screens(dt as f32);
        self.draw(target, dt, scale);
        self.input.end_frame();
        Ok(())
    }

    fn run_screens(&mut self, dt: f32) {
        let was_open = !self.screens.is_empty();
        self.ctx.elapsed = dt;
        self.ctx.menu.largest_scale = scale_for(self.size, None) as i32;
        self.describe_wait();
        let shown = self.values();
        self.ctx.menu.values = shown.clone();
        self.ui
            .resize(self.size, chosen_scale(self.settings.video.ui_scale));
        self.fill_items();
        self.screens.frame(&mut self.ui, &mut self.ctx);
        self.use_items();
        if self.ctx.menu.values != shown {
            self.take_values(&shown);
        }
        let clicked = self.ctx.menu.take_click();
        for request in self.ctx.menu.take_requests() {
            self.request(request);
        }
        if clicked {
            self.click();
        }
        // Back from the pause menu into the world.
        if was_open && self.screens.is_empty() && self.state == State::Playing {
            self.wants_mouse = true;
        }
        if self.screens.is_empty() && self.state == State::Playing {
            self.show_hud();
        }
    }

    /// What the player sees besides the world while they are in it.
    fn show_hud(&mut self) {
        self.name_items();
        let Some(Running { game, title: false }) = &mut self.running else {
            return;
        };
        if !game.client().has_joined() {
            return;
        }
        let icons = game.icons(self.ui.draw_list().scale());
        let carried = game.client().items();
        let creative = carried.is_creative();
        let own = carried.own();
        let slots = self.hud.hotbar.iter_mut().zip(&own.items().hotbar);
        for ((slot, stack), i) in slots.zip(0..) {
            *slot = Slot {
                icon: stack.and_then(|stack| icons.get(stack.item)),
                count: stack.map_or(0, |stack| stack.count.get().into()),
                selected: i == own.held_slot(),
                wear: self.ctx.items.catalog.wear(*stack),
            };
        }
        let item = own.held().map(|held| held.item);
        let name = item.map_or("", |item| self.ctx.items.catalog.name(item));
        (self.hud.held_name).update(own.held_slot(), item, name, self.ctx.elapsed);
        let client = game.client();
        self.hud.vitals = client.vitals().filter(|_| !creative);
        self.hud.eating = client.eating();
        self.hud.draw(&mut self.ui);
    }

    /// Puts the death screen up when the player dies, and waits for the world about them when
    /// they begin again.
    fn watch_health(&mut self) {
        let Some(Running { game, title: false }) = &self.running else {
            self.died = false;
            return;
        };
        let dead = game.client().is_dead();
        if self.state != State::Playing || dead == self.died {
            return;
        }
        self.died = dead;
        self.screens.clear(&mut self.ui);
        self.input.release_all();
        self.wants_mouse = false;
        if dead {
            self.screens.push(Death);
            self.point();
        } else {
            self.state = State::Loading { near: None };
            self.since = 0.0;
            self.describe_wait();
            self.screens.push(Wait);
        }
    }

    fn draw(&mut self, target: &wgpu::TextureView, dt: f64, scale: f32) {
        let covered = !self.screens.is_empty();
        let Some(running) = &mut self.running else {
            let camera = Camera {
                position: glam::DVec3::ZERO,
                yaw: 0.0,
                pitch: 0.0,
                fov_y: 1.0,
                aspect: self.bare.aspect(),
            };
            let mut input = FrameInput::new(camera);
            input.fog = Fog {
                colour: glam::Vec3::new(0.017, 0.012, 0.023),
                ..input.fog
            };
            if let Some(pass) = self.bare.pass_mut::<UiPass>() {
                pass.show(self.ui.draw_list());
            }
            self.bare.render(target, &input);
            return;
        };
        running.game.set_covered(covered);
        running.game.show_ui(self.ui.draw_list());
        if running.title {
            self.yaw = (self.yaw + TITLE_TURN * dt as f32) % std::f32::consts::TAU;
            running.game.set_vantage(Some(Vantage {
                yaw: self.yaw,
                ..TITLE_VANTAGE
            }));
        }
        let still = ActionState::default();
        let actions = if covered || running.title {
            &still
        } else {
            self.input.actions()
        };
        if let Err(error) = running.game.frame(target, actions, dt, scale) {
            self.lost(&error);
        }
    }

    fn describe_wait(&mut self) {
        let waiting = &mut self.ctx.menu.waiting;
        let (what, opaque, cancel) = match self.state {
            State::Opening => (WaitFor::Opening, false, false),
            State::Loading { .. } => (WaitFor::Loading, true, true),
            State::Leaving { .. } => (WaitFor::Saving, true, false),
            State::Menu | State::Playing => (WaitFor::Listing, false, false),
        };
        waiting.what = what;
        waiting.opaque = opaque;
        waiting.cancel = cancel;
        waiting.quiet = !opaque && self.since < QUIET;
        waiting.slow = matches!(self.state, State::Loading { .. })
            && self.since > SLOW
            && !(self.running.as_ref()).is_some_and(|r| r.game.client().has_joined());
    }

    // The settings.

    fn view(&self) -> ViewDistance {
        let chosen = || ViewDistance::new(narrow(self.settings.video.view_distance));
        self.view_override.unwrap_or_else(chosen)
    }

    /// The settings as the screens show them.
    fn values(&self) -> Values {
        let range =
            |range: std::ops::RangeInclusive<u32>| whole(*range.start())..=whole(*range.end());
        let Settings {
            video,
            audio,
            controls,
        } = &self.settings;
        Values {
            view_distance: self.view().columns().into(),
            field_of_view: whole(video.field_of_view),
            vsync: video.vsync,
            ui_scale: whole(video.ui_scale),
            sensitivity: whole(controls.sensitivity),
            volumes: [
                audio.master,
                audio.blocks,
                audio.creatures,
                audio.ambience,
                audio.interface,
            ]
            .map(whole),
            limits: Limits {
                view_distance: range(VIEW_DISTANCE),
                field_of_view: range(FIELD_OF_VIEW),
                sensitivity: range(SENSITIVITY),
                volume: range(VOLUME),
            },
        }
    }

    /// Applies what a screen has changed of what it was `shown`.
    fn take_values(&mut self, shown: &Values) {
        let values = self.ctx.menu.values.clone();
        let unsigned = |value: i32| u32::try_from(value).unwrap_or(0);
        self.unsaved = true;
        if values.view_distance != shown.view_distance {
            self.view_override = None;
            self.settings.video.view_distance = unsigned(values.view_distance);
        }
        let video = &mut self.settings.video;
        video.field_of_view = unsigned(values.field_of_view);
        video.vsync = values.vsync;
        video.ui_scale = unsigned(values.ui_scale);
        let audio = &mut self.settings.audio;
        [
            audio.master,
            audio.blocks,
            audio.creatures,
            audio.ambience,
            audio.interface,
        ] = values.volumes.map(unsigned);
        if values.sensitivity != shown.sensitivity {
            self.settings.controls.sensitivity = unsigned(values.sensitivity);
            self.input.set_bindings(self.settings.controls.bindings());
        }
        self.settings.clamp();
        self.apply_volumes();
        let view = self.view();
        let fov = self.settings.video.field_of_view as f32;
        if let Some(running) = &mut self.running {
            running.game.set_fov(fov);
            if !running.title
                && let Err(error) = running.game.set_view_distance(view)
            {
                tracing::warn!("the view distance cannot be changed: {error:#}");
            }
        }
    }

    fn audio(&mut self) -> Option<&mut AudioEngine> {
        match &mut self.audio {
            Some(audio) => Some(audio),
            None => self.running.as_mut().map(|r| r.game.audio_mut()),
        }
    }

    fn apply_volumes(&mut self) {
        let audio = &self.settings.audio;
        let percent = [
            audio.master,
            audio.blocks,
            audio.creatures,
            audio.ambience,
            audio.interface,
        ];
        if let Some(engine) = self.audio() {
            for (group, percent) in Group::ALL.into_iter().zip(percent) {
                engine.set_volume(group, percent as f32 / 100.0);
            }
        }
    }

    fn click(&mut self) {
        if let Some(audio) = self.audio() {
            audio.play(SoundId::Click, None);
        }
    }

    /// Says on the screen of the keys what is bound to what.
    fn describe_keys(&mut self) {
        self.ctx.menu.keys = key_rows(&self.settings.controls);
        self.ctx.items.throw_key = inventory::throw_key(&self.settings.controls);
    }

    fn keys_changed(&mut self) {
        self.unsaved = true;
        self.input.set_bindings(self.settings.controls.bindings());
        self.describe_keys();
        if let Some(running) = &mut self.running {
            running.game.show_keys(&self.settings.controls);
        }
    }

    /// Binds the action that waits to this button, if it is one that can be bound.
    fn bind(&mut self, button: Button) {
        if button.name().is_none() {
            return;
        }
        if let Some(&action) = self.capture.and_then(|i| Action::REBINDABLE.get(i)) {
            self.settings.controls.bind(action, button);
            self.keys_changed();
        }
        self.capture = None;
        self.screens.pop(&mut self.ui);
        self.point();
    }

    fn save_settings(&mut self) {
        if let Some(worker) = &self.worker
            && std::mem::take(&mut self.unsaved)
        {
            worker.ask(Task::Save(self.settings.clone()));
        }
    }

    // What the screens ask for.

    fn request(&mut self, request: Request) {
        match request {
            Request::ListWorlds => {
                if self.state == State::Menu && self.busy.is_none() {
                    self.ask(Busy::Listing, Task::List);
                }
            }
            Request::Create {
                name,
                seed,
                survival,
            } => {
                let shown = match name.trim() {
                    "" => NEW_WORLD,
                    name => name,
                }
                .to_owned();
                let which = Which::New {
                    name,
                    seed,
                    survival,
                };
                self.open(which, shown);
            }
            Request::Play(id) => {
                let found = self.listed.iter().find(|world| world.id == id);
                if let Some(world) = found {
                    let (folder, name) = (world.folder.clone(), world.name());
                    self.open(Which::Existing(folder), name);
                }
            }
            Request::Delete(id) => {
                if self.state == State::Menu && self.busy.is_none() {
                    self.ask(Busy::Deleting, Task::Delete(id));
                }
            }
            Request::Leave => self.leave(false),
            Request::Cancel => {
                if matches!(self.state, State::Loading { .. }) {
                    self.leave(false);
                }
            }
            Request::Quit => match self.state {
                State::Playing | State::Loading { .. } => self.leave(true),
                _ => self.exit = true,
            },
            Request::Rebind(i) => self.capture = Some(i),
            Request::BindLeft => {
                // The screen closes itself.
                let action = self.capture.take();
                if let Some(&action) = action.and_then(|i| Action::REBINDABLE.get(i)) {
                    let left = Button::Mouse(MouseButton::Left);
                    self.settings.controls.bind(action, left);
                    self.keys_changed();
                }
            }
            Request::CancelRebind => self.capture = None,
            Request::ResetKeys => {
                self.settings.controls.keys.clear();
                self.keys_changed();
            }
            Request::SaveSettings => self.save_settings(),
            Request::Respawn => {
                // Until the world around the start is there to be seen.
                self.cover(true);
                if let Some(running) = &mut self.running
                    && let Err(error) = running.game.client_mut().respawn()
                {
                    self.lost(&error.into());
                }
            }
        }
    }

    /// Gives the worker something to do that the player waits for.
    fn ask(&mut self, busy: Busy, task: Task) {
        let Some(worker) = &self.worker else { return };
        worker.ask(task);
        self.busy = Some(busy);
        self.since = 0.0;
        self.ctx.menu.waiting = Waiting::default();
        self.describe_wait();
        self.screens.push(Wait);
    }

    fn open(&mut self, which: Which, name: String) {
        if self.state != State::Menu || self.busy.is_some() {
            return;
        }
        let view = self.view();
        let Some(worker) = &self.worker else { return };
        worker.ask(Task::Open { which, view });
        self.state = State::Opening;
        self.since = 0.0;
        self.ctx.menu.waiting.name = name;
        self.describe_wait();
        self.screens.push(Wait);
    }

    fn answered(&mut self, done: Done) {
        match done {
            Done::Listed(listed) => self.listed(listed),
            Done::Opened(setup) => self.opened(setup),
            Done::Closed(closed) => self.closed(closed),
            Done::Deleted(moved) => match moved {
                Ok(to) => {
                    let to = tilde(&to, std::env::var_os("HOME"));
                    if let Some(worker) = &self.worker {
                        worker.ask(Task::List);
                        self.busy = Some(Busy::Refreshing(to));
                    }
                }
                Err(error) => {
                    self.busy = None;
                    self.screens.pop(&mut self.ui);
                    self.complain("menu.error.delete", format!("{error:#}"));
                }
            },
            Done::NotSaved(why) => {
                self.unsaved = true;
                self.complain("menu.error.settings", why);
            }
        }
    }

    fn listed(&mut self, listed: Result<Vec<WorldEntry>>) {
        let busy = self.busy.take();
        // The wait screen.
        self.screens.pop(&mut self.ui);
        match listed {
            Ok(worlds) => {
                self.ctx.menu.worlds = worlds.iter().map(row).collect();
                self.listed = worlds;
            }
            Err(error) => return self.complain("menu.error.list", format!("{error:#}")),
        }
        match busy {
            Some(Busy::Listing) => {
                self.screens.push(Worlds);
                self.point();
            }
            Some(Busy::Refreshing(to)) => {
                self.screens.push(Message {
                    title: "menu.deleted.title",
                    text: "menu.deleted.text",
                    details: to,
                });
                self.point();
            }
            Some(Busy::Deleting) | None => {}
        }
    }

    fn opened(&mut self, setup: Result<Box<Setup>>) {
        let played = setup.and_then(|setup| self.play(*setup));
        match played {
            Ok(()) => {
                self.cover(true);
                self.state = State::Loading { near: None };
                self.since = 0.0;
                self.describe_wait();
                self.screens.push(Wait);
            }
            Err(error) => {
                tracing::error!("the world cannot be opened: {error:#}");
                self.state = State::Menu;
                // The wait screen.
                self.screens.pop(&mut self.ui);
                if self.running.is_none() {
                    self.show_title();
                }
                self.complain("menu.error.open", format!("{error:#}"));
            }
        }
    }

    /// Starts playing in place of whatever runs.
    fn play(&mut self, mut setup: Setup) -> Result<()> {
        self.stop_title();
        setup.transport = self.transport;
        let mut game = Game::open(&self.gpu, self.format, self.size, setup)?;
        game.add_ui(&self.art);
        game.set_fov(self.settings.video.field_of_view as f32);
        game.show_overlay(true);
        game.show_aim(true);
        game.show_keys(&self.settings.controls);
        // Whoever plays begins on foot. Scripts and benchmarks begin flying.
        game.client_mut().player.set_flying(false);
        if let Some(audio) = self.audio.take() {
            game.set_audio(audio);
        }
        self.screens.clear(&mut self.ui);
        self.hud.held_name.clear();
        self.running = Some(Running { game, title: false });
        self.input.release_all();
        self.wants_mouse = false;
        Ok(())
    }

    fn load(&mut self, near: Option<f64>, dt: f64) {
        let Some(running) = &self.running else { return };
        let client = running.game.client();
        let mut near = near.map(|seconds| seconds + dt);
        if client.has_joined() && near.is_none() {
            let center = BlockPos::containing(client.player.position).column();
            let mut around = ViewDistance::new(NEAR).sent(center);
            if around.all(|pos| client.world.is_surrounded(pos)) {
                near = Some(0.0);
            }
        }
        let drawn = near.is_some_and(|seconds| seconds > DRAWN || client.world.is_meshed());
        // A frame at least has passed since they were there, so their meshes have been asked for.
        let drawn = drawn && near.is_some_and(|seconds| seconds > 0.0);
        if drawn || (client.has_joined() && self.since > LOADING) {
            self.state = State::Playing;
            self.cover(false);
            self.screens.clear(&mut self.ui);
            self.input.release_all();
            self.wants_mouse = true;
        } else {
            self.state = State::Loading { near };
        }
    }

    /// Whether the world of the game is hidden, as behind the loading screen.
    fn cover(&mut self, covered: bool) {
        if let Some(running) = &mut self.running {
            running.game.client_mut().cover(covered);
        }
    }

    fn open_pause(&mut self) {
        self.input.release_all();
        self.wants_mouse = false;
        self.screens.push(Pause);
        self.point();
    }

    /// Says where the pointer is, which a screen that was just opened has not heard.
    fn point(&mut self) {
        if let Some((x, y)) = self.pointer {
            self.ui.push(UiEvent::Pointer { x, y });
        }
    }

    /// Leaves the world that is being played. It is saved before anything else happens.
    fn leave(&mut self, quit: bool) {
        self.close_inventory();
        self.forget_inventory();
        let Some(running) = self.running.take() else {
            return;
        };
        let (audio, leaving) = running.game.leave();
        self.audio = Some(audio);
        self.input.release_all();
        self.wants_mouse = false;
        self.save_settings();
        self.state = State::Leaving { quit };
        self.since = 0.0;
        self.screens.clear(&mut self.ui);
        match &self.worker {
            Some(worker) => {
                worker.ask(Task::Close {
                    leaving: Box::new(leaving),
                    answer: true,
                });
                self.describe_wait();
                self.screens.push(Wait);
            }
            // Nothing is kept, so it takes no time.
            None => {
                let closed = leaving.close();
                self.closed(closed);
            }
        }
    }

    fn closed(&mut self, closed: Result<()>) {
        let quit = matches!(self.state, State::Leaving { quit: true });
        self.state = State::Menu;
        self.screens.clear(&mut self.ui);
        let failed = closed.err();
        // Not even a player who asked to quit should be left to think that all is saved. They
        // can quit from the title screen once they have read it.
        if failed.is_none() && (quit || self.worker.is_none()) {
            self.exit = true;
            return;
        }
        self.show_title();
        if let Some(error) = failed {
            tracing::error!("the world was not saved properly: {error:#}");
            self.complain("menu.error.save", format!("{error:#}"));
        }
    }

    /// The game has failed, as when the server has closed the connection.
    fn lost(&mut self, error: &anyhow::Error) {
        tracing::error!("the game cannot go on: {error:#}");
        let Some(running) = self.running.take() else {
            return;
        };
        let title = running.title;
        self.forget_inventory();
        let (audio, leaving) = running.game.leave();
        if !title {
            self.audio = Some(audio);
        }
        match &self.worker {
            Some(worker) => worker.ask(Task::Close {
                leaving: Box::new(leaving),
                answer: false,
            }),
            // Without folders there is no menu to go back to.
            None => {
                let closed = leaving.close();
                self.failure = Some(match closed {
                    Ok(()) => anyhow::anyhow!("{error:#}"),
                    Err(also) => also.context(format!("{error:#}")),
                });
                self.exit = true;
                return;
            }
        }
        // The title screen can do without its world.
        if !title {
            self.state = State::Menu;
            self.wants_mouse = false;
            self.show_title();
            self.complain("menu.error.lost", format!("{error:#}"));
        }
    }

    /// Says that something went wrong, as soon as there is room to say it.
    fn complain(&mut self, text: &'static str, details: String) {
        self.held.push(Message {
            title: "menu.error.title",
            text,
            details,
        });
        self.show_held();
    }

    /// Shows the messages that wait. Not over a screen that the game takes away by itself, which
    /// would take the message with it, nor over one that takes the next button.
    fn show_held(&mut self) {
        let settled = matches!(self.state, State::Menu | State::Playing) && self.busy.is_none();
        if !settled || self.capture.is_some() || self.held.is_empty() {
            return;
        }
        for message in std::mem::take(&mut self.held) {
            self.screens.push(message);
        }
        self.point();
    }

    /// The title screen, with its world behind it.
    fn show_title(&mut self) {
        self.screens.clear(&mut self.ui);
        // Nothing waits for a button once its screen is gone.
        self.capture = None;
        self.screens.push(Title {
            version: env!("CARGO_PKG_VERSION").into(),
        });
        self.point();
        self.state = State::Menu;
        self.busy = None;
        if self.running.is_none() {
            match self.open_title() {
                Ok(game) => self.running = Some(Running { game, title: true }),
                // A plain background will do.
                Err(error) => tracing::warn!("no world for the title screen: {error:#}"),
            }
        }
    }

    fn open_title(&self) -> Result<Game> {
        let mut setup = Setup::with_content(
            self.packs.clone(),
            Arc::clone(&self.content),
            TITLE_SEED,
            ViewDistance::new(TITLE_VIEW),
        )?;
        setup.start_time = Some(TITLE_TIME);
        setup.timing = Timing::Live;
        // Without a store, nothing is saved.
        let mut game = Game::open(&self.gpu, self.format, self.size, setup)
            .context("cannot open the world of the title screen")?;
        game.add_ui(&self.art);
        game.set_fov(self.settings.video.field_of_view as f32);
        game.set_vantage(Some(Vantage {
            yaw: self.yaw,
            ..TITLE_VANTAGE
        }));
        Ok(game)
    }

    fn stop_title(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };
        let (_silent, leaving) = running.game.leave();
        match &self.worker {
            Some(worker) => worker.ask(Task::Close {
                leaving: Box::new(leaving),
                answer: false,
            }),
            None => {
                if let Err(error) = leaving.close() {
                    tracing::warn!("the title screen's world did not close: {error:#}");
                }
            }
        }
    }

    /// Saves everything and ends. Waits for it.
    pub fn close(mut self) -> Result<()> {
        let mut failure = self.failure.take();
        self.close_inventory();
        if let Some(running) = self.running.take()
            && let Err(error) = running.game.close()
        {
            failure = failure.or(Some(error));
        }
        self.save_settings();
        if let Some(mut worker) = self.worker.take() {
            for done in worker.finish() {
                // A world that nobody waited for any more is closed by dropping it.
                if let Done::Closed(Err(error)) = done {
                    failure = failure.or(Some(error));
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

/// What is bound to what, a line for every action that can be bound.
fn key_rows(controls: &Controls) -> Vec<KeyRow> {
    let all = Action::REBINDABLE.map(|action| controls.buttons(action));
    let usual = Action::REBINDABLE.map(|action| Controls::default().buttons(action));
    (Action::REBINDABLE.iter().zip(&all))
        .enumerate()
        .map(|(i, (action, buttons))| {
            let names: Vec<_> = buttons.iter().map(|button| button.label()).collect();
            // Some share a button from the start, as they are never wanted at once: those are no
            // mistake.
            let shared = (all.iter().enumerate()).any(|(j, other)| {
                let meant = |b| usual[i].contains(b) && usual[j].contains(b);
                i != j && other.iter().any(|b| buttons.contains(b) && !meant(b))
            });
            let kept = matches!(action, Action::Inventory | Action::Drop)
                && buttons.iter().copied().any(inventory::kept_by_inventory);
            KeyRow {
                text: format!("action.{}", action.name()),
                buttons: names.join(", "),
                shared,
                kept,
            }
        })
        .collect()
}

/// What the buttons of a frame in the world mean for the menus and the mouse. Returns whether
/// to pause.
fn in_world(input: &mut Input, wants_mouse: &mut bool, captured: bool) -> bool {
    if input.actions().pressed(Action::Pause) {
        return true;
    }
    if !captured {
        if input.actions().pressed(Action::CaptureMouse) {
            *wants_mouse = true;
        }
        // Without the mouse nothing breaks or places. The click that captures it does neither,
        // however long the button stays down.
        input.cancel(Action::Break);
        input.cancel(Action::Place);
    }
    false
}

/// What a key does in the menus, as the toolkit hears it.
fn event(action: MenuAction, repeat: bool) -> UiEvent {
    let way = |way| {
        if repeat {
            UiEvent::Repeat(way)
        } else {
            UiEvent::Move(way)
        }
    };
    match action {
        MenuAction::Up => way(Way::Up),
        MenuAction::Down => way(Way::Down),
        MenuAction::Left => way(Way::Left),
        MenuAction::Right => way(Way::Right),
        MenuAction::Next => UiEvent::Next,
        MenuAction::Previous => UiEvent::Previous,
        MenuAction::Confirm => UiEvent::Confirm,
        MenuAction::Cancel => UiEvent::Cancel,
        MenuAction::Alternate => UiEvent::Alternate,
        MenuAction::Mark => UiEvent::Mark,
        MenuAction::Backspace => UiEvent::Edit(EditKey::Backspace),
        MenuAction::Delete => UiEvent::Edit(EditKey::Delete),
        MenuAction::Home => UiEvent::Edit(EditKey::Home),
        MenuAction::End => UiEvent::Edit(EditKey::End),
    }
}

/// The size of the interface that the settings ask for. 0 is the largest that fits.
fn chosen_scale(setting: u32) -> Option<u32> {
    (setting > 0).then_some(setting)
}

fn whole(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn narrow(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

/// A world as the list shows it.
fn row(world: &WorldEntry) -> WorldRow {
    let since = |at: SystemTime| {
        let ago = SystemTime::now().duration_since(at);
        ago.unwrap_or(Duration::ZERO)
    };
    WorldRow {
        id: OsString::from(&world.id),
        name: world.name(),
        survival: (world.meta.as_ref()).map(|meta| meta.game_mode == GameMode::Survival),
        played: world.last_played.map(since),
        bytes: world.bytes,
        problem: world.problem.as_ref().map(|problem| match problem {
            Problem::InUse => RowProblem::InUse,
            Problem::NotClosed => RowProblem::NotClosed,
            Problem::Newer => RowProblem::Newer,
            Problem::Unreadable(why) => {
                tracing::warn!(folder = %world.folder.display(), why, "a world cannot be read");
                RowProblem::Damaged
            }
        }),
    }
}

/// The path with the user's own folder written as `~`.
fn tilde(path: &Path, home: Option<OsString>) -> String {
    let inside = home
        .filter(|home| !home.is_empty())
        .and_then(|home| path.strip_prefix(home).ok());
    match inside {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

mod inventory;
#[cfg(test)]
mod tests;
