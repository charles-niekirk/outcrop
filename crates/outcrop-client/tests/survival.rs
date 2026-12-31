//! Clients that predict, ahead of a real server that judges them, over a connection that takes
//! its time: nobody who plays by the rules is put back or hurt for it.

mod common;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use common::{Delayed, Screen, Wire};
use glam::DVec3;
use outcrop_client::{Action, ActionState, Client, ViewDistance};
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{ClientMsg, ClientTransport, ColumnGenerator, MAX_FOOD, MAX_HEALTH, Vitals};
use outcrop_sim::inventory::Container as _;
use outcrop_sim::{DamageSource, ServerConfig, Sim, TransportKind};
use outcrop_types::{BlockPos, ColumnPos, GameMode, ItemStack, TICK_SECONDS};
use outcrop_world::{Column, ColumnStage};

const BOTH: [TransportKind; 2] = [TransportKind::Local, TransportKind::Serialized];
/// See [`Wire`].
const DELAYS: [u32; 3] = [0, 2, 7];
/// The highest block of the floor.
const FLOOR: i32 = 63;
const NAME: &str = "player";

fn content() -> Arc<Content> {
    static CONTENT: OnceLock<Arc<Content>> = OnceLock::new();
    Arc::clone(CONTENT.get_or_init(common::content))
}

#[derive(Clone, Copy)]
enum Land {
    /// A floor, and a platform this far above it to begin on. Past its edge, towards -Z, the
    /// floor is either bare or under two blocks of water.
    Ledge { height: i32, water: bool },
    /// Low steps, slabs and ponds: nothing that anybody can be hurt on.
    Rough,
}

/// What a patch of rough land is: blocks above the floor, or a pond, or a slab.
enum Patch {
    Raised(i32),
    Pond,
    Slab,
}

fn patch(x: i32, z: i32) -> Patch {
    let (i, k) = (x.div_euclid(3), z.div_euclid(3));
    // Where players begin is level.
    if (1..=3).contains(&i) && (1..=3).contains(&k) {
        return Patch::Raised(0);
    }
    let mixed = (i.wrapping_mul(73_856_093) ^ k.wrapping_mul(19_349_663)) as u32;
    match (mixed >> 7) % 9 {
        0..=2 => Patch::Raised(0),
        3 | 4 => Patch::Raised(1),
        5 => Patch::Raised(2),
        6 | 7 => Patch::Pond,
        _ => Patch::Slab,
    }
}

impl ColumnGenerator for Land {
    fn generate(&self, pos: ColumnPos) -> Column {
        let blocks = &content().blocks;
        let [stone, water, slab] =
            ["stone", "water", "cobble_slab"].map(|name| blocks.state(name).unwrap());
        let mut column = Column::empty(pos);
        let origin = pos.section(0).origin();
        for i in 0..32 * 32 {
            let (x, z) = (origin.x + i % 32, origin.z + i / 32);
            let mut set = |y, state| {
                column.set(BlockPos::new(x, y, z), state);
            };
            (FLOOR - 4..=FLOOR).for_each(|y| set(y, stone));
            match *self {
                Self::Ledge { height, water: wet } => {
                    if (4..=12).contains(&x) && (6..=12).contains(&z) {
                        set(FLOOR + height, stone);
                    } else if wet && z < 6 {
                        set(FLOOR - 1, water);
                        set(FLOOR, water);
                    }
                }
                Self::Rough => match patch(x, z) {
                    Patch::Raised(by) => (1..=by).for_each(|y| set(FLOOR + y, stone)),
                    Patch::Pond => {
                        set(FLOOR - 1, water);
                        set(FLOOR, water);
                    }
                    Patch::Slab => set(FLOOR + 1, slab),
                },
            }
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        let height = match *self {
            Self::Ledge { height, .. } => height,
            Self::Rough => 0,
        };
        BlockPos::new(8, FLOOR + 1 + height, 8)
    }

    fn version(&self) -> u32 {
        1
    }
}

struct Game {
    sim: Sim,
    client: Client,
    server: Box<dyn ClientTransport>,
    wire: Arc<Mutex<Wire>>,
    screen: Screen,
    delay: u32,
}

impl Game {
    fn new(land: Land, mode: GameMode, transport: TransportKind, delay: u32) -> Self {
        let jobs = Arc::new(JobPool::new(2).unwrap());
        let mut config = ServerConfig::new(1, content(), Arc::new(land), Arc::clone(&jobs));
        config.transport = transport;
        config.new_world_mode = mode;
        let mut sim = Sim::new(config).unwrap();
        let server = sim.connect();
        let wire = Arc::new(Mutex::new(Wire {
            delay,
            ..Wire::default()
        }));
        let end = Box::new(Delayed(Arc::clone(&wire)));
        let view = ViewDistance::new(2);
        let mut game = Self {
            sim,
            client: Client::join(end, content(), jobs, view).unwrap(),
            server,
            wire,
            screen: Screen::default(),
            delay,
        };
        game.client.player.set_flying(false);
        game.until("the world", |game| {
            game.client.has_joined() && !game.sim.is_busy()
        });
        game.rest();
        game
    }

