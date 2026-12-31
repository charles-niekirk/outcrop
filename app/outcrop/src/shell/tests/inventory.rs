//! The hotbar and the inventory, played with the mouse and without it, against the server's own
//! account of what the player has.

use outcrop_protocol::{MAX_FOOD, MAX_HEALTH, Vitals};
use outcrop_render::Terrain;
use outcrop_sim::DamageSource;
use outcrop_types::ItemId;
use outcrop_ui::screens::inventory::{Catalog, Category, Inventory};

use super::*;

/// Where the server's account puts what is on the pointer.
const CURSOR: usize = 100;
/// The first of the slots above the hotbar.
const MAIN: usize = 9;
const TRANSPORTS: [TransportKind; 2] = [TransportKind::Local, TransportKind::Serialized];
/// Next to the panel, which in creative mode is nearly as large as the screen.
const OUTSIDE: (f32, f32) = (2.0, 2.0);

/// The middle of a slot of the player's own at the smallest size, where a virtual pixel is a
/// pixel: in the inventory of survival, and in that of creative mode, which has the palette at
/// its left.
fn own(slot: usize, creative: bool) -> (f32, f32) {
    let (left, hotbar, main) = if creative {
        (190, 123, 47)
    } else {
        (104, 154, 78)
    };
    let (column, y) = match slot.checked_sub(MAIN) {
        None => (slot, hotbar),
        Some(at) => (at % 9, main + 24 * (at / 9)),
    };
    ((left + 24 * column) as f32, y as f32)
}

fn at(slot: usize) -> (f32, f32) {
    own(slot, false)
}

/// The middle of a slot of the palette.
fn palette(column: usize, row: usize) -> (f32, f32) {
    ((26 + 24 * column) as f32, (84 + 24 * row) as f32)
}

impl Harness {
    /// In a new world that is not kept, where server and client take turns.
    fn world(gpu: &Gpu, data: &Path, mode: GameMode, transport: TransportKind) -> Self {
        Self::in_world(gpu, data, stepped(mode), transport)
    }

    fn in_world(gpu: &Gpu, data: &Path, setup: Setup, transport: TransportKind) -> Self {
        let view = Some(ViewDistance::new(2));
        let start = Start::World(Box::new(setup));
        let mut game = Self::over(gpu, data, SIZE, view, start, transport);
        game.until("the world", |shell| {
            let client = shell.running.as_ref().unwrap().game.client();
            client.has_joined() && client.is_loaded()
        });
        for _ in 0..10 {
            game.frame();
        }
        game.settle();
        game
    }

    fn sim(&mut self) -> &mut outcrop_sim::Sim {
        let game = &mut self.shell.running.as_mut().unwrap().game;
        game.sim().unwrap()
    }

    /// Makes the server wait, or go on.
    fn stall(&mut self, stalled: bool) {
        let running = self.shell.running.as_mut().unwrap();
        running.game.stall(stalled);
    }

    fn item(&self, name: &str) -> outcrop_types::ItemId {
        self.shell.content.items.id(name).unwrap()
    }

    /// The server gives the player this.
    fn give(&mut self, name: &str, count: u8) {
        let stack = ItemStack::new(self.item(name), count).unwrap();
        assert_eq!(self.sim().give("Player", stack), None);
        self.settle();
    }

    /// Waits until everything has been answered, and then the two have to agree. Also lets so
    /// much time pass that the next click is not the second of two.
    fn settle(&mut self) {
        for _ in 0..12 {
            self.frame();
        }
        self.until("an answer", |shell| {
            let client = shell.running.as_ref().unwrap().game.client();
            client.items().unanswered() == 0
        });
        let told = *self.sim().inventory("Player").unwrap().items();
        let shown = *self.game().client().items().own().items();
        assert_eq!(shown, told, "the client and the server disagree");
    }

    /// Every slot of the server's that has something, with what and how much.
    fn server(&mut self) -> Vec<(usize, String, u8)> {
        self.settle();
        let items = *self.sim().inventory("Player").unwrap().items();
        let slots = items.hotbar.iter().chain(&items.main).chain(&items.armour);
        let slots = slots.copied().enumerate();
        let content = &self.shell.content;
        slots
            .chain([(CURSOR, items.cursor)])
            .filter_map(|(slot, stack)| {
                let stack = stack?;
                let name = content.items.name(stack.item)?.to_owned();
                Some((slot, name, stack.count.get()))
            })
            .collect()
    }

    #[track_caller]
    fn has(&mut self, expected: &[(usize, &str, u8)]) {
        let has = self.server();
        let has: Vec<_> = (has.iter().map(|(slot, name, n)| (*slot, &**name, *n))).collect();
        assert_eq!(has, expected);
    }

    fn point(&mut self, (x, y): (f32, f32)) {
        self.shell.pointer(Some((x, y)));
        self.frame();
    }

    fn click(&mut self, button: MouseButton, at: (f32, f32)) {
        self.point(at);
        self.shell.mouse_button(button, true);
        self.frame();
        self.shell.mouse_button(button, false);
        self.frame();
        self.frame();
    }

    fn left(&mut self, at: (f32, f32)) {
        self.click(MouseButton::Left, at);
    }

    fn right(&mut self, at: (f32, f32)) {
        self.click(MouseButton::Right, at);
    }

    /// Presses at the first place, goes over the others and lets go at the last.
    fn drag(&mut self, button: MouseButton, path: &[(f32, f32)]) {
        self.press_at(button, path[0]);
        for &at in &path[1..] {
            self.point(at);
            self.frame();
        }
        self.shell.mouse_button(button, false);
        for _ in 0..3 {
            self.frame();
        }
    }

    fn press_at(&mut self, button: MouseButton, at: (f32, f32)) {
        self.point(at);
        self.shell.mouse_button(button, true);
        self.frame();
        self.frame();
    }

