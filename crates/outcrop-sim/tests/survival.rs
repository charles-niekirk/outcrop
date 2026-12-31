//! What hurts in a world, what death does and what is kept of it, as a client hears of it.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{BOTH, LONG, TestClient, config, content};
use glam::{DVec3, Vec3};
use outcrop_physics::GRAVITY;
use outcrop_protocol::{
    ClientMsg, ColumnGenerator, InventoryAction, MAX_HEALTH, MoveInput, PlayerVitals, ServerMsg,
    WorldStore as _,
};
use outcrop_save::RedbStore;
use outcrop_sim::inventory::Container as _;
use outcrop_sim::{DamageSource, Sim, TransportKind};
use outcrop_types::{BlockPos, ColumnPos, Direction, GameMode, ItemStack, MIN_Y, TICK_SECONDS};
use outcrop_world::{Column, ColumnStage};

/// The highest block of the floor.
const FLOOR: i32 = 63;
const SPAWN: DVec3 = DVec3::new(8.5, FLOOR as f64 + 1.0, 8.5);
/// Where the feet of whoever stands there are.
const FEET: BlockPos = BlockPos::new(8, FLOOR + 1, 8);
const HEAD: BlockPos = BlockPos::new(8, FLOOR + 2, 8);

/// Stone, two blocks thick.
struct Flat;