    fn step_with(&mut self, actions: &ActionState) {
        self.client.steer(actions, TICK_SECONDS);
        self.client.interact(actions, TICK_SECONDS).unwrap();
        self.client.send_move().unwrap();
        self.client.advance_time(TICK_SECONDS);
        {
            let mut wire = self.wire.lock().unwrap();
            let now = wire.now;
            while let Some((_, mut msg)) = wire.up.pop_front_if(|(at, _)| *at <= now) {
                if let ClientMsg::Hello { name, .. } = &mut msg {
                    *name = NAME.into();
                }
                self.server.send(msg).unwrap();
            }
        }
        self.sim.tick();
        {
            let mut wire = self.wire.lock().unwrap();
            while let Some(msg) = self.server.try_recv().unwrap() {
                wire.send_down(msg);
            }
        }
        self.client.receive(&mut self.screen, None).unwrap();
        self.wire.lock().unwrap().now += 1;
    }

    fn step(&mut self) {
        self.step_with(&ActionState::default());
    }

    /// Until all has been answered and heard of.
    fn rest(&mut self) {
        (0..10 + 2 * self.delay).for_each(|_| self.step());
    }

    fn until(&mut self, what: &str, is_so: impl Fn(&mut Self) -> bool) {
        let started = Instant::now();
        while !is_so(self) {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "waited for {what}"
            );
            self.step();
            std::thread::sleep(Duration::from_micros(100));
        }
    }

    /// Holds these for this many steps.
    fn hold(&mut self, held: &[Action], steps: u32) {
        let mut actions = ActionState::default();
        held.iter().for_each(|&action| actions.press(action));
        for _ in 0..steps {
            self.step_with(&actions);
            actions.end_frame();
        }
    }

    fn vitals(&self) -> Vitals {
        self.client.vitals().unwrap()
    }

    fn position(&self) -> DVec3 {
        self.client.player.position
    }
}

fn each(land: Land, mode: GameMode, test: impl Fn(Game)) {
    for transport in BOTH {
        for delay in DELAYS {
            test(Game::new(land, mode, transport, delay));
        }
    }
}

#[test]
fn a_fall_costs_a_point_for_each_block_beyond_three() {
    for (height, hurt) in [(1, 0), (3, 0), (4, 1), (11, 8)] {
        let land = Land::Ledge {
            height,
            water: false,
        };
        each(land, GameMode::Survival, |mut game| {
            game.hold(&[Action::MoveForward], 30);
            game.hold(&[], 30);
            game.rest();
            assert!(game.position().z < 6.0, "{}", game.position());
            assert!(game.position().y < f64::from(FLOOR) + 1.01);
            assert_eq!(game.vitals().health, MAX_HEALTH - hurt, "from {height}");
            assert_eq!(game.client.corrections(), 0);
        });
    }
}

#[test]
fn water_takes_all_of_a_fall() {
    let land = Land::Ledge {
        height: 30,
        water: true,
    };
    each(land, GameMode::Survival, |mut game| {
        game.hold(&[Action::MoveForward], 30);
        game.hold(&[], 60);
        game.rest();
        assert!(game.position().y < f64::from(FLOOR) + 1.0, "swimming");
        assert_eq!(game.vitals().health, MAX_HEALTH);
        assert_eq!(game.client.corrections(), 0);
    });
}