    fn hold_shift(&mut self, is_down: bool) {
        self.shell.key(KeyCode::ShiftLeft, is_down, false, None);
        self.frame();
    }

    fn times(&mut self, key: KeyCode, times: usize) {
        for _ in 0..times {
            self.press(key);
        }
    }

    /// Goes with the arrows from wherever the focus is to a slot, in the inventory of survival.
    fn go(&mut self, slot: usize) {
        self.times(KeyCode::ArrowUp, 4);
        self.times(KeyCode::ArrowLeft, 8);
        let (row, column) = match slot.checked_sub(MAIN) {
            None => (3, slot),
            Some(at) => (at / 9, at % 9),
        };
        self.times(KeyCode::ArrowDown, row);
        self.times(KeyCode::ArrowRight, column);
    }

    fn open(&mut self, key: KeyCode) {
        self.press(key);
        assert_eq!(self.shell.screens.len(), 1, "the inventory");
        assert!(!self.shell.wants_mouse());
        self.settle();
    }

    fn shut(&mut self, key: KeyCode) {
        self.press(key);
        assert!(self.shell.screens.is_empty());
        assert!(self.shell.wants_mouse());
        self.settle();
    }

    fn dropped(&mut self) -> Vec<(String, u8)> {
        let dropped = self.sim().dropped();
        let content = &self.shell.content;
        let name = |stack: ItemStack| content.items.name(stack.item).unwrap().to_owned();
        let mut all: Vec<_> = (dropped.into_iter())
            .map(|stack| (name(stack), stack.count.get()))
            .collect();
        all.sort();
        all
    }
}

fn stepped(mode: GameMode) -> Setup {
    let packs = assets::packs(None).unwrap();
    let mut setup = Setup::new(packs, 1, ViewDistance::new(2)).unwrap();
    setup.mode = mode;
    setup.timing = Timing::Stepped;
    setup
}

/// Runs a script in survival over both transports, with planks, torches and dirt in the first
/// three slots of the hotbar.
fn survival(script: impl Fn(&mut Harness)) {
    let Some(gpu) = testing::gpu() else { return };
    for transport in TRANSPORTS {
        let data = tempfile::tempdir().unwrap();
        let mut game = Harness::world(&gpu, data.path(), GameMode::Survival, transport);
        game.give("planks", 40);
        game.give("torch", 10);
        game.give("dirt", 64);
        game.has(&[(0, "planks", 40), (1, "torch", 10), (2, "dirt", 64)]);
        script(&mut game);
        game.close();
    }
}

#[test]
fn every_gesture_of_the_mouse_reaches_the_server() {
    survival(|game| {
        let (torch, dirt) = ((1, "torch", 10), (2, "dirt", 64));
        game.open(KeyCode::KeyE);

        // A click takes, and the next puts down.
        game.left(at(0));
        game.has(&[torch, dirt, (CURSOR, "planks", 40)]);
        game.left(at(MAIN));
        game.has(&[torch, dirt, (MAIN, "planks", 40)]);

        // The other button takes half and puts down one.
        game.right(at(MAIN));
        game.has(&[torch, dirt, (MAIN, "planks", 20), (CURSOR, "planks", 20)]);
        game.right(at(MAIN + 1));
        let half = [(MAIN, "planks", 20), (MAIN + 1, "planks", 1)];
        game.has(&[torch, dirt, half[0], half[1], (CURSOR, "planks", 19)]);

        // A drag deals out alike, in one action at release.
        let path = [at(MAIN + 2), at(MAIN + 3), at(MAIN + 4)];
        game.press_at(MouseButton::Left, path[0]);
        game.point(path[1]);
        game.point(path[2]);
        // Nothing has been asked of the server yet.
        game.has(&[torch, dirt, half[0], half[1], (CURSOR, "planks", 19)]);
        game.shell.mouse_button(MouseButton::Left, false);
        game.has(&[
            torch,
            dirt,
            half[0],
            half[1],
            (MAIN + 2, "planks", 6),
            (MAIN + 3, "planks", 6),
            (MAIN + 4, "planks", 6),
            (CURSOR, "planks", 1),
        ]);

        // With the other button, one each.
        game.left(at(MAIN));
        game.left(at(MAIN));
        let path = [at(MAIN + 5), at(MAIN + 6), at(MAIN + 7)];
        game.drag(MouseButton::Right, &path);
        game.has(&[
            torch,
            dirt,
            half[1],
            (MAIN + 2, "planks", 6),
            (MAIN + 3, "planks", 6),
            (MAIN + 4, "planks", 6),
            (MAIN + 5, "planks", 1),
            (MAIN + 6, "planks", 1),
            (MAIN + 7, "planks", 1),
            (CURSOR, "planks", 18),
        ]);

        // Two clicks gather all of a kind.
        game.left(at(MAIN));
        game.left(at(MAIN));
        game.left(at(MAIN));
        game.has(&[torch, dirt, (CURSOR, "planks", 40)]);
        game.left(at(MAIN));

        // With Shift, a click sends across.
        game.hold_shift(true);
        game.left(at(MAIN));
        game.has(&[(0, "planks", 40), torch, dirt]);
        game.left(at(1));
        game.has(&[(0, "planks", 40), dirt, (MAIN, "torch", 10)]);
        game.hold_shift(false);

        // Next to the panel: one with the other button, and all with the first.
        game.left(at(0));
        game.right(OUTSIDE);
        game.has(&[dirt, (MAIN, "torch", 10), (CURSOR, "planks", 39)]);
        assert_eq!(game.dropped(), [("planks".into(), 1)]);
        game.left(OUTSIDE);
        game.has(&[dirt, (MAIN, "torch", 10)]);
        let thrown: u32 = game.dropped().iter().map(|(_, n)| u32::from(*n)).sum();
        assert_eq!(thrown, 40);
        game.shut(KeyCode::KeyE);
    });
}