impl ColumnGenerator for Flat {
    fn generate(&self, pos: ColumnPos) -> Column {
        let stone = content().blocks.state("stone").unwrap();
        let mut column = Column::empty(pos);
        let origin = pos.section(0).origin();
        for i in 0..32 * 32 {
            for y in FLOOR - 1..=FLOOR {
                let at = BlockPos::new(origin.x + i % 32, y, origin.z + i / 32);
                column.set(at, stone);
            }
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        FEET
    }

    fn version(&self) -> u32 {
        1
    }
}

/// As `common::settle`, at a pace. A server that ticks as fast as it can would be through the
/// time that a client has to show the world before the world was there.
fn settle(sim: &mut Sim, client: &mut TestClient) {
    let start = Instant::now();
    loop {
        let before = client.loaded.len();
        sim.tick();
        client.read();
        let welcomed = (client.other.iter()).any(|msg| matches!(msg, ServerMsg::Welcome { .. }));
        if welcomed && sim.columns().1 == 0 && client.loaded.len() == before {
            return;
        }
        assert!(start.elapsed() < LONG, "still loading");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// One player on foot in a world of their own.
struct Game {
    sim: Sim,
    client: TestClient,
    position: DVec3,
    /// Blocks per second, upwards.
    rise: f64,
    seq: u32,
}

impl Game {
    fn new(transport: TransportKind, mode: GameMode) -> Self {
        let mut game = Self::open(transport, mode, None, None);
        game.ready();
        game
    }

    /// Says that the world can be seen, from when on things happen. Takes a tick.
    fn ready(&mut self) {
        self.client.send(ClientMsg::Ready);
        self.ticks(1);
    }

    /// `folder` keeps the world, and `name` is who comes back to it.
    fn open(
        transport: TransportKind,
        mode: GameMode,
        folder: Option<&Path>,
        name: Option<&str>,
    ) -> Self {
        let mut config = config(Flat, transport);
        config.new_world_mode = mode;
        config.store = folder.map(|folder| {
            let store = RedbStore::open(folder, &content()).unwrap();
            Box::new(store) as _
        });
        let mut sim = Sim::new(config).unwrap();
        let mut client = TestClient::new(sim.connect());
        if let Some(name) = name {
            client.name = name.into();
        }
        client.hello(2);
        settle(&mut sim, &mut client);
        let welcomed = client.other.iter().find_map(|msg| match msg {
            ServerMsg::Welcome { position, .. } => Some(*position),
            _ => None,
        });
        Self {
            sim,
            client,
            position: welcomed.unwrap(),
            rise: 0.0,
            seq: 0,
        }
    }

    /// Saves and ends the world. Returns the name to come back with.
    fn stop(self) -> String {
        self.sim.stop().unwrap();
        self.client.name
    }

    /// Says goodbye, so that the body is saved as it is now, and ends the world.
    fn leave(mut self) -> String {
        self.client.send(ClientMsg::Goodbye);
        self.sim.tick();
        self.sim.tick();
        self.stop()
    }

    fn ticks(&mut self, count: u32) {
        for _ in 0..count {
            self.sim.tick();
            self.client.read();
        }
    }

    fn vitals(&mut self) -> PlayerVitals {
        self.sim.vitals(&self.client.name).unwrap()
    }

    fn health(&mut self) -> u8 {
        self.vitals().health
    }

    fn set(&mut self, pos: BlockPos, name: &str) {
        let state = content().blocks.state(name).unwrap();
        self.sim.set_block(pos, state).unwrap();
    }

    /// Stone around the two blocks that a player fills, so that what is poured there stays.
    fn wall_in(&mut self) {
        for y in [FEET.y, HEAD.y] {
            for (x, z) in [(7, 8), (9, 8), (8, 7), (8, 9)] {
                self.set(BlockPos::new(x, y, z), "stone");
            }
        }
    }

    /// Says to be there next, and ticks. Returns whether the server took it.
    fn move_to(&mut self, position: DVec3) -> bool {
        self.seq += 1;
        let seq = self.seq;
        self.client.send(ClientMsg::Move(MoveInput {
            seq,
            position,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: true,
            sneaking: false,
            flying: false,
        }));
        self.ticks(1);
        let refused = self.client.other.iter().any(
            |msg| matches!(msg, ServerMsg::CorrectPosition { seq: refused, .. } if *refused == seq),
        );
        if !refused {
            self.position = position;
        }
        !refused
    }

    /// Along the level, at a walk.
    fn walk(&mut self, to: DVec3) {
        let from = self.position;
        let steps = ((to - from).length() / 0.2).ceil().max(1.0) as u32;
        for step in 1..=steps {
            let next = from.lerp(to, f64::from(step) / f64::from(steps));
            assert!(self.move_to(next), "refused at {next}");
        }
    }

    /// Falls as the physics go, until at this height.
    fn fall(&mut self, to: f64) {
        while self.position.y > to {
            self.rise = (self.rise - GRAVITY * TICK_SECONDS).max(-60.0);
            let y = (self.position.y + self.rise * TICK_SECONDS).max(to);
            assert!(self.move_to(self.position.with_y(y)), "refused at {y}");
        }
    }

    fn die(&mut self) {
        let name = self.client.name.clone();
        assert!(self.sim.damage(&name, 200, DamageSource::Drowning));
        self.ticks(2);
        assert_eq!(self.health(), 0);
    }

    fn respawn(&mut self) {
        self.client.other.clear();
        self.client.send(ClientMsg::Respawn);
        self.ticks(2);
        let told = self.client.other.iter().find_map(|msg| match msg {
            ServerMsg::Teleported { position, .. } => Some(*position),
            _ => None,
        });
        assert_eq!(told, Some(SPAWN));
        (self.position, self.rise) = (SPAWN, 0.0);
        assert_eq!(self.health(), MAX_HEALTH);
        self.ready();
    }

    /// All that the player has, and all that lies about, by kind.
    fn count(&mut self, names: &[&str]) -> Vec<(u64, u64)> {
        let inventory = self.sim.inventory(&self.client.name).unwrap();
        names
            .iter()
            .map(|name| {
                let item = content().items.id(name).unwrap();
                let slots = (0..outcrop_sim::inventory::SLOTS).map(|slot| inventory.get(slot));
                let held: u64 = slots
                    .chain([inventory.cursor()])
                    .flatten()
                    .filter(|stack| stack.item == item)
                    .map(|stack| u64::from(stack.count.get()))
                    .sum();
                (held, self.sim.count_dropped(item))
            })
            .collect()
    }

    fn give(&mut self, name: &str, count: u8) {
        let item = content().items.id(name).unwrap();
        let stack = ItemStack::new(item, count).unwrap();
        assert_eq!(self.sim.give(&self.client.name, stack), None);
    }
}

#[test]
fn a_block_that_pricks_takes_a_point_at_a_time() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.set(FEET, "cactus");
        game.ticks(1);
        assert_eq!(game.health(), MAX_HEALTH - 1);
        // Not again for half a second.
        game.ticks(9);
        assert_eq!(game.health(), MAX_HEALTH - 1);
        game.ticks(1);
        assert_eq!(game.health(), MAX_HEALTH - 2);
        game.set(FEET, "air");
        game.ticks(40);
        assert_eq!(game.health(), MAX_HEALTH - 2);
    }
}

#[test]
fn lava_burns_on_after_it_is_left_until_water_puts_it_out() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.wall_in();
        game.set(FEET, "lava");
        game.ticks(1);
        assert_eq!(game.health(), MAX_HEALTH - 4);
        assert_eq!(game.vitals().burning, 299);
        game.set(FEET, "air");
        game.ticks(100);
        let burnt = game.health();
        assert!((10..MAX_HEALTH - 4).contains(&burnt), "{burnt}");
        assert!(game.vitals().burning > 0);
        game.set(FEET, "water");
        game.ticks(1);
        assert_eq!(game.vitals().burning, 0);
        let health = game.health();
        game.ticks(60);
        assert!(game.health() >= health);
    }
}

