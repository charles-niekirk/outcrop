//! Clients that put items about ahead of a real server, over a connection that takes its time.
//! Two of them want the same things, so that one is often wrong.

mod common;

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use common::{Delayed, Screen, Wire};
use glam::DVec3;
use outcrop_client::{Action, ActionState, Client, ViewDistance};
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{
    ClientMsg, ClientTransport, ColumnGenerator, ContainerId, HOTBAR_SLOTS, InventoryAction,
    PROTOCOL_VERSION, ServerMsg, Slot, SlotRule,
};
use outcrop_sim::inventory::{Container, ContainerKey, Slots};
use outcrop_sim::{ServerConfig, Sim, TransportKind};
use outcrop_types::{
    BlockPos, ColumnPos, Direction, GameMode, ItemStack, PlayerId, Result, TICK_SECONDS,
    TICKS_PER_SECOND, WorldTime,
};
use outcrop_world::{Column, ColumnStage};
use proptest::prelude::*;

const BOTH: [TransportKind; 2] = [TransportKind::Local, TransportKind::Serialized];
/// See [`Wire`].
const DELAYS: [u32; 3] = [0, 1, 4];
/// The highest block of the floor.
const FLOOR: i32 = 63;
/// The first container that anybody opens has this number.
const CHEST: ContainerId = ContainerId(1);

fn content() -> Arc<Content> {
    static CONTENT: OnceLock<Arc<Content>> = OnceLock::new();
    Arc::clone(CONTENT.get_or_init(common::content))
}

struct Flat;

impl ColumnGenerator for Flat {
    fn generate(&self, pos: ColumnPos) -> Column {
        let stone = content().blocks.state("stone").unwrap();
        let mut column = Column::empty(pos);
        let origin = pos.section(0).origin();
        for i in 0..32 * 32 {
            for y in FLOOR - 3..=FLOOR {
                column.set(
                    BlockPos::new(origin.x + i % 32, y, origin.z + i / 32),
                    stone,
                );
            }
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(8, FLOOR + 1, 8)
    }

    fn version(&self) -> u32 {
        1
    }
}

struct Player {
    name: String,
    client: Client,
    server: Box<dyn ClientTransport>,
    wire: Arc<Mutex<Wire>>,
    screen: Screen,
    /// The next thing they do with items reaches the server as something that it refuses, so that
    /// what they see is wrong for sure.
    garbles: bool,
    /// How long their next frame has been, if not a tick.
    slow: Option<f64>,
}

impl Player {
    fn step(&mut self, actions: &ActionState) {
        self.client.steer(actions, TICK_SECONDS);
        let frame = self.slow.take().unwrap_or(TICK_SECONDS);
        self.client.interact(actions, frame).unwrap();
        self.client.send_move().unwrap();
        self.client.advance_time(TICK_SECONDS);
        let mut wire = self.wire.lock().unwrap();
        let now = wire.now;
        while let Some((_, mut msg)) = wire.up.pop_front_if(|(at, _)| *at <= now) {
            match &mut msg {
                // Every client says the same.
                ClientMsg::Hello { name, .. } => name.clone_from(&self.name),
                ClientMsg::InventoryAction { action, .. } if self.garbles => {
                    let from = Slot::own(200);
                    *action = InventoryAction::QuickMove { from };
                    self.garbles = false;
                }
                ClientMsg::PlaceBlock { against, .. } if self.garbles => {
                    against.y += 100;
                    self.garbles = false;
                }
                ClientMsg::BreakBlock { pos, .. } if self.garbles => {
                    pos.y += 100;
                    self.garbles = false;
                }
                _ => {}
            }
            self.server.send(msg).unwrap();
        }
    }