#[test]
fn the_dead_stand_still_until_they_begin_again_where_the_world_does() {
    let land = Land::Ledge {
        height: 30,
        water: false,
    };
    each(land, GameMode::Survival, |mut game| {
        let spawn = game.position();
        game.hold(&[Action::MoveForward], 30);
        game.hold(&[], 40);
        game.rest();
        assert!(game.client.is_dead());
        let fell_to = game.position();
        game.hold(&[Action::MoveForward, Action::Jump], 20);
        assert_eq!(game.position(), fell_to);
        assert!(game.client.respawn().unwrap());
        game.until("a new beginning", |game| !game.client.is_dead());
        game.rest();
        assert!((game.position() - spawn).length() < 0.01);
        assert_eq!(game.vitals().health, MAX_HEALTH);
        assert_eq!(game.client.corrections(), 0);
        // And walks as before.
        game.hold(&[Action::MoveBack], 5);
        game.rest();
        assert!(game.position().z > spawn.z + 0.3);
        assert_eq!(game.client.corrections(), 0);
    });
}

/// Walks, runs, jumps, sneaks and swims about as the numbers of a simple generator say.
fn wander(game: &mut Game, seed: u32, steps: u32) -> (u32, u32) {
    let mut state = seed;
    let mut next = move |below: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 16) % below
    };
    let (mut low, mut high) = (0, 0);
    let mut actions = ActionState::default();
    let mut left = 0;
    for _ in 0..steps {
        if left == 0 {
            left = 5 + next(30);
            actions = ActionState::default();
            actions.press(Action::MoveForward);
            game.client.player.yaw = next(628) as f32 / 100.0;
            for (action, one_in) in [
                (Action::Jump, 3),
                (Action::Sprint, 2),
                (Action::Sneak, 7),
                (Action::MoveLeft, 8),
            ] {
                if next(one_in) == 0 {
                    actions.press(action);
                }
            }
        }
        left -= 1;
        game.step_with(&actions);
        actions.end_frame();
        std::thread::sleep(Duration::from_micros(200));
        low += u32::from(game.position().y < f64::from(FLOOR) + 0.9);
        high += u32::from(game.position().y > f64::from(FLOOR) + 2.9);
    }
    (low, high)
}

#[test]
fn an_honest_walker_is_neither_put_back_nor_hurt() {
    let mut seed = 0;
    let (mut swum, mut climbed) = (0, 0);
    for transport in BOTH {
        for delay in DELAYS {
            seed += 1;
            let mut game = Game::new(Land::Rough, GameMode::Survival, transport, delay);
            let (low, high) = wander(&mut game, seed, 900);
            game.rest();
            (swum, climbed) = (swum + low, climbed + high);
            assert_eq!(game.client.corrections(), 0, "{transport:?} {delay}");
            assert_eq!(game.vitals().health, MAX_HEALTH, "{transport:?} {delay}");
        }
    }
    assert!(swum > 100 && climbed > 100, "{swum} {climbed}");
}

#[test]
fn one_who_is_hit_and_thrown_is_not_put_back_for_it() {
    each(Land::Rough, GameMode::Survival, |mut game| {
        for hit in 0..4 {
            let at = game.position();
            let from = at + DVec3::new(f64::from(hit % 2) - 0.5, 0.0, 1.0);
            let attack = DamageSource::Attack { from };
            assert!(game.sim.damage(NAME, 2, attack));
            // Running into it, away from it, and jumping about.
            game.hold(&[Action::MoveForward, Action::Sprint], 12);
            game.hold(&[Action::MoveBack, Action::Jump], 12);
            game.hold(&[], 12);
        }
        game.rest();
        assert_eq!(game.client.corrections(), 0);
        assert!(game.vitals().health < MAX_HEALTH - 5);
    });
}