#[test]
fn nobody_holds_their_breath_for_more_than_fifteen_seconds() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.wall_in();
        game.set(FEET, "water");
        game.set(HEAD, "water");
        game.ticks(299);
        assert_eq!(game.health(), MAX_HEALTH);
        assert_eq!(game.vitals().air, 1);
        game.ticks(22);
        assert!(game.health() < MAX_HEALTH);
        game.set(HEAD, "air");
        game.ticks(60);
        assert_eq!(game.vitals().air, 300);
    }
}

/// Nobody walks out of the world, so only one who flew out of it can be there on foot.
#[test]
fn below_the_world_is_death_and_nothing_is_dropped_there() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Creative);
        game.give("stone", 9);
        game.client.move_to(SPAWN.with_y(f64::from(MIN_Y) - 20.0));
        game.ticks(2);
        game.client
            .send(ClientMsg::RequestGameMode(GameMode::Survival));
        game.ticks(60);
        assert_eq!(game.health(), 0);
        assert_eq!(game.count(&["stone"]), [(9, 0)]);
    }
}

#[test]
fn a_walker_cannot_climb_the_air_nor_stand_on_it() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        // A first step up is a jump. Level after level after level is not.
        let mut taken = 0;
        while taken < 20 && game.move_to(game.position + DVec3::Y * 0.2) {
            taken += 1;
        }
        assert!((1..5).contains(&taken), "{taken}");
        // Nor over a hole.
        let mut game = Game::new(transport, GameMode::Survival);
        for x in 9..16 {
            game.set(BlockPos::new(x, FLOOR, 8), "air");
            game.set(BlockPos::new(x, FLOOR - 1, 8), "air");
        }
        let mut taken = 0;
        while taken < 30 && game.move_to(game.position + DVec3::X * 0.2) {
            taken += 1;
        }
        // As far as a jump from the edge could carry them, and no further.
        assert!((1..15).contains(&taken), "{taken}");
    }
}

#[test]
fn what_the_dead_carried_lies_where_they_fell_until_they_fetch_it() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        // Every slot, so that nothing can be left out unnoticed.
        for _ in 0..30 {
            game.give("stone", 64);
        }
        for _ in 0..6 {
            game.give("planks", 64);
        }
        let all = [(30 * 64, 0), (6 * 64, 0)];
        assert_eq!(game.count(&["stone", "planks"]), all);
        let away = SPAWN + DVec3::new(10.0, 0.0, 0.0);
        game.walk(away);
        game.die();
        let lying = [(0, 30 * 64), (0, 6 * 64)];
        assert_eq!(game.count(&["stone", "planks"]), lying);
        // Lying right by it, the dead take nothing back, and do not move.
        game.ticks(60);
        assert_eq!(game.count(&["stone", "planks"]), lying);
        game.client.other.clear();
        assert!(game.move_to(away + DVec3::X * 0.2));
        assert!(game.client.other.is_empty(), "{:?}", game.client.other);
        game.respawn();
        game.walk(away);
        game.ticks(60);
        assert_eq!(game.count(&["stone", "planks"]), all);
    }
}

#[test]
fn whoever_leaves_dead_comes_back_alive_at_the_start() {
    for transport in BOTH {
        let folder = tempfile::tempdir().unwrap();
        let open = |name: Option<&str>| {
            Game::open(transport, GameMode::Survival, Some(folder.path()), name)
        };
        let mut game = open(None);
        game.give("coal", 7);
        game.ready();
        game.walk(SPAWN + DVec3::new(6.0, 0.0, 0.0));
        game.die();
        let name = game.stop();
        let mut game = open(Some(&name));
        assert_eq!(game.position, SPAWN);
        assert_eq!(game.health(), MAX_HEALTH);
        assert_eq!(game.count(&["coal"]), [(0, 7)]);
    }
}