#[test]
fn every_gesture_has_its_keys() {
    survival(|game| {
        let (torch, dirt) = ((1, "torch", 10), (2, "dirt", 64));
        game.open(KeyCode::KeyI);

        game.go(0);
        game.press(KeyCode::Enter);
        game.has(&[torch, dirt, (CURSOR, "planks", 40)]);
        game.go(MAIN);
        game.press(KeyCode::Enter);
        game.has(&[torch, dirt, (MAIN, "planks", 40)]);

        game.press(KeyCode::KeyR);
        game.has(&[torch, dirt, (MAIN, "planks", 20), (CURSOR, "planks", 20)]);
        game.go(MAIN + 1);
        game.press(KeyCode::KeyR);
        let half = [(MAIN, "planks", 20), (MAIN + 1, "planks", 1)];
        game.has(&[torch, dirt, half[0], half[1], (CURSOR, "planks", 19)]);

        // Marked slots are dealt out to.
        for slot in [MAIN + 2, MAIN + 3, MAIN + 4] {
            game.go(slot);
            game.press(KeyCode::KeyF);
        }
        game.press(KeyCode::Enter);
        game.has(&[
            torch,
            dirt,
            half[0],
            half[1],
            (MAIN + 2, "planks", 6),
            (MAIN + 3, "planks", 6),
            (MAIN + 4, "planks", 6),
            (CURSOR, "planks", 1),
        ]);

        // And one each.
        game.go(MAIN);
        game.press(KeyCode::Enter);
        game.settle();
        game.press(KeyCode::Enter);
        for slot in [MAIN + 5, MAIN + 6, MAIN + 7] {
            game.go(slot);
            game.press(KeyCode::KeyF);
        }
        game.press(KeyCode::KeyR);
        game.has(&[
            torch,
            dirt,
            half[1],
            (MAIN + 2, "planks", 6),
            (MAIN + 3, "planks", 6),
            (MAIN + 4, "planks", 6),
            (MAIN + 5, "planks", 1),
            (MAIN + 6, "planks", 1),
            (MAIN + 7, "planks", 1),
            (CURSOR, "planks", 18),
        ]);

        // Confirm twice gathers.
        game.go(MAIN);
        game.press(KeyCode::Enter);
        game.settle();
        game.press(KeyCode::Enter);
        game.press(KeyCode::Enter);
        game.has(&[torch, dirt, (CURSOR, "planks", 40)]);
        game.press(KeyCode::Enter);

        game.hold_shift(true);
        game.press(KeyCode::Enter);
        game.has(&[(0, "planks", 40), torch, dirt]);
        game.go(1);
        game.press(KeyCode::Space);
        game.has(&[(0, "planks", 40), dirt, (MAIN, "torch", 10)]);
        game.hold_shift(false);

        // Q throws one, off the slot or off the pointer, and with Shift all of it.
        game.go(0);
        game.press(KeyCode::KeyQ);
        game.has(&[(0, "planks", 39), dirt, (MAIN, "torch", 10)]);
        game.press(KeyCode::Enter);
        game.press(KeyCode::KeyQ);
        game.has(&[dirt, (MAIN, "torch", 10), (CURSOR, "planks", 38)]);
        game.hold_shift(true);
        game.press(KeyCode::KeyQ);
        game.hold_shift(false);
        game.has(&[dirt, (MAIN, "torch", 10)]);

        // The place to throw things, below the hotbar.
        game.go(2);
        game.press(KeyCode::Enter);
        game.press(KeyCode::ArrowDown);
        game.press(KeyCode::KeyR);
        game.has(&[(MAIN, "torch", 10), (CURSOR, "dirt", 63)]);
        game.press(KeyCode::Enter);
        game.has(&[(MAIN, "torch", 10)]);
        let thrown: u32 = game.dropped().iter().map(|(_, n)| u32::from(*n)).sum();
        assert_eq!(thrown, 40 + 64);
        game.shut(KeyCode::Escape);
    });
}

#[test]
fn nothing_stays_on_the_pointer_when_the_screen_closes() {
    survival(|game| {
        let all = [(0, "planks", 40), (1, "torch", 10), (2, "dirt", 64)];
        for close in [KeyCode::KeyE, KeyCode::KeyI, KeyCode::Escape] {
            game.open(KeyCode::KeyE);
            game.left(at(0));
            game.has(&[all[1], all[2], (CURSOR, "planks", 40)]);
            game.shut(close);
            game.has(&all);
        }
        // Nor does a drag that has not ended deal anything out.
        game.open(KeyCode::KeyE);
        game.left(at(0));
        game.press_at(MouseButton::Left, at(MAIN));
        game.point(at(MAIN + 1));
        game.shut(KeyCode::KeyE);
        game.shell.mouse_button(MouseButton::Left, false);
        game.has(&all);
        // Cancel calls off a drag first, and closes then.
        game.open(KeyCode::KeyE);
        game.left(at(0));
        game.press_at(MouseButton::Left, at(MAIN));
        game.point(at(MAIN + 1));
        game.press(KeyCode::Escape);
        assert_eq!(game.shell.screens.len(), 1);
        game.shell.mouse_button(MouseButton::Left, false);
        game.has(&[all[1], all[2], (CURSOR, "planks", 40)]);
        game.shut(KeyCode::Escape);
        game.has(&all);
    });
}

#[test]
fn a_click_swaps_unlike_stacks_and_merges_alike_ones() {
    survival(|game| {
        let dirt = (2, "dirt", 64);
        game.open(KeyCode::KeyE);
        game.left(at(0));
        game.left(at(1));
        game.has(&[(1, "planks", 40), dirt, (CURSOR, "torch", 10)]);
        game.left(at(0));
        game.has(&[(0, "torch", 10), (1, "planks", 40), dirt]);

        game.right(at(1));
        game.left(at(MAIN));
        let torch = (0, "torch", 10);
        game.has(&[torch, (1, "planks", 20), dirt, (MAIN, "planks", 20)]);
        game.left(at(MAIN));
        game.left(at(1));
        game.has(&[torch, (1, "planks", 40), dirt]);
    });
}

