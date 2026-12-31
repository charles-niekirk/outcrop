//! The menus and the game together, played by keys as a player would, without a window. Worlds
//! and settings go to temporary folders.

use std::{fs, time::Instant};

use outcrop_protocol::{InventoryAction, Slot, WorldMeta, WorldStore};
use outcrop_render::{Offscreen, testing};
use outcrop_save::RedbStore;
use outcrop_types::{ColumnPos, Error, ItemStack};
use outcrop_ui::screens::menu::{
    Audio, Capture, ConfirmDelete, Controls as ControlsScreen, CreateWorld, Keys, SettingsMenu,
    Video,
};
use outcrop_world::Column;

use super::*;
use crate::assets;

mod inventory;
mod survival;

/// Small, so that a world is soon there. The smallest picture that the menus have to fit.
const SIZE: (u32, u32) = (400, 240);

struct Harness {
    shell: Shell,
    gpu: Gpu,
    target: Offscreen,
    size: (u32, u32),
}

impl Harness {
    /// The game at its title screen, keeping everything below `data`.
    fn new(gpu: &Gpu, data: &Path, size: (u32, u32)) -> Self {
        Self::start(gpu, data, size, None, Start::Title)
    }

    /// The game as the command line starts it, with `view` for `--view-distance`.
    fn start(
        gpu: &Gpu,
        data: &Path,
        size: (u32, u32),
        view: Option<ViewDistance>,
        start: Start,
    ) -> Self {
        let transport = TransportKind::Local;
        Self::over(gpu, data, size, view, start, transport)
    }

    /// Like [`Self::start`], with the messages going this way.
    fn over(
        gpu: &Gpu,
        data: &Path,
        size: (u32, u32),
        view: Option<ViewDistance>,
        start: Start,
        transport: TransportKind,
    ) -> Self {
        let packs = assets::packs(None).unwrap();
        let options = Options {
            content: Content::load(&packs).unwrap(),
            packs,
            folders: Some(Folders::below(data)),
            transport,
            view,
            audio: AudioEngine::silent(),
        };
        let shell = Shell::new(gpu.clone(), Offscreen::FORMAT, size, options, start).unwrap();
        Self {
            shell,
            gpu: gpu.clone(),
            target: Offscreen::new(gpu, size.0, size.1),
            size,
        }
    }

    /// One frame, and waits until the GPU is done with it. A window holds back frames, but here
    /// nothing else does: they would pile up in memory where the GPU is slower than the loop, each
    /// with buffers of its own, until there is none left.
    fn frame(&mut self) {
        (self.shell.frame(self.target.view(), 1.0 / 30.0, 1.0)).unwrap();
        (self.gpu.device.poll(wgpu::PollType::wait_indefinitely())).unwrap();
    }