#[test]
fn health_and_a_fall_that_is_under_way_are_kept() {
    for transport in BOTH {
        let folder = tempfile::tempdir().unwrap();
        let open = |name: Option<&str>| {
            Game::open(transport, GameMode::Survival, Some(folder.path()), name)
        };
        let mut game = open(None);
        game.ready();
        // A shaft below the start, with a floor twelve blocks down.
        for x in 7..=9 {
            for z in 7..=9 {
                game.set(BlockPos::new(x, FLOOR - 12, z), "stone");
            }
        }
        game.set(BlockPos::new(8, FLOOR, 8), "air");
        game.set(BlockPos::new(8, FLOOR - 1, 8), "air");
        game.fall(SPAWN.y - 7.0);
        let before = game.vitals();
        assert_eq!(before.health, MAX_HEALTH);
        assert!((before.fallen - 7.0).abs() < 0.01, "{}", before.fallen);
        let name = game.stop();

        let mut game = open(Some(&name));
        assert_eq!(game.vitals(), before);
        game.ready();
        game.fall(f64::from(FLOOR - 11));
        game.ticks(1);
        // Twelve blocks, of which three do nothing.
        assert_eq!(game.health(), MAX_HEALTH - 9);
        let name = game.stop();
        let mut game = open(Some(&name));
        // Still hurt, though the world may have healed them while it loaded.
        assert!(game.health() < MAX_HEALTH);
    }
}

#[test]
fn creative_players_are_never_hurt() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Creative);
        game.wall_in();
        game.set(FEET, "lava");
        game.set(HEAD, "water");
        let name = game.client.name.clone();
        game.sim.damage(&name, 200, DamageSource::Drowning);
        game.sim
            .damage(&name, 5, DamageSource::Attack { from: DVec3::ZERO });
        game.ticks(400);
        assert_eq!(game.vitals(), PlayerVitals::default());
        let told = |msg: &ServerMsg| matches!(msg, ServerMsg::Vitals(_) | ServerMsg::Knockback(_));
        assert!(!game.client.other.iter().any(told));
        // And may walk on air, having flight to fall back on.
        for _ in 0..20 {
            assert!(game.move_to(game.position + DVec3::Y * 0.2));
        }
    }
}

#[test]
fn whoever_stops_flying_inside_a_rock_is_put_on_top_of_it() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Creative);
        for y in FEET.y..FEET.y + 3 {
            game.set(BlockPos::new(8, y, 8), "stone");
        }
        game.client.other.clear();
        let survival = ClientMsg::RequestGameMode(GameMode::Survival);
        game.client.send(survival);
        game.ticks(2);
        let above = SPAWN + DVec3::Y * 3.0;
        let put = |msg: &ServerMsg| matches!(msg, ServerMsg::Teleported { position, .. } if *position == above);
        assert!(game.client.other.iter().any(put), "{:?}", game.client.other);
        let changed = ServerMsg::GameModeChanged(GameMode::Survival);
        assert!(game.client.other.contains(&changed));
        assert_eq!(game.health(), MAX_HEALTH);
    }
}

/// A server that was stopped for a moment reads what was said meanwhile in the first tick that it
/// catches up with. A meal is not judged as if that time had not been.
#[test]
fn a_meal_said_while_the_server_was_behind_counts_the_time() {
    for stall in 3..=5 {
        let folder = tempfile::tempdir().unwrap();
        let mut game = Game::hungry(folder.path());
        game.give("berries", 20);
        // Two that a held up connection delivers at once, which is all that are kept in reserve.
        game.client.send(ClientMsg::Eat { seq: 1 });
        game.client.send(ClientMsg::Eat { seq: 2 });
        game.ticks(1);
        assert_eq!(game.count(&["berries"])[0].0, 18);
        // The third one is chewed for its whole 32 ticks, the last of which the server is late
        // for.
        game.ticks(31 - stall);
        game.client.send(ClientMsg::Eat { seq: 3 });
        game.sim.catch_up(u64::from(stall));
        game.ticks(stall + 1);
        assert_eq!(
            game.count(&["berries"])[0].0,
            17,
            "a stall of {stall} ticks"
        );
    }
}

/// Digs the block at `pos` for so many ticks, and asks for it to be broken.
fn dig(game: &mut Game, seq: u32, pos: BlockPos, ticks: u32) {
    game.client.send(ClientMsg::Dig(Some(pos)));
    game.ticks(ticks);
    game.client.send(ClientMsg::BreakBlock { seq, pos });
    game.ticks(1);
}

/// Beside the feet, on the floor's level.
const GROUND: BlockPos = BlockPos::new(9, FLOOR, 8);