#[test]
fn a_drag_ends_as_one_action_or_as_none() {
    survival(|game| {
        let cursor = Slot::CURSOR;
        let main = |i: u8| Slot::own(9 + i);
        let spread = |to: &[Slot]| InventoryAction::Spread {
            from: cursor,
            to: to.to_vec(),
            one_each: false,
        };
        game.open(KeyCode::KeyE);
        game.left(at(0));
        game.settle();
        game.shell.asked.clear();

        game.drag(MouseButton::Left, &[at(MAIN), at(MAIN + 1), at(MAIN + 2)]);
        game.settle();
        let asked = std::mem::take(&mut game.shell.asked);
        assert_eq!(asked, [spread(&[main(0), main(1), main(2)])]);

        // Let go next to the panel, it deals out to where it has been and throws nothing.
        game.drag(MouseButton::Left, &[at(MAIN + 3), at(MAIN + 4), OUTSIDE]);
        game.settle();
        let asked = std::mem::take(&mut game.shell.asked);
        assert_eq!(asked, [spread(&[main(3), main(4)])]);
        assert_eq!(game.dropped(), []);

        game.left(at(MAIN));
        game.settle();
        game.shell.asked.clear();
        let before = game.server();
        // The pointer leaves the window, or the window loses the focus: the drag is over, and
        // the release that may or may not still come does nothing.
        for leave in [
            (|game: &mut Harness| game.shell.pointer(None)) as fn(&mut Harness),
            |game| game.shell.focus_lost(),
        ] {
            game.press_at(MouseButton::Left, at(MAIN + 5));
            game.point(at(MAIN + 6));
            leave(game);
            game.frame();
            game.frame();
            game.shell.mouse_button(MouseButton::Left, false);
            game.settle();
            assert_eq!(game.shell.asked, []);
            assert_eq!(game.server(), before);
            assert_eq!(game.shell.screens.len(), 1);
        }
    });
}

#[test]
fn a_late_server_comes_to_agree() {
    survival(|game| {
        let (torch, dirt) = ((1, "torch", 10), (2, "dirt", 64));
        game.open(KeyCode::KeyE);
        game.stall(true);
        game.left(at(0));
        game.left(at(MAIN));
        game.right(at(MAIN));
        game.drag(MouseButton::Right, &[at(MAIN + 1), at(MAIN + 2)]);
        // The player sees it all at once, although nothing has been answered.
        assert_eq!(game.game().client().items().unanswered(), 4);
        let cursor = game.game().client().items().own().items().cursor;
        assert_eq!(cursor.map(|stack| stack.count.get()), Some(18));
        game.stall(false);
        game.has(&[
            torch,
            dirt,
            (MAIN, "planks", 20),
            (MAIN + 1, "planks", 1),
            (MAIN + 2, "planks", 1),
            (CURSOR, "planks", 18),
        ]);
    });
}

#[test]
fn what_the_server_refuses_is_taken_back() {
    survival(|game| {
        // With the hotbar full, what the server gives next goes into the first slot above it.
        game.open(KeyCode::KeyE);
        game.left(at(0));
        game.left(at(MAIN + 1));
        game.shut(KeyCode::KeyE);
        for name in [
            "emberbell",
            "stone",
            "sand",
            "glass",
            "log",
            "bricks",
            "cobble_slab",
        ] {
            game.give(name, 1);
        }
        game.open(KeyCode::KeyE);
        game.left(at(MAIN + 1));
        game.settle();

        // Somebody else is faster: the client puts its stack down on what is taken by then.
        game.stall(true);
        game.left(at(MAIN));
        let gravel = ItemStack::new(game.item("gravel"), 5).unwrap();
        assert_eq!(game.sim().give("Player", gravel), None);
        game.stall(false);
        let has = game.server();
        let of = |name| has.iter().find(|slot| slot.1 == name).copied_slot();
        assert_eq!(of("gravel"), Some((MAIN, 5)), "{has:?}");
        assert_eq!(of("planks"), Some((CURSOR, 40)), "{has:?}");
    });
}

/// Where something is and how much of it, out of the server's account.
trait Found {
    fn copied_slot(self) -> Option<(usize, u8)>;
}

impl Found for Option<&(usize, String, u8)> {
    fn copied_slot(self) -> Option<(usize, u8)> {
        self.map(|(slot, _, count)| (*slot, *count))
    }
}

#[test]
fn quitting_with_the_screen_open_loses_nothing() {
    let Some(gpu) = testing::gpu() else { return };
    for transport in TRANSPORTS {
        let data = tempfile::tempdir().unwrap();
        let kept = || {
            let mut setup = stepped(GameMode::Survival);
            setup.keep_in(&data.path().join("world"), None).unwrap();
            setup
        };
        let mut game = Harness::in_world(&gpu, data.path(), kept(), transport);
        game.give("planks", 40);
        game.open(KeyCode::KeyE);
        game.left(at(0));
        game.has(&[(CURSOR, "planks", 40)]);
        game.close();

        let mut game = Harness::in_world(&gpu, data.path(), kept(), transport);
        game.has(&[(0, "planks", 40)]);
        game.close();
    }
}