    fn receive(&mut self) {
        let mut wire = self.wire.lock().unwrap();
        while let Some(msg) = self.server.try_recv().unwrap() {
            wire.send_down(msg);
        }
        drop(wire);
        self.client.receive(&mut self.screen, None).unwrap();
        self.wire.lock().unwrap().now += 1;
    }
}

/// A server with two players, both of whom predict.
struct Game {
    sim: Sim,
    players: [Player; 2],
}

impl Game {
    fn new(mode: GameMode, transport: TransportKind, delay: u32) -> Self {
        let jobs = Arc::new(JobPool::new(2).unwrap());
        let mut config = ServerConfig::new(1, content(), Arc::new(Flat), Arc::clone(&jobs));
        config.transport = transport;
        config.new_world_mode = mode;
        let mut sim = Sim::new(config).unwrap();
        let players = ["first", "second"].map(|name| {
            let server = sim.connect();
            let wire = Arc::new(Mutex::new(Wire {
                delay,
                ..Wire::default()
            }));
            let end = Box::new(Delayed(Arc::clone(&wire)));
            let view = ViewDistance::new(2);
            Player {
                name: name.into(),
                client: Client::join(end, content(), Arc::clone(&jobs), view).unwrap(),
                server,
                wire,
                screen: Screen::default(),
                garbles: false,
                slow: None,
            }
        });
        let mut game = Self { sim, players };
        game.settle(delay);
        game
    }

    fn settle(&mut self, delay: u32) {
        let started = Instant::now();
        let mut quiet = 0;
        while quiet < 4 + 2 * delay {
            self.step();
            let loaded = self.players.iter().all(|player| player.client.has_joined());
            quiet = if loaded && !self.sim.is_busy() {
                quiet + 1
            } else {
                0
            };
            assert!(started.elapsed() < Duration::from_secs(30), "stuck");
            std::thread::sleep(Duration::from_micros(100));
        }
    }

    fn step(&mut self) {
        self.step_with([&ActionState::default(), &ActionState::default()]);
    }

    fn step_with(&mut self, actions: [&ActionState; 2]) {
        for (player, actions) in self.players.iter_mut().zip(actions) {
            player.step(actions);
        }
        self.sim.tick();
        self.players.iter_mut().for_each(Player::receive);
    }

    /// The server is held up for `ticks` while the clients go on, and then catches up.
    fn held_up(&mut self, actions: &mut ActionState, ticks: u32) {
        for _ in 0..ticks {
            self.players[0].step(actions);
            self.players[1].step(&ActionState::default());
            self.players.iter_mut().for_each(Player::receive);
            actions.end_frame();
        }
        self.sim.catch_up(u64::from(ticks - 1));
        (0..ticks).for_each(|_| self.sim.tick());
        self.players.iter_mut().for_each(Player::receive);
    }

    /// Until all has been answered and heard of.
    fn rest(&mut self, delay: u32) {
        (0..4 + 2 * delay).for_each(|_| self.step());
    }

    fn click(&mut self, who: usize, action: Action) {
        let mut actions = ActionState::default();
        actions.press(action);
        actions.release(action);
        let idle = ActionState::default();
        self.step_with(if who == 0 {
            [&actions, &idle]
        } else {
            [&idle, &actions]
        });
    }

    /// Holds the button for so many steps, and lets go.
    fn hold_break(&mut self, who: usize, steps: u32) {
        let mut actions = ActionState::default();
        actions.press(Action::Break);
        let idle = ActionState::default();
        for _ in 0..steps {
            self.step_with(if who == 0 {
                [&actions, &idle]
            } else {
                [&idle, &actions]
            });
            actions.end_frame();
        }
        self.step();
    }

    /// Holds the button until they have dug the block at `pos`.
    fn mine(&mut self, who: usize, pos: BlockPos) {
        let mut was_digging = false;
        let mut actions = ActionState::default();
        actions.press(Action::Break);
        let idle = ActionState::default();
        for _ in 0..30 * TICKS_PER_SECOND {
            self.step_with(if who == 0 {
                [&actions, &idle]
            } else {
                [&idle, &actions]
            });
            actions.end_frame();
            let client = &self.players[who].client;
            let is_digging = client.digging().is_some();
            // A refusal may be back before the step is over, and the block with it.
            if client.world.block(pos).unwrap().is_air() || (was_digging && !is_digging) {
                self.step();
                return;
            }
            was_digging = is_digging;
        }
        panic!("still there");
    }