    fn until(&mut self, what: &str, is_so: impl Fn(&Shell) -> bool) {
        let started = Instant::now();
        while !is_so(&self.shell) {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "waited for {what}: {:?} with {} screens",
                self.shell.state,
                self.shell.screens.len()
            );
            self.frame();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Down and up again, with the frames that the menus take to act on it.
    fn press(&mut self, key: KeyCode) {
        self.shell.key(key, true, false, None);
        self.frame();
        self.shell.key(key, false, false, None);
        self.frame();
        self.frame();
    }

    fn type_text(&mut self, text: &str) {
        for letter in text.chars() {
            let letter = letter.to_string();
            self.shell
                .key(KeyCode::KeyA, true, false, Some(letter.as_str()));
            self.frame();
            self.shell.key(KeyCode::KeyA, false, false, None);
        }
        self.frame();
    }

    /// Goes `tabs` widgets on and uses the one there.
    fn choose(&mut self, tabs: usize) {
        for _ in 0..tabs {
            self.press(KeyCode::Tab);
        }
        self.press(KeyCode::Enter);
    }

    /// Until the menu has nothing left to wait for and shows `screens` screens.
    fn menu(&mut self, screens: usize) {
        self.until(&format!("a menu of {screens}"), |shell| {
            shell.state == State::Menu && shell.busy.is_none() && shell.screens.len() == screens
        });
        // The screen takes no input in the frame after one was used.
        self.frame();
        self.frame();
    }

    fn playing(&mut self) {
        self.until("the world", |shell| {
            shell.state == State::Playing && shell.screens.is_empty()
        });
    }

    fn game(&self) -> &Game {
        &self.shell.running.as_ref().unwrap().game
    }

    /// Writes what is on the screen to the folder that `OUTCROP_SHOTS` names, if it does.
    fn shot(&mut self, name: &str) {
        let Some(folder) = std::env::var_os("OUTCROP_SHOTS") else {
            return;
        };
        self.frame();
        let (width, height) = self.size;
        let file = format!("{name}-{width}x{height}.png");
        let image = self.target.read(&self.gpu).unwrap();
        image.save_png(Path::new(&folder).join(file)).unwrap();
    }

    fn close(self) {
        self.shell.close().unwrap();
    }
}

/// Settings with a view distance that a test can wait for.
fn short_sighted(data: &Path) {
    fs::write(data.join("settings.ron"), "(video: (view_distance: 2))").unwrap();
}

fn worlds_in(folder: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The whole of what a player does with a world: make it, enter it, pause, change how far they
/// see, leave, find it in the list and delete it.
#[test]
fn a_world_is_made_played_left_found_again_and_deleted() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let worlds = data.path().join("worlds");
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);

    // Play, and since there is no world, "New world" comes first.
    game.choose(0);
    game.menu(2);
    assert!(game.shell.ctx.menu.worlds.is_empty());
    game.choose(0);
    game.menu(3);
    // The name, a seed, and past the mode and "Cancel" to "Create".
    game.choose(0);
    game.type_text("Castle");
    game.press(KeyCode::Enter);
    game.press(KeyCode::Tab);
    game.press(KeyCode::Enter);
    game.type_text("12345");
    game.press(KeyCode::Enter);
    game.choose(3);
    game.playing();
    assert!(game.shell.wants_mouse());
    assert_eq!(worlds_in(&worlds), ["castle"]);
    assert_eq!(game.game().client().view().columns(), 2);

    game.press(KeyCode::Escape);
    assert_eq!(game.shell.screens.len(), 1, "paused");
    assert!(!game.shell.wants_mouse());
    // Settings, Video, and one column further.
    game.choose(1);
    game.choose(0);
    assert_eq!(game.shell.screens.len(), 3);
    game.press(KeyCode::ArrowRight);
    assert_eq!(game.shell.settings.video.view_distance, 3);
    assert_eq!(game.game().client().view().columns(), 3);
    game.press(KeyCode::Escape);
    game.press(KeyCode::Escape);
    assert_eq!(game.shell.screens.len(), 1, "the pause menu again");
    let file = data.path().join("settings.ron");
    game.until("the settings on disk", |_| {
        fs::read_to_string(&file).is_ok_and(|text| text.contains("view_distance: 3"))
    });
    // Back into the world, and out again.
    game.press(KeyCode::Escape);
    game.playing();
    assert!(game.shell.wants_mouse());
    game.press(KeyCode::Escape);
    game.choose(2);
    game.menu(1);
    assert!(game.shell.running.as_ref().is_some_and(|r| r.title));

    game.choose(0);
    game.menu(2);
    let listed = &game.shell.ctx.menu.worlds;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Castle");
    assert_eq!(listed[0].survival, Some(false));
    assert_eq!(listed[0].problem, None);
    assert!(listed[0].bytes > 0);
    assert_eq!(game.shell.listed[0].meta.as_ref().unwrap().seed, 12345);