#[test]
fn losing_the_server_with_the_screen_open_forgets_the_screen() {
    let Some(gpu) = testing::gpu() else { return };
    for transport in TRANSPORTS {
        let data = tempfile::tempdir().unwrap();
        short_sighted(data.path());
        let mut game = Harness::world(&gpu, data.path(), GameMode::Survival, transport);
        game.give("planks", 40);
        game.open(KeyCode::KeyE);
        game.left(at(0));

        let format = Offscreen::FORMAT;
        let mut other = Game::open(&gpu, format, SIZE, stepped(GameMode::Survival)).unwrap();
        let running = game.shell.running.as_mut().unwrap();
        running.game.swap_server(&mut other);
        other.close().unwrap();
        game.until("the title screen", |shell| shell.state == State::Menu);
        assert!(!game.shell.inventory);
        game.frame();
        game.close();
    }
}

#[test]
fn a_key_held_a_little_long_acts_once() {
    survival(|game| {
        let down = |game: &mut Harness, key| {
            game.shell.key(key, true, false, None);
            game.frame();
        };
        let repeat = |game: &mut Harness, key| {
            for _ in 0..5 {
                game.shell.key(key, true, true, None);
                game.frame();
            }
        };
        let up = |game: &mut Harness, key| {
            game.shell.key(key, false, false, None);
            game.frame();
        };
        // It opens, and held it does not close again.
        down(game, KeyCode::KeyE);
        repeat(game, KeyCode::KeyE);
        assert_eq!(game.shell.screens.len(), 1);
        up(game, KeyCode::KeyE);
        // It closes, and held it does not open again.
        down(game, KeyCode::KeyE);
        repeat(game, KeyCode::KeyE);
        assert!(game.shell.screens.is_empty());
        up(game, KeyCode::KeyE);
        // Nor when Escape closes while it is held.
        down(game, KeyCode::KeyE);
        game.press(KeyCode::Escape);
        repeat(game, KeyCode::KeyE);
        assert!(game.shell.screens.is_empty());
        up(game, KeyCode::KeyE);

        // One press throws once, in the world and in the inventory.
        down(game, KeyCode::KeyQ);
        repeat(game, KeyCode::KeyQ);
        up(game, KeyCode::KeyQ);
        game.has(&[(0, "planks", 39), (1, "torch", 10), (2, "dirt", 64)]);
        game.open(KeyCode::KeyE);
        game.go(0);
        down(game, KeyCode::KeyQ);
        repeat(game, KeyCode::KeyQ);
        up(game, KeyCode::KeyQ);
        game.has(&[(0, "planks", 38), (1, "torch", 10), (2, "dirt", 64)]);
    });
}

#[test]
fn the_players_own_keys_close_and_throw_and_lose_no_gesture() {
    survival(|game| {
        let bind = |game: &mut Harness, action, button| {
            game.shell.settings.controls.bind(action, button);
            game.shell.keys_changed();
        };
        let kept = |game: &Harness, action| {
            let row = Action::REBINDABLE.iter().position(|a| *a == action);
            game.shell.ctx.menu.keys[row.unwrap()].kept
        };
        let rest = [(1, "torch", 10), (2, "dirt", 64)];

        // Keys that have a meaning in menus, which something else there has too.
        bind(game, Action::Inventory, Button::Key(KeyCode::Tab));
        bind(game, Action::Drop, Button::Key(KeyCode::Space));
        assert!(!kept(game, Action::Inventory) && !kept(game, Action::Drop));
        assert_eq!(game.shell.ctx.items.throw_key, "Space");
        game.open(KeyCode::Tab);
        game.go(0);
        game.press(KeyCode::Space);
        game.has(&[(0, "planks", 39), rest[0], rest[1]]);
        game.shut(KeyCode::Tab);

        // Those that are the only ones for what they do keep doing it, and the key menu says so.
        bind(game, Action::Inventory, Button::Key(KeyCode::KeyR));
        bind(game, Action::Drop, Button::Key(KeyCode::KeyF));
        assert!(kept(game, Action::Inventory) && kept(game, Action::Drop));
        assert!(!kept(game, Action::Jump));
        assert_eq!(game.shell.ctx.items.throw_key, "");
        game.open(KeyCode::KeyR);
        game.go(0);
        game.press(KeyCode::KeyR);
        game.has(&[(0, "planks", 19), rest[0], rest[1], (CURSOR, "planks", 20)]);
        game.go(MAIN);
        game.press(KeyCode::KeyF);
        game.press(KeyCode::Enter);
        game.has(&[(0, "planks", 19), rest[0], rest[1], (MAIN, "planks", 20)]);
        game.shut(KeyCode::Escape);

        // A button of the mouse besides the two.
        bind(game, Action::Drop, Button::Mouse(MouseButton::Middle));
        game.open(KeyCode::KeyR);
        game.point(at(0));
        game.shell.mouse_button(MouseButton::Middle, true);
        game.shell.mouse_button(MouseButton::Middle, false);
        game.has(&[(0, "planks", 18), rest[0], rest[1], (MAIN, "planks", 20)]);
    });
}

#[test]
fn an_error_over_the_inventory_hears_the_keys_alone() {
    survival(|game| {
        game.open(KeyCode::KeyE);
        game.shell
            .complain("menu.error.lost", "for the test".into());
        game.frame();
        game.frame();
        assert_eq!(game.shell.screens.len(), 2);
        game.press(KeyCode::KeyE);
        game.press(KeyCode::KeyQ);
        assert_eq!(game.shell.screens.len(), 2);
        assert!(!game.shell.ctx.items.leave);
        game.press(KeyCode::Escape);
        assert_eq!(game.shell.screens.len(), 1);
        game.has(&[(0, "planks", 40), (1, "torch", 10), (2, "dirt", 64)]);
        game.shut(KeyCode::KeyE);
    });
}

fn is_dead(shell: &Shell) -> bool {
    shell.running.as_ref().unwrap().game.client().is_dead()
}