#[test]
fn mining_makes_hungry_once_for_each_block_that_is_broken() {
    let work = content().food.hunger().mining;
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.set(GROUND, "dirt");
        // Too soon, and refused.
        dig(&mut game, 1, GROUND, 2);
        assert_eq!(game.answers().last(), Some(&(1, false)));
        assert_eq!(game.vitals().exhaustion, 0.0);
        dig(&mut game, 2, GROUND, 25);
        assert_eq!(game.answers().last(), Some(&(2, true)));
        assert_eq!(game.vitals().exhaustion, work);
        // Asking again for what is gone is no more work.
        game.client.send(ClientMsg::BreakBlock {
            seq: 3,
            pos: GROUND,
        });
        game.ticks(2);
        assert_eq!(game.vitals().exhaustion, work);
        game.set(GROUND, "dirt");
        dig(&mut game, 4, GROUND, 25);
        assert_eq!(game.vitals().exhaustion, work + work);
        // What gives way at once is none.
        let plant = GROUND.step(Direction::Up);
        game.set(plant, "grass_tuft");
        dig(&mut game, 5, plant, 1);
        assert_eq!(game.answers().last(), Some(&(5, true)));
        assert_eq!(game.vitals().exhaustion, work + work);

        let mut game = Game::new(transport, GameMode::Creative);
        game.client.send(ClientMsg::BreakBlock {
            seq: 1,
            pos: GROUND,
        });
        game.ticks(2);
        assert_eq!(game.answers().last(), Some(&(1, true)));
        assert_eq!(game.vitals().exhaustion, 0.0);
    }
}

/// The cracks that this player was last told of.
fn cracks(client: &mut TestClient) -> Vec<BlockPos> {
    client.read();
    let last = client.other.iter().rev().find_map(|msg| match msg {
        ServerMsg::Cracks(cracks) => Some(cracks),
        _ => None,
    });
    last.into_iter().flatten().map(|crack| crack.pos).collect()
}

#[test]
fn a_dig_ends_with_the_digger() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        let mut other = game.company();
        game.set(GROUND, "dirt");
        game.client.send(ClientMsg::Dig(Some(GROUND)));
        game.ticks(5);
        assert_eq!(cracks(&mut other), [GROUND]);
        game.die();
        game.ticks(1);
        assert_eq!(cracks(&mut other), []);
        // The dead begin nothing, not even in the tick in which they begin again.
        game.client.send(ClientMsg::Dig(Some(GROUND)));
        game.ticks(3);
        assert_eq!(cracks(&mut other), []);
        game.client.send(ClientMsg::Dig(Some(GROUND)));
        game.client.send(ClientMsg::Respawn);
        game.ticks(30);
        assert_eq!(cracks(&mut other), []);
        // And nothing of the dig from before counts.
        game.client.send(ClientMsg::BreakBlock {
            seq: 1,
            pos: GROUND,
        });
        game.ticks(2);
        assert_eq!(game.answers().last(), Some(&(1, false)));
        dig(&mut game, 2, GROUND, 25);
        assert_eq!(game.answers().last(), Some(&(2, true)));
    }
}

/// Their client counts the wear of the tool with each block that it asks for.
#[test]
fn the_dead_hear_that_their_tool_is_as_it_was() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.die();
        game.client.items.clear();
        game.client.send(ClientMsg::BreakBlock {
            seq: 5,
            pos: GROUND,
        });
        game.ticks(3);
        let mut answered = game.client.items.iter().filter_map(|msg| match msg {
            ServerMsg::InventorySlots(slots) => Some(slots.answered),
            _ => None,
        });
        assert_eq!(answered.next_back(), Some(5));
    }
}

#[test]
fn sending_many_meals_at_once_eats_no_faster() {
    let mut game = Game::new(TransportKind::Local, GameMode::Survival);
    game.give("berries", 20);
    let name = game.client.name.clone();
    assert!(game.sim.damage(&name, 15, DamageSource::Drowning));
    // Healing is paid for in food.
    for _ in 0..2000 {
        if game.vitals().food <= 10 {
            break;
        }
        game.ticks(1);
    }
    let food = game.vitals().food;
    assert!(food < MAX_HEALTH, "{food}");
    for seq in 1..=10 {
        game.client.send(ClientMsg::Eat { seq });
    }
    game.ticks(2);
    let eaten = 20 - game.count(&["berries"])[0].0;
    assert!((1..=2).contains(&eaten), "{eaten}");
}

impl Game {
    /// A player in survival who has little food in them, in a world that `folder` keeps.
    fn hungry(folder: &Path) -> Self {
        let open = |name: Option<&str>| {
            Self::open(TransportKind::Local, GameMode::Survival, Some(folder), name)
        };
        let name = open(None).leave();
        let mut store = RedbStore::open(folder, &content()).unwrap();
        let mut saved = store.load_player(&name).unwrap().unwrap();
        (saved.vitals.food, saved.vitals.saturation) = (6, 0.0);
        store.save_player(&name, &saved).unwrap();
        drop(store);
        let mut game = open(Some(&name));
        game.ready();
        game
    }

    /// Another player, who has joined and sees the world.
    fn company(&mut self) -> TestClient {
        let mut other = TestClient::new(self.sim.connect());
        other.hello(2);
        settle(&mut self.sim, &mut other);
        other.send(ClientMsg::Ready);
        other
    }