    // "Delete" is next to the world. The question begins with "Keep it".
    game.choose(1);
    assert_eq!(game.shell.screens.len(), 3);
    game.choose(0);
    game.menu(2);
    assert_eq!(worlds_in(&worlds), ["castle"], "kept");
    game.choose(0);
    game.press(KeyCode::Tab);
    game.press(KeyCode::Enter);
    game.menu(3);
    assert_eq!(worlds_in(&worlds), Vec::<String>::new());
    let deleted = data.path().join("deleted-worlds");
    assert_eq!(worlds_in(&deleted), ["castle"]);
    assert!(deleted.join("castle/world.redb").is_file());
    assert!(game.shell.ctx.menu.worlds.is_empty());
    // The message, then back to the title screen.
    game.press(KeyCode::Enter);
    game.menu(2);
    game.press(KeyCode::Escape);
    game.menu(1);
    game.close();
}

/// A world is there as it was left after the game was quit from inside it.
#[test]
fn quitting_from_a_world_saves_it() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);
    game.choose(0);
    game.menu(2);
    game.choose(0);
    game.menu(3);
    game.choose(4);
    game.playing();
    game.press(KeyCode::Escape);
    game.choose(3);
    game.until("the end", Shell::wants_exit);
    game.close();

    let listed = outcrop_save::list_worlds(&data.path().join("worlds")).unwrap();
    assert_eq!(listed.len(), 1);
    let meta = listed[0].meta.as_ref().unwrap();
    assert_eq!(meta.name, "New World");
    assert!(listed[0].problem.is_none(), "closed properly");

    // Closing the window saves too: it is the same as dropping out at any moment.
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);
    game.choose(0);
    game.menu(2);
    game.choose(0);
    game.playing();
    game.close();
    let listed = outcrop_save::list_worlds(&data.path().join("worlds")).unwrap();
    assert!(listed[0].problem.is_none(), "closed properly");
}

/// What the player carries is at the bottom of the screen while they play, and there again when
/// they come back.
#[test]
fn the_hotbar_shows_what_is_carried_and_it_is_kept() {
    let Some(gpu) = testing::gpu() else { return };
    let size = match std::env::var_os("OUTCROP_SHOTS") {
        Some(_) => (1280, 720),
        None => SIZE,
    };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let mut game = Harness::new(&gpu, data.path(), size);
    game.menu(1);
    game.choose(0);
    game.menu(2);
    game.choose(0);
    game.menu(3);
    game.choose(4);
    game.playing();

    let things = [
        ("grass_block", 64),
        ("planks", 17),
        ("torch", 5),
        ("cobble_stairs", 32),
        ("iron_pickaxe", 1),
        ("coal", 9),
        ("starstone", 2),
    ];
    let running = game.shell.running.as_mut().unwrap();
    let mut expected = [None; 9];
    for (i, (name, count)) in (0..).zip(things) {
        let item = running.game.content().items.id(name).unwrap();
        let stack = ItemStack::new(item, count);
        let to = Slot::own(i);
        let done = running
            .game
            .client_mut()
            .act(InventoryAction::Create { to, stack });
        assert!(done.unwrap());
        expected[usize::from(i)] = stack;
    }
    assert!(running.game.client_mut().hold(3).unwrap());
    game.until("the answer", |shell| {
        let game = &shell.running.as_ref().unwrap().game;
        game.client().items().unanswered() == 0
    });
    game.shell
        .running
        .as_mut()
        .unwrap()
        .game
        .show_overlay(false);
    game.frame();
    game.shot("hotbar");
    let shown = &game.shell.hud.hotbar;
    for (i, (slot, (_, count))) in shown.iter().zip(things).enumerate() {
        assert!(slot.icon.is_some(), "{i}");
        assert_eq!((slot.count, slot.selected), (count.into(), i == 3));
    }
    assert!(shown[7].icon.is_none());
    game.press(KeyCode::Escape);
    game.choose(3);
    game.until("the end", Shell::wants_exit);
    game.close();

    let mut game = Harness::new(&gpu, data.path(), size);
    game.menu(1);
    game.choose(0);
    game.menu(2);
    game.choose(0);
    game.playing();
    game.until("the items", |shell| {
        let items = shell.running.as_ref().unwrap().game.client().items();
        !items.own().has_nothing()
    });
    let items = game.game().client().items();
    assert_eq!(items.hotbar(), &expected);
    assert_eq!(items.own().held_slot(), 3);
    game.close();
}