#[test]
fn dying_with_the_inventory_open_closes_it_and_the_stack_on_the_pointer_lies_there() {
    survival(|game| {
        game.open(KeyCode::KeyE);
        game.left(at(0));
        game.settle();
        // A drag is under way, too.
        game.press_at(MouseButton::Left, at(MAIN));
        game.point(at(MAIN + 1));
        game.shell.asked.clear();
        assert!((game.sim()).damage("Player", MAX_HEALTH, DamageSource::Void));
        game.until("the death screen", |shell| {
            is_dead(shell) && shell.screens.len() == 1 && !shell.inventory
        });
        game.frame();
        game.frame();

        // What comes up now is no click, and the keys of the inventory do nothing.
        game.shell.mouse_button(MouseButton::Left, false);
        for key in [KeyCode::KeyE, KeyCode::KeyI, KeyCode::KeyQ, KeyCode::Escape] {
            game.press(key);
        }
        assert_eq!(game.shell.asked, [InventoryAction::Close]);
        assert!(is_dead(&game.shell) && !game.shell.inventory);
        assert_eq!(game.shell.screens.len(), 1);
        game.has(&[]);
        let lost = [("dirt", 64), ("planks", 40), ("torch", 10)];
        let lost = lost.map(|(name, count)| (name.to_owned(), count));
        assert_eq!(game.dropped(), lost);

        game.choose(0);
        game.until("a new beginning", |shell| {
            !is_dead(shell) && shell.state == State::Playing && shell.screens.is_empty()
        });
        game.open(KeyCode::KeyE);
        game.shut(KeyCode::KeyE);
    });
}

#[test]
fn opening_the_inventory_ends_a_dig_and_a_meal() {
    survival(|game| {
        game.give("berries", 5);
        // Hungry, from healing.
        assert!((game.sim()).damage("Player", 10, DamageSource::Void));
        for _ in 0..3000 {
            game.sim().tick();
            if game.sim().vitals("Player").unwrap().food < MAX_FOOD {
                break;
            }
        }
        game.until("hunger", |shell| {
            let client = shell.running.as_ref().unwrap().game.client();
            client.vitals().is_some_and(|vitals| vitals.food < MAX_FOOD)
        });
        let berries = (3, "berries", 5);
        let all = [
            (0, "planks", 40),
            (1, "torch", 10),
            (2, "dirt", 64),
            berries,
        ];
        game.press(KeyCode::Digit4);
        game.settle();

        // Without the mouse, clicks in the world do nothing.
        game.shell.set_captured(true);
        game.shell.mouse_button(MouseButton::Right, true);
        game.until("a meal under way", |shell| {
            let client = shell.running.as_ref().unwrap().game.client();
            client.eating().is_some_and(|share| share > 0.1)
        });
        game.open(KeyCode::KeyE);
        assert_eq!(game.game().client().eating(), None);
        for _ in 0..60 {
            game.frame();
        }
        assert_eq!(game.game().client().eating(), None);
        game.has(&all);
        // The button that is still down does not begin again once the screen has gone.
        game.shut(KeyCode::KeyE);
        assert_eq!(game.game().client().eating(), None);
        game.shell.mouse_button(MouseButton::Right, false);

        // At the ground, with a bare hand.
        game.press(KeyCode::Digit5);
        game.settle();
        (game.shell.running.as_mut().unwrap().game.client_mut())
            .player
            .pitch = -1.4;
        game.frame();
        game.shell.mouse_button(MouseButton::Left, true);
        game.until("a dig under way", |shell| {
            let client = shell.running.as_ref().unwrap().game.client();
            client.digging().is_some_and(|(_, progress)| progress > 0.1)
        });
        let (pos, _) = game.game().client().digging().unwrap();
        let block = game.game().client().world.block(pos);
        game.open(KeyCode::KeyE);
        assert_eq!(game.game().client().digging(), None);
        for _ in 0..60 {
            game.frame();
        }
        assert_eq!(game.game().client().world.block(pos), block);
        assert_eq!(game.dropped(), []);
        game.shut(KeyCode::KeyE);
        assert_eq!(game.game().client().digging(), None);
        game.shell.mouse_button(MouseButton::Left, false);
        game.has(&all);
    });
}

/// The bars with something gone of each, a meal, a name and tools in every state, without the
/// pictures of items, which graphics cards draw each their own way.
#[test]
fn the_wear_of_tools_looks_as_it_did() {
    let Some(gpu) = testing::gpu() else { return };
    let packs = assets::packs(None).unwrap();
    let art = Art::load(&packs).unwrap();
    let mut ui = Ui::new(&art, Lang::load(&packs, "en").unwrap());
    let mut hud = Hud::default();
    hud.vitals = Some(Vitals {
        health: 7,
        food: 13,
        air: 9,
        burning: false,
    });
    hud.eating = Some(0.6);
    for (i, wear) in [0, 1, 60, 127, 128, 191, 192, 254].into_iter().enumerate() {
        hud.hotbar[i] = outcrop_ui::Slot {
            selected: i == 1,
            wear,
            ..Default::default()
        };
    }
    hud.held_name.update(0, None, "", 0.0);
    hud.held_name
        .update(1, Some(ItemId(1)), "Iron pickaxe", 0.0);
    ui.resize(SIZE, None);
    ScreenStack::new().frame(&mut ui, &mut ScreenCtx::default());
    hud.draw(&mut ui);

    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, SIZE);
    let mut pass = UiPass::new(&renderer.setup(), &art);
    pass.show(ui.draw_list());
    renderer.add(pass);
    let mut input = FrameInput::new(Camera {
        position: glam::DVec3::ZERO,
        yaw: 0.0,
        pitch: 0.0,
        fov_y: 1.0,
        aspect: renderer.aspect(),
    });
    input.fog.colour = glam::Vec3::new(0.25, 0.42, 0.62);
    let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
    renderer.render(target.view(), &input);
    let image = target.read(&gpu).unwrap();
    testing::assert_golden("hud_wear", &image, testing::Tolerance::default());
}