    fn act(&mut self, who: usize, action: InventoryAction) -> bool {
        self.players[who].client.act(action).unwrap()
    }

    fn give(&mut self, who: usize, stack: ItemStack) -> Option<ItemStack> {
        self.sim.give(&self.players[who].name, stack)
    }

    /// A chest with these, open for both.
    fn chest(&mut self, stacks: &[Option<ItemStack>]) -> ContainerKey {
        let mut slots = Slots::new(vec![SlotRule::Any; 6]);
        slots.assign(stacks);
        let key = self.sim.add_container(Box::new(slots));
        for player in &self.players {
            assert!(self.sim.open_container(&player.name, key));
        }
        key
    }

    /// Both see what the server has.
    fn check(&mut self) {
        for player in &self.players {
            let items = player.client.items();
            let theirs = self.sim.inventory(&player.name).unwrap();
            assert_eq!(items.unanswered(), 0);
            assert_eq!(player.client.unanswered_edits(), 0);
            assert_eq!(items.own().items(), theirs.items());
            assert_eq!(items.own().held_slot(), theirs.held_slot());
        }
    }

    /// How many there are of each kind, as items or as blocks around the players.
    fn sum(&self, key: Option<ContainerKey>) -> BTreeMap<u16, u64> {
        let content = content();
        let mut sum = BTreeMap::new();
        let mut add = |stack: ItemStack| {
            *sum.entry(stack.item.0).or_default() += u64::from(stack.count.get());
        };
        for player in &self.players {
            let own = player.client.items().own();
            let slots = (0..own.len()).map(|slot| own.get(slot));
            slots.chain([own.cursor()]).flatten().for_each(&mut add);
        }
        if key.is_some() {
            let (_, there) = self.players[0].client.items().open().unwrap();
            let slots = (0..there.len()).map(|slot| there.get(slot));
            slots.flatten().for_each(&mut add);
        }
        for kind in KINDS {
            let item = content.items.id(kind).unwrap();
            let mut count = self.sim.count_dropped(item);
            if let Some(state) = content.items.get(item).unwrap().places {
                let world = &self.players[0].client.world;
                for i in 0..16 * 16 * 16 {
                    let pos = BlockPos::new(i % 16, FLOOR - 9 + i / 256, i / 16 % 16);
                    count += u64::from(world.block(pos) == Some(state));
                }
            }
            *sum.entry(item.0).or_default() += count;
        }
        sum
    }
}

/// One of them gives way to the others.
const KINDS: [&str; 5] = ["stone", "planks", "coal", "iron_axe", "dead_bush"];

fn stack(name: &str, count: u8) -> ItemStack {
    ItemStack::new(content().items.id(name).unwrap(), count).unwrap()
}

fn each(mode: GameMode, test: impl Fn(Game, u32)) {
    for transport in BOTH {
        for delay in DELAYS {
            test(Game::new(mode, transport, delay), delay);
        }
    }
}

#[test]
fn two_who_take_the_same_both_see_it_at_once_and_one_was_wrong() {
    each(GameMode::Survival, |mut game, delay| {
        let key = game.chest(&[Some(stack("coal", 5))]);
        game.rest(delay);
        let from = Slot::new(CHEST, 0);
        let coal = Some(stack("coal", 5));
        for who in 0..2 {
            assert!(game.act(who, InventoryAction::QuickMove { from }));
            assert_eq!(game.players[who].client.items().own().get(0), coal);
        }
        game.rest(delay);
        game.check();
        let has = |game: &Game, who: usize| game.players[who].client.items().own().get(0);
        assert_eq!([has(&game, 0), has(&game, 1)], [coal, None]);
        // What the second one does next goes by what is true.
        assert!(!game.act(1, InventoryAction::QuickMove { from }));
        assert!(game.sim.remove_container(key).is_some());
        game.rest(delay);
        assert!(
            game.players
                .iter()
                .all(|player| player.client.items().open().is_none())
        );
    });
}

#[test]
fn a_block_that_the_server_refuses_is_back_in_the_hand() {
    each(GameMode::Survival, |mut game, delay| {
        assert_eq!(game.give(0, stack("planks", 1)), None);
        game.rest(delay);
        let client = &mut game.players[0].client;
        assert_eq!(client.held(), Some("planks"));
        look_on(client, SPOT);
        game.players[0].garbles = true;
        game.click(0, Action::Place);
        let above = SPOT.step(Direction::Up);
        let planks = content().blocks.state("planks").unwrap();
        if delay > 0 {
            // Used up, and seen where it was put.
            assert_eq!(game.players[0].client.held(), None);
            assert_eq!(game.players[0].client.world.block(above), Some(planks));
        }
        game.rest(delay);
        game.check();
        let client = &game.players[0].client;
        assert_eq!((client.held(), client.refused_edits()), (Some("planks"), 1));
        assert!(client.world.block(above).unwrap().is_air());
        // This time it is not lost on the way.
        game.click(0, Action::Place);
        game.rest(delay);
        game.check();
        let client = &mut game.players[0].client;
        assert_eq!(
            (client.held(), client.world.block(above)),
            (None, Some(planks))
        );
        // With nothing in the hand, nothing is asked for.
        look_on(client, SPOT.step(Direction::South));
        game.click(0, Action::Place);
        game.rest(delay);
        assert_eq!(game.players[0].client.refused_edits(), 1);
        // And broken again it lies there until somebody comes, which both can see.
        look_on(&mut game.players[0].client, above);
        game.mine(0, above);
        game.rest(delay);
        assert!(
            game.players
                .iter()
                .all(|player| player.client.lying().count() == 1)
        );
        assert_eq!(game.sim.count_dropped(stack("planks", 1).item), 1);
    });
}

/// Two blocks away from the players.
const SPOT: BlockPos = BlockPos::new(11, FLOOR, 8);

fn look_on(client: &mut Client, pos: BlockPos) {
    let at = pos.min_corner() + DVec3::new(0.5, 0.999, 0.5);
    let way = (at - client.player.eye()).normalize();
    client
        .player
        .look(way.x.atan2(-way.z) as f32, way.y.asin() as f32);
}

#[test]
fn a_button_held_down_on_a_plant_uses_up_one() {
    each(GameMode::Survival, |mut game, delay| {
        assert_eq!(game.give(0, stack("fern", 9)), None);
        game.rest(delay);
        look_on(&mut game.players[0].client, SPOT);
        let mut actions = ActionState::default();
        actions.press(Action::Place);
        for _ in 0..3 * TICKS_PER_SECOND {
            game.step_with([&actions, &ActionState::default()]);
            actions.end_frame();
            let own = game.players[0].client.items().own();
            assert_eq!(own.get(0), Some(stack("fern", 8)));
        }
        game.rest(delay);
        game.check();
        assert_eq!(game.players[0].client.refused_edits(), 0);
    });
}

#[test]
fn digging_is_seen_at_once_and_a_refused_one_is_taken_back() {
    each(GameMode::Survival, |mut game, delay| {
        let above = SPOT.step(Direction::Up);
        let planks = content().blocks.state("planks").unwrap();
        let axe = stack("iron_axe", 1);
        assert_eq!(game.give(0, axe), None);
        game.sim.set_block(above, planks);
        game.rest(delay);
        look_on(&mut game.players[0].client, above);
        let worn = |game: &Game| {
            let items = game.players[0].client.items();
            items.held().map(|held| held.damage)
        };

        game.mine(0, above);
        assert_eq!(worn(&game), Some(1));
        game.rest(delay);
        game.check();
        let client = &game.players[0].client;
        assert_eq!(client.refused_edits(), 0);
        assert!(client.world.block(above).unwrap().is_air());

        // What never arrives as it was sent is there again, and has worn nothing.
        game.sim.set_block(above, planks);
        game.rest(delay);
        game.players[0].garbles = true;
        game.mine(0, above);
        game.rest(delay);
        game.check();
        assert_eq!(worn(&game), Some(1));
        let client = &game.players[0].client;
        assert_eq!(client.refused_edits(), 1);
        assert_eq!(client.world.block(above), Some(planks));
        // And the other one has seen it all, but never the cracks of their own.
        assert_eq!(game.players[1].client.world.block(above), Some(planks));
    });
}

#[test]
fn others_see_the_cracks_of_who_digs() {
    each(GameMode::Survival, |mut game, delay| {
        let above = SPOT.step(Direction::Up);
        let planks = content().blocks.state("planks").unwrap();
        game.sim.set_block(above, planks);
        game.rest(delay);
        look_on(&mut game.players[0].client, above);
        let mut actions = ActionState::default();
        actions.press(Action::Break);
        for _ in 0..25 {
            game.step_with([&actions, &ActionState::default()]);
            actions.end_frame();
        }
        for player in &game.players {
            let cracks: Vec<_> = player.client.cracks().collect();
            let [crack] = &cracks[..] else {
                panic!("{cracks:?}");
            };
            assert_eq!((crack.pos, crack.state), (above, planks));
            assert!((1..9).contains(&crack.stage), "{}", crack.stage);
        }
        game.rest(delay);
        game.rest(delay);
        for player in &game.players {
            assert_eq!(player.client.cracks().count(), 0);
        }
    });
}

#[test]
fn a_server_that_is_held_up_takes_nothing_back_from_who_dug_meanwhile() {
    each(GameMode::Survival, |mut game, delay| {
        let above = SPOT.step(Direction::Up);
        let dirt = content().blocks.state("dirt").unwrap();
        // From 150 to 250 ms, before, during and at the end of a dig of a second.
        for held_up in 3..=5 {
            for start in [0, 10, 17, 20] {
                game.sim.set_block(above, dirt);
                game.rest(delay);
                look_on(&mut game.players[0].client, above);
                let mut actions = ActionState::default();
                actions.press(Action::Break);
                for step in 0..24 {
                    if step == start {
                        game.held_up(&mut actions, held_up);
                    }
                    if game.players[0].client.world.block(above) == Some(dirt) {
                        game.step_with([&actions, &ActionState::default()]);
                        actions.end_frame();
                    }
                }
                game.step();
                game.rest(delay);
                let client = &game.players[0].client;
                assert_eq!(client.refused_edits(), 0, "{held_up} from {start}");
                assert!(
                    client.world.block(above).unwrap().is_air(),
                    "{held_up} {start}"
                );
            }
        }
    });
}

#[test]
fn a_slow_frame_in_which_a_dig_begins_does_not_count_for_it() {
    each(GameMode::Survival, |mut game, delay| {
        let above = SPOT.step(Direction::Up);
        game.sim
            .set_block(above, content().blocks.state("dirt").unwrap());
        game.rest(delay);
        look_on(&mut game.players[0].client, above);
        game.players[0].slow = Some(0.5);
        game.mine(0, above);
        game.rest(delay);
        game.check();
        let client = &game.players[0].client;
        assert_eq!(client.refused_edits(), 0);
        assert!(client.world.block(above).unwrap().is_air());
    });
}

/// The server, as far as somebody who has just joined hears of it.
struct Script {
    says: Arc<Mutex<VecDeque<ServerMsg>>>,
    heard: Arc<Mutex<Vec<ClientMsg>>>,
}

impl ClientTransport for Script {
    fn send(&mut self, msg: ClientMsg) -> Result<()> {
        self.heard.lock().unwrap().push(msg);
        Ok(())
    }