#[test]
fn a_world_that_does_not_open_is_said_and_the_menu_goes_on() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let broken = data.path().join("worlds/broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("world.redb"), b"this is no database").unwrap();
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);
    game.choose(0);
    game.menu(2);
    assert_eq!(
        game.shell.ctx.menu.worlds[0].problem,
        Some(RowProblem::Damaged)
    );
    game.shot("worlds-damaged");
    game.choose(0);
    game.menu(3);
    game.shot("error");
    assert!(game.shell.running.as_ref().is_some_and(|r| r.title));
    assert_eq!(
        fs::read(broken.join("world.redb")).unwrap(),
        b"this is no database"
    );
    // The message goes, and the list is still there and can be left.
    game.press(KeyCode::Enter);
    game.menu(2);
    game.press(KeyCode::Escape);
    game.menu(1);
    game.close();
}

#[test]
fn keys_are_bound_in_the_menu_and_escape_stays() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);
    // Settings, Controls, Key bindings, and the first of them: walking forward.
    game.choose(1);
    game.choose(2);
    game.choose(1);
    assert_eq!(game.shell.screens.len(), 4);
    let bound = |game: &Harness| game.shell.settings.controls.buttons(Action::MoveForward);
    let before = bound(&game);
    game.choose(0);
    assert_eq!(game.shell.screens.len(), 5, "waiting for a button");
    game.shot("capture");
    game.press(KeyCode::Escape);
    assert_eq!(game.shell.screens.len(), 4);
    assert_eq!(bound(&game), before);
    assert_eq!(game.shell.capture, None);

    game.press(KeyCode::Enter);
    game.press(KeyCode::KeyI);
    assert_eq!(game.shell.screens.len(), 4);
    assert_eq!(bound(&game), [Button::Key(KeyCode::KeyI)]);
    assert_eq!(game.shell.ctx.menu.keys[0].buttons, "I");

    // The wheel and the right button can be bound as well.
    game.press(KeyCode::Enter);
    game.shell.wheel(1.0);
    game.frame();
    game.frame();
    assert_eq!(bound(&game), [Button::Wheel(Notch::Up)]);
    game.press(KeyCode::Enter);
    game.shell.mouse_button(MouseButton::Right, true);
    game.shell.mouse_button(MouseButton::Right, false);
    game.frame();
    game.frame();
    assert_eq!(bound(&game), [Button::Mouse(MouseButton::Right)]);
    assert!(game.shell.ctx.menu.keys[0].shared, "it places too");
    let rows = &game.shell.ctx.menu.keys;
    let row = |name: &str| rows.iter().find(|row| row.text == name).unwrap();
    // Those that share a key from the start are as they should be.
    assert!(!row("action.jump").shared && !row("action.sneak").shared);

    // Out of the menus again, by Escape alone, and everything is kept.
    for _ in 0..3 {
        game.press(KeyCode::Escape);
    }
    game.menu(1);
    game.close();
    let (_, settings) = SettingsFile::load(data.path());
    assert_eq!(
        settings.controls.buttons(Action::MoveForward),
        [Button::Mouse(MouseButton::Right)]
    );
}

#[test]
fn a_click_takes_the_mouse_without_digging_and_escape_pauses() {
    let mut input = Input::default();
    let mut wants_mouse = false;
    let left = Button::Mouse(MouseButton::Left);
    let digs = |input: &Input| {
        input.actions().pressed(Action::Break) || input.actions().held(Action::Break)
    };
    input.button(left, true);
    assert!(!in_world(&mut input, &mut wants_mouse, false));
    assert!(wants_mouse);
    assert!(!digs(&input));
    // Captured from here on, with the button still down.
    for _ in 0..3 {
        input.end_frame();
        assert!(!in_world(&mut input, &mut wants_mouse, true));
        assert!(!digs(&input));
    }
    input.button(left, false);
    input.button(left, true);
    assert!(!in_world(&mut input, &mut wants_mouse, true));
    assert!(digs(&input));
    // A window that wants the mouse but does not have it, such as one that has just got the
    // focus back, does not dig with the click that brought it.
    input.button(left, false);
    input.end_frame();
    input.button(left, true);
    assert!(!in_world(&mut input, &mut wants_mouse, false));
    assert!(!digs(&input));
    input.button(Button::Key(KeyCode::Escape), true);
    assert!(in_world(&mut input, &mut wants_mouse, true));
}