#[test]
fn berries_fill_a_hungry_stomach_one_meal_at_a_time() {
    for transport in BOTH {
        let mut game = Game::new(Land::Rough, GameMode::Survival, transport, 4);
        let berries = content().items.id("berries").unwrap();
        let stack = ItemStack::new(berries, 9).unwrap();
        assert_eq!(game.sim.give(NAME, stack), None);
        game.rest();
        // Full stomachs take nothing.
        game.hold(&[Action::Place], 50);
        game.rest();
        let count = |game: &mut Game| game.client.items().held().unwrap().count.get();
        assert_eq!(count(&mut game), 9);
        // Healing is paid for in food.
        assert!(game.sim.damage(NAME, 15, DamageSource::Drowning));
        game.until("hunger", |game| game.vitals().food <= 17);
        game.rest();
        let before = game.vitals().food;
        // A meal takes 32 ticks: one that is broken off is not eaten.
        game.hold(&[Action::Place], 20);
        game.hold(&[], 2);
        assert_eq!(count(&mut game), 9);
        game.hold(&[Action::Place], 34);
        assert_eq!(count(&mut game), 8, "shown at once");
        game.rest();
        assert_eq!(count(&mut game), 8);
        assert_eq!(game.vitals().food, (before + 2).min(MAX_FOOD));
        let theirs = game.sim.inventory(NAME).unwrap();
        assert_eq!(theirs.held().unwrap().count.get(), 8);
    }
}

#[test]
fn leaving_creative_mode_in_mid_air_is_a_fall() {
    let land = Land::Ledge {
        height: 1,
        water: false,
    };
    each(land, GameMode::Creative, |mut game| {
        game.client.player.set_flying(true);
        game.hold(&[Action::Rise], 25);
        game.rest();
        assert!(game.position().y > f64::from(FLOOR) + 9.0);
        assert!(game.client.request_game_mode(GameMode::Survival).unwrap());
        game.until("the news", |game| !game.client.items().is_creative());
        game.hold(&[], 60);
        game.rest();
        assert!(!game.client.player.is_flying());
        assert!(game.position().y < f64::from(FLOOR) + 2.01);
        let health = game.vitals().health;
        assert!(health < MAX_HEALTH, "{health}");
        // Whatever was on its way has been sorted out.
        let corrections = game.client.corrections();
        game.hold(&[Action::MoveBack], 20);
        game.rest();
        assert_eq!(game.client.corrections(), corrections);
        assert_eq!(game.vitals().health, health);
    });
}

#[test]
fn a_fatal_fall_scatters_everything_and_it_can_be_fetched() {
    let land = Land::Ledge {
        height: 6,
        water: false,
    };
    each(land, GameMode::Survival, |mut game| {
        let stone = content().items.id("stone").unwrap();
        let carried = |game: &mut Game| {
            let slots = game.client.items().own();
            (0..slots.len())
                .filter_map(|slot| slots.get(slot))
                .map(|stack| u32::from(stack.count.get()))
                .sum::<u32>()
        };
        for _ in 0..5 {
            let stack = ItemStack::new(stone, 64).unwrap();
            assert_eq!(game.sim.give(NAME, stack), None);
        }
        // So hurt that six blocks are too many.
        assert!(game.sim.damage(NAME, 18, DamageSource::Drowning));
        game.rest();
        assert_eq!(carried(&mut game), 5 * 64);

        game.hold(&[Action::MoveForward], 30);
        game.until("death", |game| game.client.is_dead());
        game.rest();
        assert_eq!(carried(&mut game), 0);
        assert_eq!(game.sim.count_dropped(stone), 5 * 64);

        assert!(game.client.respawn().unwrap());
        game.until("a new beginning", |game| !game.client.is_dead());
        game.rest();
        // The same way down, which a whole player lives through.
        game.hold(&[Action::MoveForward], 30);
        game.hold(&[], 30);
        let round = [
            Action::MoveForward,
            Action::MoveLeft,
            Action::MoveBack,
            Action::MoveRight,
        ];
        for turn in 0..40 {
            if game.sim.count_dropped(stone) == 0 {
                break;
            }
            game.hold(&[round[turn % 4]], 4 + 2 * (turn as u32 / 4));
        }
        game.rest();
        assert_eq!(carried(&mut game), 5 * 64);
        assert_eq!(game.sim.count_dropped(stone), 0);
        assert!(game.vitals().health >= MAX_HEALTH - 3);
        assert_eq!(game.client.corrections(), 0);
    });
}