    /// The answers to edits that have come, by number.
    fn answers(&self) -> Vec<(u32, bool)> {
        (self.client.other.iter())
            .filter_map(|msg| match *msg {
                ServerMsg::EditResult { seq, accepted } => Some((seq, accepted)),
                _ => None,
            })
            .collect()
    }

    /// A shaft below the start, three blocks wide, with a floor `depth` blocks down.
    fn dig_shaft(&mut self, depth: i32) {
        for x in 7..=9 {
            for z in 7..=9 {
                self.set(BlockPos::new(x, FLOOR - depth, z), "stone");
            }
        }
        self.set(BlockPos::new(8, FLOOR, 8), "air");
        self.set(BlockPos::new(8, FLOOR - 1, 8), "air");
    }

    /// Water that runs east along a channel through the start, from a source some way west.
    fn pour_stream(&mut self) {
        for x in 3..=15 {
            for z in [7, 9] {
                self.set(BlockPos::new(x, FEET.y, z), "stone");
            }
        }
        self.set(BlockPos::new(3, FEET.y, 8), "stone");
        self.set(BlockPos::new(4, FEET.y, 8), "water");
        self.ticks(80);
    }
}

#[test]
fn the_dead_do_nothing_but_begin_again() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.die();
        let ground = BlockPos::new(9, FLOOR, 8);
        let held = game.sim.inventory(&game.client.name).unwrap().held_slot();
        game.client.other.clear();
        game.client.items.clear();
        // Not through `send`, which would take a block in the hand first.
        game.client.send(ClientMsg::BreakBlock {
            seq: 1,
            pos: ground,
        });
        game.client.send(ClientMsg::HeldSlot(3));
        game.client.send(ClientMsg::Eat { seq: 2 });
        game.client
            .send(ClientMsg::RequestGameMode(GameMode::Creative));
        game.client.send(ClientMsg::InventoryAction {
            seq: 3,
            action: InventoryAction::Close,
        });
        game.ticks(3);
        // Refused, and answered, so that the client takes back what it has shown.
        assert_eq!(game.answers(), [(1, false)]);
        let answered = |msg: &ServerMsg| match msg {
            ServerMsg::InventorySlots(slots) => Some(slots.answered),
            _ => None,
        };
        assert_eq!(
            game.client.items.iter().filter_map(answered).next_back(),
            Some(3)
        );
        assert!(game.client.items.contains(&ServerMsg::HeldSlot(held)));
        let changed = |msg: &ServerMsg| matches!(msg, ServerMsg::GameModeChanged(_));
        assert!(!game.client.other.iter().any(changed));
        assert_eq!(
            game.sim.inventory(&game.client.name).unwrap().held_slot(),
            held
        );
        let there = |msg: &ServerMsg| matches!(msg, ServerMsg::BlocksChanged { .. });
        // The server says what is there, which is what was there.
        assert!(game.client.other.iter().any(there));
        game.respawn();
    }
}

#[test]
fn one_who_begins_again_in_creative_mode_hears_that_they_live() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        let mut other = game.company();
        game.die();
        other.send(ClientMsg::RequestGameMode(GameMode::Creative));
        game.ticks(2);
        game.client.other.clear();
        game.client.send(ClientMsg::Respawn);
        game.ticks(2);
        let alive = |msg: &ServerMsg| matches!(msg, ServerMsg::Vitals(vitals) if vitals.health == MAX_HEALTH);
        assert!(
            game.client.other.iter().any(alive),
            "{:?}",
            game.client.other
        );
    }
}

#[test]
fn beginning_again_and_being_moved_lose_no_answer_to_an_edit() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.die();
        game.client.other.clear();
        let ground = BlockPos::new(9, FLOOR, 8);
        game.client.send(ClientMsg::BreakBlock {
            seq: 7,
            pos: ground,
        });
        game.client.send(ClientMsg::Respawn);
        game.ticks(3);
        assert_eq!(game.answers(), [(7, false)]);

        let mut game = Game::new(transport, GameMode::Creative);
        for y in FEET.y..FEET.y + 3 {
            game.set(BlockPos::new(8, y, 8), "stone");
        }
        game.client.other.clear();
        game.client.send(ClientMsg::BreakBlock {
            seq: 9,
            pos: ground,
        });
        game.client
            .send(ClientMsg::RequestGameMode(GameMode::Survival));
        game.ticks(3);
        let moved = |msg: &ServerMsg| matches!(msg, ServerMsg::Teleported { .. });
        assert!(game.client.other.iter().any(moved));
        assert_eq!(game.answers(), [(9, true)]);
    }
}