/// A world named on the command line, for [`Harness::start`].
fn named() -> Box<Setup> {
    let packs = assets::packs(None).unwrap();
    Box::new(Setup::new(packs, 1, ViewDistance::new(16)).unwrap())
}

/// A store that takes a world in and cannot write it down.
struct Full;

impl WorldStore for Full {
    fn load_meta(&mut self) -> outcrop_types::Result<Option<WorldMeta>> {
        Ok(None)
    }

    fn save_meta(&mut self, _: &WorldMeta) -> outcrop_types::Result<()> {
        Err(Error::Storage("the disk is full".into()))
    }

    fn load_column(&mut self, _: ColumnPos) -> outcrop_types::Result<Option<Column>> {
        Ok(None)
    }

    fn save_columns(&mut self, _: &[Arc<Column>]) -> outcrop_types::Result<()> {
        Err(Error::Storage("the disk is full".into()))
    }
}

#[test]
fn quitting_stays_to_say_that_a_world_was_not_saved() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let mut setup = named();
    setup.store = Some(Box::new(Full));
    let mut game = Harness::start(&gpu, data.path(), SIZE, None, Start::World(setup));
    // A world named like this counts as played at once. Before the server has opened it there
    // is nothing to save.
    game.until("the server", |shell| {
        (shell.running.as_ref()).is_some_and(|r| r.game.client().has_joined())
    });
    game.press(KeyCode::Escape);
    // "Save and quit".
    game.choose(3);
    // The title screen and the message.
    game.menu(2);
    assert!(!game.shell.wants_exit());
    game.press(KeyCode::Enter);
    game.menu(1);
    game.choose(2);
    assert!(game.shell.wants_exit());
    game.close();
}

#[test]
fn a_named_world_is_seen_as_far_as_the_settings_say() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    for (asked, columns) in [(None, 2), (Some(ViewDistance::new(3)), 3)] {
        let game = Harness::start(&gpu, data.path(), SIZE, asked, Start::World(named()));
        assert_eq!(game.game().client().view().columns(), columns);
        game.close();
    }
}

#[test]
fn a_listed_world_that_has_gone_is_not_made_anew() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let worlds = data.path().join("worlds");
    let folder = outcrop_save::create_world_folder(&worlds, "gone").unwrap();
    let content = Content::load(&assets::packs(None).unwrap()).unwrap();
    drop(RedbStore::open(&folder, &content).unwrap());
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);
    game.choose(0);
    game.menu(2);
    fs::remove_dir_all(&folder).unwrap();
    game.choose(0);
    // The title screen, the list and what went wrong.
    game.menu(3);
    assert!(!folder.exists());
    assert!(game.shell.running.as_ref().is_some_and(|r| r.title));
    game.close();
}

/// A message that comes while something else is waited for is not what goes away when that is
/// done, and is still there to be read.
#[test]
fn a_message_waits_until_nothing_else_is_waited_for() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);
    let not_saved = || Done::NotSaved("no room".into());
    // While the list is read.
    game.shell.request(Request::ListWorlds);
    game.shell.answered(not_saved());
    game.menu(3);
    game.press(KeyCode::Enter);
    game.menu(2);
    game.press(KeyCode::Escape);
    game.menu(1);
    // While a world opens and loads.
    game.shell.request(Request::Create {
        name: String::new(),
        seed: "1".into(),
        survival: false,
    });
    game.shell.answered(not_saved());
    game.until("the message over the world", |shell| {
        shell.state == State::Playing && shell.screens.len() == 1
    });
    assert!(!game.shell.wants_mouse());
    game.frame();
    game.press(KeyCode::Enter);
    game.playing();
    assert!(game.shell.wants_mouse());
    game.close();
}