#[test]
fn in_the_world_keys_and_the_wheel_choose_and_throw() {
    survival(|game| {
        let held = |game: &Harness| game.game().client().items().own().held_slot();
        assert_eq!(held(game), 0);
        game.press(KeyCode::Digit3);
        assert_eq!(held(game), 2);
        assert_eq!(game.shell.hud.held_name.shown(), Some("Dirt"));
        // What the client does with a button shows in the frame after it.
        let notch = |game: &mut Harness, notches| {
            game.shell.wheel(notches);
            game.frame();
            game.frame();
        };
        notch(game, -1.0);
        assert_eq!(held(game), 3);
        assert_eq!(game.shell.hud.held_name.shown(), None, "an empty hand");
        notch(game, 1.0);
        notch(game, 1.0);
        assert_eq!(held(game), 1);
        assert_eq!(game.shell.hud.held_name.shown(), Some("Torch"));
        for _ in 0..90 {
            game.frame();
        }
        assert_eq!(game.shell.hud.held_name.shown(), None, "it was only news");
        game.settle();
        assert_eq!(game.sim().inventory("Player").unwrap().held_slot(), 1);

        game.press(KeyCode::KeyQ);
        game.has(&[(0, "planks", 40), (1, "torch", 9), (2, "dirt", 64)]);
        assert_eq!(game.dropped(), [("torch".into(), 1)]);
    });
}

#[test]
fn the_palette_hands_out_and_takes_back() {
    let Some(gpu) = testing::gpu() else { return };
    for transport in TRANSPORTS {
        let data = tempfile::tempdir().unwrap();
        let mut game = Harness::world(&gpu, data.path(), GameMode::Creative, transport);
        let in_hotbar = |slot: usize| own(slot, true);
        game.open(KeyCode::KeyE);
        let offered = offered(&game);
        let name = |item: usize| offered[item].0.as_str();
        // Nobody begins with an empty hand.
        let first = (0, name(0), 1);
        game.has(&[first]);

        // A full stack, one, one more, and another item to put it away.
        game.left(palette(1, 0));
        game.has(&[first, (CURSOR, name(1), offered[1].1)]);
        game.left(in_hotbar(1));
        let second = (1, name(1), offered[1].1);
        game.has(&[first, second]);
        game.right(palette(2, 0));
        game.left(palette(2, 0));
        game.has(&[first, second, (CURSOR, name(2), 2)]);
        game.left(palette(0, 0));
        game.has(&[first, second]);

        // With Shift straight into a free slot.
        game.hold_shift(true);
        game.left(palette(3, 0));
        game.hold_shift(false);
        let third = (2, name(3), offered[3].1);
        game.has(&[first, second, third]);

        // The wheel scrolls the palette by rows.
        game.point(palette(0, 0));
        game.shell.wheel(-1.0);
        game.settle();
        game.left(palette(0, 0));
        game.has(&[first, second, third, (CURSOR, name(6), offered[6].1)]);
        game.left(OUTSIDE);

        // The search.
        game.left((90.0, 31.0));
        game.type_text("torch");
        game.press(KeyCode::Enter);
        // While somebody types, the keys type, and after that E closes again.
        game.left(palette(0, 0));
        let torch = offered.iter().find(|item| item.0 == "torch").unwrap();
        game.has(&[first, second, third, (CURSOR, "torch", torch.1)]);
        game.shut(KeyCode::KeyE);
        // What was on the pointer has gone into the first free slot.
        game.has(&[first, second, third, (3, "torch", torch.1)]);
        game.close();
    }
}

#[test]
fn the_palette_is_used_without_a_pointer() {
    let Some(gpu) = testing::gpu() else { return };
    for transport in TRANSPORTS {
        let data = tempfile::tempdir().unwrap();
        let mut game = Harness::world(&gpu, data.path(), GameMode::Creative, transport);
        game.open(KeyCode::KeyE);
        let offered = offered(&game);
        let first = (0, offered[0].0.as_str(), 1);

        // The search has the focus. Confirm types in it and again ends that.
        game.press(KeyCode::Enter);
        game.type_text("torch");
        game.press(KeyCode::Enter);
        // Down past the tabs into the palette.
        game.times(KeyCode::ArrowDown, 2);
        game.press(KeyCode::Enter);
        let torch = offered.iter().find(|item| item.0 == "torch").unwrap();
        game.has(&[first, (CURSOR, "torch", torch.1)]);
        game.press(KeyCode::KeyQ);
        game.has(&[first, (CURSOR, "torch", torch.1 - 1)]);
        game.hold_shift(true);
        game.press(KeyCode::KeyQ);
        game.press(KeyCode::Enter);
        game.hold_shift(false);
        game.has(&[first, (1, "torch", torch.1)]);
        game.press(KeyCode::KeyR);
        game.has(&[first, (1, "torch", torch.1), (CURSOR, "torch", 1)]);
        // Right, past what is above the palette, to the player's own slots, to put it down.
        game.times(KeyCode::ArrowRight, 6);
        game.press(KeyCode::Enter);
        let has = game.server();
        assert_eq!(has.len(), 3, "{has:?}");
        assert!(has.iter().all(|(slot, ..)| *slot != CURSOR), "{has:?}");

        // A tab of the palette leaves only its own.
        game.times(KeyCode::ArrowLeft, 12);
        game.times(KeyCode::ArrowUp, 8);
        game.press(KeyCode::Enter);
        for _ in 0..5 {
            game.press(KeyCode::Backspace);
        }
        game.press(KeyCode::Enter);
        game.press(KeyCode::ArrowDown);
        // The first tab is that of all.
        game.times(KeyCode::ArrowLeft, 6);
        game.times(KeyCode::ArrowRight, Category::ALL.len());
        game.press(KeyCode::Enter);
        game.press(KeyCode::ArrowDown);
        game.times(KeyCode::ArrowLeft, 6);
        game.press(KeyCode::Enter);
        let has = game.server();
        let cursor = has.iter().find(|(slot, ..)| *slot == CURSOR).unwrap();
        let content = &game.shell.content;
        let item = content.items.id(&cursor.1).unwrap();
        assert_eq!(content.items.get(item).unwrap().places, None, "a thing");
        game.shut(KeyCode::Escape);
        game.close();
    }
}