#[test]
fn nothing_happens_to_a_player_before_they_see_the_world() {
    for transport in BOTH {
        let mut game = Game::open(transport, GameMode::Survival, None, None);
        game.set(FEET, "cactus");
        game.ticks(100);
        assert_eq!(game.vitals(), PlayerVitals::default());
        game.ready();
        assert_eq!(game.health(), MAX_HEALTH - 1);
        // Nor after they begin again.
        game.die();
        game.client.send(ClientMsg::Respawn);
        game.ticks(100);
        assert_eq!(game.health(), MAX_HEALTH);
        game.ready();
        assert_eq!(game.health(), MAX_HEALTH - 1);
        // A client that never says so is not safe for ever.
        let mut game = Game::open(transport, GameMode::Survival, None, None);
        game.set(FEET, "cactus");
        game.ticks(700);
        assert!(game.health() < MAX_HEALTH);
    }
}

/// Leaving in the same tick as landing is no way out of the landing.
#[test]
fn a_fall_counts_for_one_who_leaves_as_they_land() {
    for transport in BOTH {
        let folder = tempfile::tempdir().unwrap();
        let open = |name: Option<&str>| {
            Game::open(transport, GameMode::Survival, Some(folder.path()), name)
        };
        let mut game = open(None);
        game.ready();
        game.dig_shaft(12);
        let floor = f64::from(FLOOR - 11);
        game.fall(floor + 0.5);
        assert_eq!(game.health(), MAX_HEALTH);
        game.seq += 1;
        game.client.send(ClientMsg::Move(MoveInput {
            seq: game.seq,
            position: game.position.with_y(floor),
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: true,
            sneaking: false,
            flying: false,
        }));
        let name = game.leave();
        let mut game = open(Some(&name));
        assert_eq!(game.position.y, floor);
        assert_eq!(game.health(), MAX_HEALTH - 9);
    }
}

#[test]
fn a_body_is_kept_as_it_was() {
    for transport in BOTH {
        let folder = tempfile::tempdir().unwrap();
        let open = |name: Option<&str>| {
            Game::open(transport, GameMode::Survival, Some(folder.path()), name)
        };
        let mut game = open(None);
        game.ready();
        // Healing costs food.
        let name = game.client.name.clone();
        assert!(game.sim.damage(&name, 15, DamageSource::Drowning));
        game.ticks(600);
        // A jump, for work that does not yet add up to a point.
        assert!(game.move_to(SPAWN + DVec3::Y * 0.3));
        assert!(game.move_to(SPAWN));
        game.wall_in();
        game.set(FEET, "water");
        game.set(HEAD, "water");
        game.ticks(100);
        game.set(HEAD, "air");
        game.set(FEET, "lava");
        game.ticks(1);
        game.set(FEET, "air");
        let before = game.vitals();
        assert!(before.food < 20 && before.saturation < 5.0, "{before:?}");
        assert!(before.exhaustion > 0.0, "{before:?}");
        assert!(before.air < 300 && before.burning > 0, "{before:?}");
        let name = game.leave();
        let mut game = open(Some(&name));
        assert_eq!(game.vitals(), before);
    }
}

#[test]
fn what_cannot_be_in_a_save_is_put_right() {
    let folder = tempfile::tempdir().unwrap();
    let open = |name: Option<&str>| {
        let folder = Some(folder.path());
        Game::open(TransportKind::Local, GameMode::Survival, folder, name)
    };
    let name = open(None).stop();
    let mut store = RedbStore::open(folder.path(), &content()).unwrap();
    let mut saved = store.load_player(&name).unwrap().unwrap();
    saved.vitals = PlayerVitals {
        health: 200,
        food: 200,
        saturation: f32::NAN,
        exhaustion: 1.0e30,
        air: u16::MAX,
        burning: u16::MAX,
        fallen: 1.0e30,
    };
    store.save_player(&name, &saved).unwrap();
    drop(store);
    let vitals = open(Some(&name)).vitals();
    assert_eq!((vitals.health, vitals.food, vitals.air), (20, 20, 300));
    assert_eq!((vitals.saturation, vitals.exhaustion), (0.0, 40.0));
    assert_eq!(vitals.burning, 1200);
    // From the top of the world to its bottom.
    assert!(vitals.fallen <= 512.0, "{}", vitals.fallen);
}

#[test]
fn breath_is_held_only_below_the_surface() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.wall_in();
        // Flowing water that stands lower in its block than the eyes are.
        game.set(HEAD, "water[level=5]");
        game.ticks(1);
        assert_eq!(game.vitals().air, 300);
        game.set(HEAD, "water");
        game.ticks(1);
        assert_eq!(game.vitals().air, 299);
    }
}