#[test]
fn a_lost_world_takes_the_waiting_for_a_key_with_it() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let mut game = Harness::start(&gpu, data.path(), SIZE, None, Start::World(named()));
    game.playing();
    game.press(KeyCode::Escape);
    // Settings, Controls, Key bindings and the first of them.
    game.choose(1);
    game.choose(2);
    game.choose(1);
    game.choose(0);
    assert_eq!(game.shell.capture, Some(0));
    game.shell.lost(&anyhow::anyhow!("the server is gone"));
    game.menu(2);
    let before = game.shell.settings.controls.buttons(Action::MoveForward);
    game.press(KeyCode::KeyI);
    let after = game.shell.settings.controls.buttons(Action::MoveForward);
    assert_eq!(after, before);
    assert_eq!(game.shell.screens.len(), 2, "the message is still there");
    game.close();
}

/// A block broken in a world that is left by the menu is still gone when it is played again.
#[test]
fn what_was_dug_is_saved_by_leaving_through_the_menu() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);
    game.choose(0);
    game.menu(2);
    game.choose(0);
    game.menu(3);
    game.choose(4);
    game.playing();
    game.shell.set_captured(true);
    // Straight down, and until the player stands on something.
    game.shell.mouse_motion(0.0, 5000.0);
    let block = |shell: &Shell, pos| shell.running.as_ref()?.game.client().world.block(pos);
    let under = |shell: &Shell| Some(shell.running.as_ref()?.game.client().target()?.pos);
    for _ in 0..60 {
        game.frame();
        std::thread::sleep(Duration::from_millis(5));
    }
    game.until("something under the feet", |shell| under(shell).is_some());
    let pos = under(&game.shell).unwrap();
    let there = block(&game.shell, pos).unwrap();
    game.shell.mouse_button(MouseButton::Left, true);
    game.frame();
    game.shell.mouse_button(MouseButton::Left, false);
    game.frame();
    let gone = block(&game.shell, pos).unwrap();
    assert_ne!(gone, there, "nothing was broken");

    game.press(KeyCode::Escape);
    // "Save and leave".
    game.choose(2);
    game.menu(1);
    game.choose(0);
    game.menu(2);
    game.choose(0);
    game.playing();
    game.until("the block", |shell| block(shell, pos).is_some());
    assert_eq!(block(&game.shell, pos), Some(gone));
    game.close();
}

/// What wgpu holds on to, by kind.
fn gpu_resources(gpu: &Gpu) -> [usize; 6] {
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let report = gpu.instance.generate_report().expect("a native device");
    let hub = report.hub_report();
    [
        hub.buffers.num_allocated,
        hub.textures.num_allocated,
        hub.texture_views.num_allocated,
        hub.bind_groups.num_allocated,
        hub.render_pipelines.num_allocated,
        hub.shader_modules.num_allocated,
    ]
}

/// Entering and leaving over and over holds on to nothing more.
#[test]
fn ten_rounds_of_entering_and_leaving_leave_nothing_behind() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);
    game.choose(0);
    game.menu(2);
    game.choose(0);
    game.menu(3);
    game.choose(4);
    let mut rounds = Vec::new();
    for round in 1..=10 {
        game.playing();
        game.press(KeyCode::Escape);
        game.choose(2);
        game.menu(1);
        rounds.push(gpu_resources(&gpu));
        if round < 10 {
            game.choose(0);
            game.menu(2);
            game.choose(0);
        }
    }
    // The title screen's world is there each time, so the counts are of the same things.
    assert_eq!(rounds[9], rounds[1], "{rounds:?}");
    game.close();
}