    fn try_recv(&mut self) -> Result<Option<ServerMsg>> {
        Ok(self.says.lock().unwrap().pop_front())
    }
}

#[test]
fn a_slot_chosen_before_the_server_says_which_it_was_stays() {
    for (chosen, seen) in [(None, 3), (Some(5), 5), (Some(0), 0)] {
        let says = Arc::<Mutex<VecDeque<_>>>::default();
        let heard = Arc::<Mutex<Vec<_>>>::default();
        let script = Script {
            says: Arc::clone(&says),
            heard: Arc::clone(&heard),
        };
        let jobs = Arc::new(JobPool::new(1).unwrap());
        let view = ViewDistance::new(2);
        let mut client = Client::join(Box::new(script), content(), jobs, view).unwrap();
        let hear = |client: &mut Client, msg| {
            says.lock().unwrap().push_back(msg);
            client.receive(&mut Screen::default(), None).unwrap();
        };
        let welcome = ServerMsg::Welcome {
            protocol: PROTOCOL_VERSION,
            player: PlayerId(1),
            position: DVec3::new(0.5, 64.0, 0.5),
            yaw: 0.0,
            pitch: 0.0,
            time: WorldTime(0),
            game_mode: GameMode::Survival,
        };
        hear(&mut client, welcome);
        if let Some(slot) = chosen {
            assert!(client.hold(slot).unwrap());
            let told = |msg: &ClientMsg| matches!(msg, ClientMsg::HeldSlot(told) if *told == slot);
            assert!(heard.lock().unwrap().iter().any(told));
        }
        hear(&mut client, ServerMsg::HeldSlot(3));
        assert_eq!(client.items().own().held_slot(), seen);
        // Later the server has a reason.
        hear(&mut client, ServerMsg::HeldSlot(7));
        assert_eq!(client.items().own().held_slot(), 7);
    }
}

#[test]
fn in_creative_every_block_can_be_had_and_the_wheel_goes_along_the_hotbar() {
    each(GameMode::Creative, |mut game, delay| {
        // Nobody begins with an empty hand.
        let palette = game.players[0].client.items().palette().to_vec();
        let held = |game: &Game| game.players[0].client.items().held().map(|held| held.item);
        let slot = |game: &Game| game.players[0].client.items().own().held_slot();
        assert_eq!(held(&game), Some(palette[0]));
        game.click(0, Action::NextBlock);
        assert_eq!((slot(&game), held(&game)), (1, None));
        game.click(0, Action::PreviousBlock);
        game.click(0, Action::PreviousBlock);
        assert_eq!(usize::from(slot(&game)), HOTBAR_SLOTS - 1);
        game.click(0, Action::NextBlock);
        assert_eq!((slot(&game), held(&game)), (0, Some(palette[0])));
        for &item in &palette {
            let name = content().items.name(item).unwrap().to_owned();
            assert!(game.players[0].client.take(&name).unwrap(), "{name}");
            assert_eq!(held(&game), Some(item), "{name}");
            game.rest(delay);
        }
        assert!(game.players[0].client.take("planks").unwrap());
        assert!(!game.players[0].client.take("no such thing").unwrap());
        look_on(&mut game.players[0].client, SPOT);
        game.click(0, Action::Place);
        game.rest(delay);
        game.check();
        let client = &game.players[0].client;
        assert_eq!((client.held(), client.refused_edits()), (Some("planks"), 0));
    });
}

#[test]
fn in_survival_only_what_is_there_comes_into_the_hand() {
    each(GameMode::Survival, |mut game, delay| {
        assert_eq!(game.players[0].client.held(), None);
        assert!(!game.players[0].client.take("stone").unwrap());
        for _ in 0..HOTBAR_SLOTS {
            assert_eq!(game.give(0, stack("iron_axe", 1)), None);
        }
        assert_eq!(game.give(0, stack("stone", 3)), None);
        game.rest(delay);
        // It is not in the hotbar, and comes there.
        assert!(game.players[0].client.take("stone").unwrap());
        assert_eq!(game.players[0].client.held(), Some("stone"));
        game.click(0, Action::NextBlock);
        assert_eq!(game.players[0].client.held(), Some("iron_axe"));
        game.click(0, Action::PreviousBlock);
        game.click(0, Action::PreviousBlock);
        assert_eq!(
            usize::from(game.players[0].client.items().own().held_slot()),
            HOTBAR_SLOTS - 1
        );
        assert!(!game.players[0].client.hold(HOTBAR_SLOTS as u8).unwrap());
        game.rest(delay);
        game.check();
    });
}

#[test]
fn items_on_the_ground_are_drawn_where_they_are() {
    let mut game = Game::new(GameMode::Survival, TransportKind::Local, 1);
    assert_eq!(game.give(0, stack("coal", 7)), None);
    game.rest(1);
    game.players[0].client.player.look(0.0, 0.0);
    let from = Slot::own(0);
    assert!(game.act(0, InventoryAction::Drop { from, count: 7 }));
    assert_eq!(game.players[0].client.held(), None);
    (0..5 * TICKS_PER_SECOND).for_each(|_| game.step());
    for player in &game.players {
        let lying: Vec<_> = player.client.lying().collect();
        let [item] = &lying[..] else {
            panic!("{} items", lying.len());
        };
        assert_eq!((item.item, item.count), (stack("coal", 7).item, 7));
        // To the north, on the floor and not in it, and not on its way back.
        assert!((5.0..6.5).contains(&item.position.z), "{}", item.position);
        assert!(
            (0.0..0.5).contains(&(item.position.y - f64::from(FLOOR + 1))),
            "{}",
            item.position
        );
    }
}

// Random play.

#[derive(Clone, Debug)]
enum Event {
    Act(usize, InventoryAction),
    Hold(usize, u8),
    /// At one of four places.
    Click(usize, i32),
    /// The button held at one of them for so many steps.
    Mine(usize, i32, u32),
    /// The next thing they do with items goes wrong.
    Garble(usize),
    /// Out of nowhere, so that both are surprised.
    Give(usize, ItemStack),
    Step,
}

fn slot() -> impl Strategy<Value = Slot> {
    prop_oneof![
        5 => (0_u8..12).prop_map(Slot::own),
        2 => Just(Slot::CURSOR),
        5 => (0_u8..6).prop_map(|index| Slot::new(CHEST, index)),
    ]
}

/// All but throwing things away, after which they come back to whoever stands there.
fn action() -> impl Strategy<Value = InventoryAction> {
    use InventoryAction as A;
    prop_oneof![
        4 => (slot(), slot(), 1_u8..9).prop_map(|(from, to, count)| A::Move { from, to, count }),
        2 => (slot(), slot()).prop_map(|(from, to)| A::Split { from, to }),
        2 => (slot(), slot()).prop_map(|(a, b)| A::Swap { a, b }),
        4 => slot().prop_map(|from| A::QuickMove { from }),
        1 => slot().prop_map(|to| A::Collect { to }),
        2 => (slot(), prop::collection::vec(slot(), 1..5), any::<bool>())
            .prop_map(|(from, to, one_each)| A::Spread { from, to, one_each }),
    ]
}

fn some() -> impl Strategy<Value = ItemStack> {
    (0..KINDS.len(), 1_u8..=64).prop_map(|(kind, count)| {
        let one = stack(KINDS[kind], 1);
        let most = content().items.get(one.item).unwrap().max_stack.get();
        stack(KINDS[kind], count.min(most))
    })
}

fn event() -> impl Strategy<Value = Event> {
    let who = 0_usize..2;
    let thrown = (slot(), 1_u8..9);
    let thrown = thrown.prop_map(|(from, count)| InventoryAction::Drop { from, count });
    prop_oneof![
        12 => (who.clone(), action()).prop_map(|(who, action)| Event::Act(who, action)),
        1 => (who.clone(), thrown).prop_map(|(who, action)| Event::Act(who, action)),
        2 => (who.clone(), 0_u8..9).prop_map(|(who, slot)| Event::Hold(who, slot)),
        2 => (who.clone(), 0..4).prop_map(|(who, at)| Event::Click(who, at)),
        // Never long enough for stone by hand, which gives nothing.
        2 => (who.clone(), 0..4, 1_u32..90).prop_map(|(who, at, steps)| Event::Mine(who, at, steps)),
        3 => who.clone().prop_map(Event::Garble),
        1 => (who, some()).prop_map(|(who, stack)| Event::Give(who, stack)),
        8 => Just(Event::Step),
    ]
}

fn place_of(at: i32) -> BlockPos {
    let pos = SPOT.step(Direction::East);
    BlockPos::new(pos.x - at % 2, pos.y, pos.z + at / 2)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// However wrong the guesses were, in the end everybody sees the truth, and it adds up.
    #[test]
    fn wrong_guesses_are_put_right_and_neither_make_nor_lose_an_item(
        there in prop::collection::vec(prop::option::of(some()), 6),
        own in prop::collection::vec((0_usize..2, some()), 1..8),
        events in prop::collection::vec(event(), 1..80),
        delay in prop::sample::select(&DELAYS[..]),
    ) {
        for transport in BOTH {
            let mut game = Game::new(GameMode::Survival, transport, delay);
            let key = game.chest(&there);
            for (who, stack) in &own {
                assert_eq!(game.give(*who, *stack), None);
            }
            game.rest(delay);
            game.check();
            let mut expected = game.sum(Some(key));
            for event in &events {
                match event {
                    Event::Act(who, action) => {
                        // Whether it is possible is for the client to say.
                        game.act(*who, action.clone());
                    }
                    Event::Hold(who, slot) => {
                        assert!(game.players[*who].client.hold(*slot).unwrap());
                    }
                    Event::Click(who, at) => {
                        look_on(&mut game.players[*who].client, place_of(*at));
                        game.click(*who, Action::Place);
                    }
                    Event::Mine(who, at, steps) => {
                        look_on(&mut game.players[*who].client, place_of(*at));
                        game.hold_break(*who, *steps);
                    }
                    Event::Garble(who) => game.players[*who].garbles = true,
                    Event::Give(who, stack) => {
                        let left = game.give(*who, *stack).map_or(0, |left| left.count.get());
                        let given = u64::from(stack.count.get() - left);
                        *expected.entry(stack.item.0).or_default() += given;
                    }
                    Event::Step => game.step(),
                }
            }
            game.rest(delay);
            // What was thrown flies back to who stands there.
            (0..3 * TICKS_PER_SECOND).for_each(|_| game.step());
            game.rest(delay);
            game.check();
            prop_assert_eq!(game.sum(Some(key)), expected);
        }
    }

    /// Nothing flickers for who is alone, however long the answers take.
    #[test]
    fn a_right_guess_is_never_taken_back(
        own in prop::collection::vec(some(), 1..8),
        actions in prop::collection::vec((action(), 0..3), 1..40),
        delay in prop::sample::select(&DELAYS[..]),
    ) {
        for transport in BOTH {
            let mut game = Game::new(GameMode::Survival, transport, delay);
            game.chest(&own.iter().copied().map(Some).take(6).collect::<Vec<_>>());
            for stack in &own {
                assert_eq!(game.give(0, *stack), None);
            }
            game.rest(delay);
            let seen = |game: &Game| {
                let items = game.players[0].client.items();
                let (_, there) = items.open().unwrap();
                (*items.own(), there.clone())
            };
            for (action, steps) in &actions {
                game.act(0, action.clone());
                let expected = seen(&game);
                for _ in 0..*steps {
                    game.step();
                    prop_assert_eq!(&seen(&game), &expected);
                }
            }
            let expected = seen(&game);
            game.rest(delay);
            game.check();
            prop_assert_eq!(&seen(&game), &expected);
        }
    }
}