/// What the palette offers, in its order, and how much of each goes into a slot.
fn offered(game: &Harness) -> Vec<(String, u8)> {
    let content = &game.shell.content;
    let palette = game.game().client().items().palette();
    let ids = (0..content.items.len()).map(|i| outcrop_types::ItemId(i as u16));
    ids.filter_map(|id| {
        let props = content.items.get(id)?;
        let offered = props.places.is_none() || palette.contains(&id);
        let name = content.items.name(id)?.to_owned();
        offered.then_some((name, props.max_stack.get()))
    })
    .collect()
}

/// What a picture is of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Scene {
    /// The hotbar in the world, just after something else was taken in the hand.
    Hotbar,
    /// The inventory of survival, used with keys.
    Survival,
    /// That of creative mode with its palette, and a stack on the pointer.
    Creative,
}

/// The scene as it looks in a picture of this size, over a plain sky.
fn inventory_picture(gpu: &Gpu, scene: Scene, size: (u32, u32)) -> outcrop_render::Image {
    let packs = assets::packs(None).unwrap();
    let content = Content::load(&packs).unwrap();
    let art = Art::load(&packs).unwrap();
    let mut ui = Ui::new(&art, Lang::load(&packs, "en").unwrap());
    ui.resize(size, None);
    let scale = scale_for(size, None);

    let mut renderer = Renderer::new(gpu, Offscreen::FORMAT, size);
    let terrain = Terrain::new(&renderer.setup(), &content, &packs).unwrap();
    let drawn = terrain.items(&renderer.setup(), &content, &packs).unwrap();
    let (sheet, icons) = drawn.icons(gpu, scale);

    let stack = |name: &str, count: u8| {
        let item = content.items.id(name).unwrap();
        ItemStack::new(item, count)
    };
    let mut ctx = ScreenCtx::default();
    let items = &mut ctx.items;
    items.creative = scene == Scene::Creative;
    items.held = 1;
    items.throw_key = "Q".into();
    items.catalog = Catalog::new(&content, ui.lang(), |_| true);
    items
        .catalog
        .set_icons(scale, |item: ItemId| icons.get(item));
    let hotbar = [
        ("grass_block", 64),
        ("planks", 17),
        ("torch", 5),
        ("cobble_stairs", 32),
        ("iron_pickaxe", 1),
        ("coal", 9),
        ("starstone", 2),
    ];
    for (slot, (name, count)) in items.own.hotbar.iter_mut().zip(hotbar) {
        *slot = stack(name, count);
    }
    let main = [
        (0, "stone", 64),
        (1, "dirt", 3),
        (7, "planks", 64),
        (12, "torch", 40),
    ];
    for (slot, name, count) in main {
        items.own.main[slot] = stack(name, count);
    }

    let mut screens = ScreenStack::new();
    if scene == Scene::Hotbar {
        let mut hud = Hud::default();
        for (slot, (held, i)) in (hud.hotbar.iter_mut()).zip(items.own.hotbar.iter().zip(0..)) {
            *slot = outcrop_ui::Slot {
                selected: i == items.held,
                ..items.catalog.slot(*held)
            };
        }
        let held = items.own.hotbar[1].map(|stack| stack.item);
        hud.held_name.update(0, None, "", 0.0);
        (hud.held_name).update(1, held, items.catalog.name(held.unwrap()), 0.0);
        screens.frame(&mut ui, &mut ctx);
        hud.draw(&mut ui);
    } else {
        screens.push(Inventory::default());
        screens.frame(&mut ui, &mut ctx);
        if scene == Scene::Survival {
            ui.push(UiEvent::Move(Way::Right));
        } else {
            ctx.items.own.cursor = stack("planks", 12);
            let (x, y) = (size.0 as f32 * 0.62, size.1 as f32 * 0.42);
            ui.push(UiEvent::Pointer { x, y });
        }
        screens.frame(&mut ui, &mut ctx);
        screens.frame(&mut ui, &mut ctx);
    }

    let mut pass = UiPass::new(&renderer.setup(), &art);
    pass.set_icons(&gpu.device, &sheet);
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
    input.fog.colour = glam::Vec3::new(0.25, 0.42, 0.62);
    let target = Offscreen::new(gpu, size.0, size.1);
    renderer.render(target.view(), &input);
    target.read(gpu).unwrap()
}

#[test]
fn the_hotbar_and_the_inventory_look_as_they_did() {
    let Some(gpu) = testing::gpu() else { return };
    let shots = std::env::var_os("OUTCROP_SHOTS").map(PathBuf::from);
    let scenes = [Scene::Hotbar, Scene::Survival, Scene::Creative];
    let mut differ = Vec::new();
    for size in [(1280, 800), (2560, 1440)] {
        for scene in scenes {
            let image = inventory_picture(&gpu, scene, size);
            let name = format!("{scene:?}").to_lowercase();
            let golden = format!("inventory_{name}_{}x{}", size.0, size.1);
            if let Some(folder) = &shots {
                let file = format!("pr-402-{name}-{}x{}.png", size.0, size.1);
                image.save_png(folder.join(file)).unwrap();
            }
            // It says itself what is wrong, and writes the picture down for a look.
            let compare = || testing::assert_golden(&golden, &image, testing::Tolerance::default());
            if std::panic::catch_unwind(compare).is_err() {
                differ.push(golden);
            }
        }
    }
    assert!(differ.is_empty(), "not as they were: {differ:?}");
}