#[test]
fn a_window_that_loses_the_focus_pauses() {
    let Some(gpu) = testing::gpu() else { return };
    let data = tempfile::tempdir().unwrap();
    short_sighted(data.path());
    let mut game = Harness::new(&gpu, data.path(), SIZE);
    game.menu(1);
    game.shell.focus_lost();
    game.frame();
    assert_eq!(game.shell.screens.len(), 1, "the title needs no pause");
    game.choose(0);
    game.menu(2);
    game.choose(0);
    game.menu(3);
    game.choose(4);
    game.playing();
    // A key that was down is not stuck.
    game.shell.key(KeyCode::KeyW, true, false, None);
    game.shell.focus_lost();
    game.frame();
    assert_eq!(game.shell.screens.len(), 1);
    assert!(!game.shell.wants_mouse());
    assert!(!game.shell.input.actions().held(Action::MoveForward));
    game.close();
}

#[test]
fn a_path_in_the_home_folder_is_short() {
    let home = Some(OsString::from("/home/a"));
    let inside = Path::new("/home/a/worlds/b");
    assert_eq!(tilde(inside, home.clone()), "~/worlds/b");
    assert_eq!(tilde(Path::new("/srv/b"), home), "/srv/b");
    assert_eq!(tilde(inside, None), "/home/a/worlds/b");
}

/// Fixed things for the screens to show.
fn example() -> ScreenCtx {
    let mut ctx = ScreenCtx::default();
    let world = |id: &str, name: &str, survival, minutes: u64, bytes, problem| WorldRow {
        id: id.into(),
        name: name.into(),
        survival,
        played: Some(Duration::from_secs(minutes * 60)),
        bytes,
        problem,
    };
    ctx.menu.worlds = vec![
        world("castle", "Castle", Some(false), 5, 1_300_000, None),
        world(
            "long",
            "A very long name: Highlands of Wm",
            Some(true),
            3000,
            25_000_000,
            None,
        ),
        world(
            "old",
            "Old world",
            None,
            90_000,
            800,
            Some(RowProblem::NotClosed),
        ),
        world(
            "open",
            "Elsewhere",
            Some(false),
            200,
            40_000,
            Some(RowProblem::InUse),
        ),
    ];
    let mut controls = Controls::default();
    controls.bind(Action::Jump, Button::Key(KeyCode::KeyW));
    ctx.menu.keys = key_rows(&controls);
    ctx.menu.largest_scale = 3;
    ctx.menu.waiting = Waiting {
        what: WaitFor::Loading,
        name: "Castle".into(),
        cancel: true,
        slow: true,
        opaque: true,
        quiet: false,
    };
    ctx
}

type Stack = fn(&mut ScreenStack);

/// Every screen of the menus, on whatever it lies on.
const SCREENS: [(&str, Stack); 17] = [
    ("title", |s| {
        s.push(Title {
            version: "0.1.0".into(),
        });
    }),
    ("worlds", |s| s.push(Worlds)),
    ("worlds-empty", |s| s.push(Worlds)),
    ("create", |s| s.push(CreateWorld::default())),
    ("create-survival", |s| {
        s.push(CreateWorld {
            name: "Highlands".into(),
            seed: "glacier".into(),
            survival: true,
        });
    }),
    ("delete", |s| {
        s.push(Worlds);
        s.push(ConfirmDelete {
            id: "long".into(),
            name: "A very long name: Highlands of Wm".into(),
        });
    }),
    ("pause", |s| s.push(Pause)),
    ("settings", |s| s.push(SettingsMenu)),
    ("video", |s| s.push(Video)),
    ("audio", |s| s.push(Audio)),
    ("controls", |s| s.push(ControlsScreen)),
    ("keys", |s| s.push(Keys)),
    ("capture", |s| {
        s.push(Keys);
        s.push(Capture {
            action: "action.toggle_flying".into(),
        });
    }),
    ("loading", |s| s.push(Wait)),
    ("opening", |s| s.push(Wait)),
    ("error", |s| {
        s.push(Message {
            title: "menu.error.title",
            text: "menu.error.open",
            details: "cannot open the world in /Users/somebody/Library/Application \
                      Support/Outcrop/worlds/castle: Database already open. Cannot acquire lock."
                .into(),
        });
    }),
    ("deleted", |s| {
        s.push(Worlds);
        s.push(Message {
            title: "menu.deleted.title",
            text: "menu.deleted.text",
            details: "~/Library/Application Support/Outcrop/deleted-worlds/castle".into(),
        });
    }),
];

