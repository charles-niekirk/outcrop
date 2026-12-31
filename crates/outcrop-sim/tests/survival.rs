//! What hurts in a world, what death does and what is kept of it, as a client hears of it.

mod common;

use std::path::Path;

use common::{BOTH, TestClient, config, content, settle};
use glam::{DVec3, Vec3};
use outcrop_physics::GRAVITY;
use outcrop_protocol::{
    ClientMsg, ColumnGenerator, MAX_HEALTH, MoveInput, PlayerVitals, ServerMsg,
};
use outcrop_save::RedbStore;
use outcrop_sim::inventory::Container as _;
use outcrop_sim::{DamageSource, Sim, TransportKind};
use outcrop_types::{BlockPos, ColumnPos, GameMode, ItemStack, MIN_Y, TICK_SECONDS};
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
        Self::open(transport, mode, None, None)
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