#[test]
fn flowing_water_leaves_falling_blocks_and_items_where_they_are() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.pour_stream();
        game.client.other.clear();
        game.set(BlockPos::new(10, FEET.y + 6, 8), "gravel");
        game.give("stone", 64);
        game.die();
        game.ticks(200);
        let gravel = content().blocks.state("gravel").unwrap();
        let at = BlockPos::new(10, FEET.y, 8);
        assert_eq!(game.sim.set_block(at, gravel), Some(gravel));
        // Straight down, through the water as well.
        let across: Vec<f64> = (game.client.other.iter())
            .filter_map(|msg| match msg {
                ServerMsg::FallingBlocks(falling) => Some(falling),
                _ => None,
            })
            .flat_map(|falling| falling.iter().map(|block| block.position.x))
            .collect();
        assert!(!across.is_empty());
        assert!(across.iter().all(|&x| x == 10.5), "{across:?}");
        let lying = (game.client.items.iter())
            .filter_map(|msg| match msg {
                ServerMsg::DroppedItems(news) => news.seen.last(),
                _ => None,
            })
            .next_back()
            .unwrap();
        // Where they were thrown. In a current they would be a block further on.
        assert!(
            (lying.position.x - SPAWN.x).abs() < 0.7,
            "{}",
            lying.position
        );
    }
}

/// A column takes so many stacks and no more. Whoever dies on a full one keeps the rest.
#[test]
fn death_loses_nothing_where_the_ground_is_full() {
    let mut game = Game::new(TransportKind::Local, GameMode::Survival);
    let away = DVec3::new(16.5, SPAWN.y, 16.5);
    for _ in 0..8 {
        for _ in 0..36 {
            game.give("stone", 64);
        }
        game.walk(away);
        game.die();
        game.respawn();
    }
    let held: u64 = game.count(&["stone"])[0].0;
    assert_eq!(held, 32 * 64);
    assert_eq!(game.count(&["stone"]), [(32 * 64, 256 * 64)]);
}

#[test]
fn death_loses_nothing_where_the_world_is_not_loaded() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Creative);
        game.give("stone", 9);
        let name = game.client.name.clone();
        // All in one tick, before the server has a column there.
        game.client.move_to(SPAWN + DVec3::X * 3000.0);
        game.client
            .send(ClientMsg::RequestGameMode(GameMode::Survival));
        assert!(game.sim.damage(&name, 200, DamageSource::Drowning));
        game.ticks(2);
        assert_eq!(game.health(), 0);
        assert_eq!(game.count(&["stone"]), [(9, 0)]);
    }
}

#[test]
fn a_beginning_that_is_built_over_is_above_what_stands_there() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.die();
        for y in FEET.y..FEET.y + 3 {
            game.set(BlockPos::new(8, y, 8), "stone");
        }
        game.client.other.clear();
        game.client.send(ClientMsg::Respawn);
        game.ticks(3);
        let mut told = (game.client.other.iter()).filter_map(|msg| match msg {
            ServerMsg::Teleported { position, .. } => Some(*position),
            _ => None,
        });
        assert_eq!(told.next_back(), Some(SPAWN + DVec3::Y * 3.0));
    }
}

/// The server puts a falling player back once, and the fall is as long as it was.
#[test]
fn a_fall_is_counted_across_a_correction() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Survival);
        game.dig_shaft(12);
        game.fall(SPAWN.y - 6.0);
        assert!(!game.move_to(game.position + DVec3::X * 5.0));
        game.fall(f64::from(FLOOR - 11));
        game.ticks(1);
        assert_eq!(game.health(), MAX_HEALTH - 9);
    }
}

#[test]
fn creative_players_do_not_fall_hurt_nor_starve_nor_die_below_the_world() {
    for transport in BOTH {
        let mut game = Game::new(transport, GameMode::Creative);
        game.dig_shaft(12);
        game.fall(f64::from(FLOOR - 11));
        game.ticks(1);
        assert_eq!(game.vitals(), PlayerVitals::default());
        // Back and forth at a run, which in survival costs food.
        let bottom = game.position;
        for step in 0..600 {
            let side = if step % 4 < 2 { 0.27 } else { -0.27 };
            assert!(game.move_to(game.position + DVec3::X * side));
        }
        assert_eq!(game.vitals(), PlayerVitals::default());
        game.client.move_to(bottom.with_y(f64::from(MIN_Y) - 20.0));
        game.ticks(100);
        assert_eq!(game.vitals(), PlayerVitals::default());
    }
}