/// One screen as it looks in a picture of this size.
fn picture(
    gpu: &Gpu,
    art: &Art,
    name: &str,
    open: Stack,
    size: (u32, u32),
) -> outcrop_render::Image {
    let packs = assets::packs(None).unwrap();
    let mut ui = Ui::new(art, Lang::load(&packs, "en").unwrap());
    let mut ctx = example();
    if name == "worlds-empty" {
        ctx.menu.worlds.clear();
    }
    if name == "opening" {
        ctx.menu.waiting = Waiting {
            what: WaitFor::Opening,
            name: "Castle".into(),
            ..Waiting::default()
        };
    }
    let mut screens = ScreenStack::new();
    open(&mut screens);
    ui.resize(size, None);
    screens.frame(&mut ui, &mut ctx);
    screens.frame(&mut ui, &mut ctx);
    let mut renderer = Renderer::new(gpu, Offscreen::FORMAT, size);
    let mut pass = UiPass::new(&renderer.setup(), art);
    pass.show(ui.draw_list());
    renderer.add(pass);
    let camera = Camera {
        position: glam::DVec3::ZERO,
        yaw: 0.0,
        pitch: 0.0,
        fov_y: 1.0,
        aspect: renderer.aspect(),
    };
    let mut input = FrameInput::new(camera);
    // Something like a sky, to see what a screen lets through.
    input.fog.colour = glam::Vec3::new(0.25, 0.42, 0.62);
    let target = Offscreen::new(gpu, size.0, size.1);
    renderer.render(target.view(), &input);
    target.read(gpu).unwrap()
}

/// The golden images are at the smallest size, where there is the least room.
#[test]
fn every_screen_looks_as_it_did() {
    let Some(gpu) = testing::gpu() else { return };
    let art = Art::load(&assets::packs(None).unwrap()).unwrap();
    let shots = std::env::var_os("OUTCROP_SHOTS").map(PathBuf::from);
    for (name, open) in SCREENS {
        let small = picture(&gpu, &art, name, open, SIZE);
        let golden = format!("menu_{}", name.replace('-', "_"));
        testing::assert_golden(&golden, &small, testing::Tolerance::default());
        if let Some(folder) = &shots {
            let large = picture(&gpu, &art, name, open, (1280, 720));
            for image in [small, large] {
                let file = format!("pr-306-{name}-{}x{}.png", image.width, image.height);
                image.save_png(folder.join(file)).unwrap();
            }
        }
    }
}

/// Not a test of anything: with `OUTCROP_SHOTS`, pictures of the menus over live worlds.
#[test]
fn pictures_over_a_live_world() {
    if std::env::var_os("OUTCROP_SHOTS").is_none() {
        return;
    }
    let Some(gpu) = testing::gpu() else { return };
    for size in [SIZE, (1280, 720)] {
        let data = tempfile::tempdir().unwrap();
        fs::write(
            data.path().join("settings.ron"),
            "(video: (view_distance: 8))",
        )
        .unwrap();
        let mut game = Harness::new(&gpu, data.path(), size);
        game.menu(1);
        let settle = |game: &mut Harness| {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(8) {
                game.frame();
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        settle(&mut game);
        game.shot("live-title");
        game.choose(0);
        game.menu(2);
        game.shot("live-worlds");
        game.choose(0);
        game.menu(3);
        game.shot("live-create");
        game.choose(4);
        game.until("loading", |shell| {
            matches!(shell.state, State::Loading { .. })
        });
        game.frame();
        game.shot("live-loading");
        game.playing();
        settle(&mut game);
        game.shot("live-playing");
        game.press(KeyCode::Escape);
        game.shot("live-pause");
        game.choose(1);
        game.choose(0);
        game.shot("live-video");
        game.press(KeyCode::Escape);
        game.press(KeyCode::Escape);
        game.press(KeyCode::Escape);
        game.playing();
        game.close();
    }
}
