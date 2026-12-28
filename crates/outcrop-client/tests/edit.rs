//! A client that breaks and places blocks, a real server, and a connection between them that
//! takes its time. A second player, who predicts nothing, shows what the server thinks.

mod common;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Screen, content, expected};
use glam::{DVec3, Vec3};
use outcrop_client::{Action, ActionState, Client, ViewDistance};
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{
    ClientMsg, ClientTransport, ColumnGenerator, MoveInput, PROTOCOL_VERSION, ServerMsg,
};
use outcrop_sim::{ServerConfig, Sim, TransportKind};
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, Direction, Result, SECTION_VOLUME, SectionPos, TICK_SECONDS,
};
use outcrop_world::{Column, ColumnStage, Light};

const BOTH: [TransportKind; 2] = [TransportKind::Local, TransportKind::Serialized];
/// Steps that a message needs, one way.
const DELAYS: [u32; 3] = [0, 1, 4];

/// The highest block of the floor. The one at `x = z = 0` is in the corner of its section.
const FLOOR: i32 = 63;
const CORNER: BlockPos = BlockPos::new(0, FLOOR, 0);
/// Blocks on and under the floor, so that every section at the corner has a face that depends on
/// the block there.
const AROUND: [[i32; 3]; 5] = [
    [-1, 64, -1],
    [1, 64, 0],
    [-1, 64, 1],
    [1, 64, -1],
    [-1, 62, -1],
];

/// A floor over nothing. If it is thin, light falls through every hole.
struct Floor {
    content: Arc<Content>,
    layers: i32,
    /// Whether there is water in it, see [`POOL`].
    pool: bool,
}

/// The lowest and the highest block of the water. Its surface is in the section above the floor's.
const POOL: [BlockPos; 2] = [
    BlockPos::new(3, FLOOR - 1, 1),
    BlockPos::new(6, FLOOR + 1, 4),
];

/// Enough to dig down for a while.
const THICK: i32 = 60;

impl ColumnGenerator for Floor {
    fn generate(&self, pos: ColumnPos) -> Column {
        let stone = self.content.blocks.state("stone").unwrap();
        let mut column = Column::empty(pos);
        let origin = pos.section(0).origin();
        for z in origin.z..origin.z + 32 {
            for x in origin.x..origin.x + 32 {
                for y in FLOOR + 1 - self.layers..=FLOOR {
                    column.set(BlockPos::new(x, y, z), stone);
                }
            }
        }
        for [x, y, z] in AROUND {
            let block = BlockPos::new(x, y, z);
            if block.column() == pos {
                column.set(block, stone);
            }
        }
        let water = self.content.blocks.state("water").unwrap();
        let [low, high] = POOL;
        for y in low.y..=high.y {
            for (x, z) in (low.x..=high.x).flat_map(|x| (low.z..=high.z).map(move |z| (x, z))) {
                let block = BlockPos::new(x, y, z);
                if self.pool && block.column() == pos {
                    column.set(block, water);
                }
            }
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(2, FLOOR + 1, 2)
    }

    fn version(&self) -> u32 {
        1
    }
}

/// What is on its way, each with the step at which it arrives.
#[derive(Default)]
struct Wire {
    now: u32,
    delay: u32,
    up: VecDeque<(u32, ClientMsg)>,
    down: VecDeque<(u32, ServerMsg)>,
}

/// The client's end of the wire.
struct Delayed(Arc<Mutex<Wire>>);

impl ClientTransport for Delayed {
    fn send(&mut self, msg: ClientMsg) -> Result<()> {
        let mut wire = self.0.lock().unwrap();
        let at = wire.now + wire.delay;
        wire.up.push_back((at, msg));
        Ok(())
    }

    fn try_recv(&mut self) -> Result<Option<ServerMsg>> {
        let mut wire = self.0.lock().unwrap();
        let now = wire.now;
        let arrived = wire.down.pop_front_if(|(at, _)| *at <= now);
        Ok(arrived.map(|(_, msg)| msg))
    }
}

/// Another player, who believes what the server says and nothing else.
struct Other {
    transport: Box<dyn ClientTransport>,
    columns: HashMap<ColumnPos, Arc<Column>>,
    seq: u32,
    refused: u32,
}

impl Other {
    fn join(sim: &mut Sim) -> Self {
        let mut transport = sim.connect();
        let hello = ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            name: "other".into(),
            view_distance: 3,
        };
        transport.send(hello).unwrap();
        Self {
            transport,
            columns: HashMap::new(),
            seq: 0,
            refused: 0,
        }
    }

    fn read(&mut self) {
        while let Some(msg) = self.transport.try_recv().unwrap() {
            match msg {
                ServerMsg::ColumnLoaded(column) => {
                    self.columns.insert(column.pos, column);
                }
                ServerMsg::ColumnUnloaded(pos) => {
                    self.columns.remove(&pos);
                }
                ServerMsg::BlocksChanged { section, blocks } => {
                    let column = self.columns.get_mut(&section.column()).unwrap();
                    for (local, state) in blocks {
                        Arc::make_mut(column).set(section.block(local), state);
                    }
                }
                ServerMsg::LightChanged { section, light } => {
                    let column = self.columns.get_mut(&section.column()).unwrap();
                    Arc::make_mut(column).light[section.index_in_column().unwrap()] = light;
                }
                ServerMsg::EditResult { accepted, .. } => self.refused += u32::from(!accepted),
                _ => {}
            }
        }
    }

    fn go(&mut self, position: DVec3) {
        self.seq += 1;
        let input = MoveInput {
            seq: self.seq,
            position,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: false,
            sneaking: false,
            flying: true,
        };
        self.transport.send(ClientMsg::Move(input)).unwrap();
    }

    fn dig(&mut self, pos: BlockPos) {
        self.seq += 1;
        let seq = self.seq;
        let msg = ClientMsg::BreakBlock { seq, pos };
        self.transport.send(msg).unwrap();
    }

    fn put(&mut self, against: BlockPos, face: Direction, state: BlockState) {
        self.seq += 1;
        let msg = ClientMsg::PlaceBlock {
            seq: self.seq,
            against,
            face,
            state,
        };
        self.transport.send(msg).unwrap();
    }
}

struct Game {
    content: Arc<Content>,
    sim: Sim,
    server: Box<dyn ClientTransport>,
    wire: Arc<Mutex<Wire>>,
    client: Client,
    screen: Screen,
    other: Other,
}

impl Game {
    /// Standing on the floor near the corner, with everything around loaded.
    fn new(transport: TransportKind, delay: u32) -> Self {
        Self::on(1, transport, delay)
    }

    /// On a floor of so many layers.
    fn on(layers: i32, transport: TransportKind, delay: u32) -> Self {
        Self::beside(false, layers, transport, delay)
    }

    fn beside(pool: bool, layers: i32, transport: TransportKind, delay: u32) -> Self {
        let content = content();
        let jobs = Arc::new(JobPool::new(3).unwrap());
        let generator = Arc::new(Floor {
            content: Arc::clone(&content),
            layers,
            pool,
        });
        let mut config = ServerConfig::new(1, Arc::clone(&content), generator, Arc::clone(&jobs));
        config.transport = transport;
        let mut sim = Sim::new(config).unwrap();
        // First, so that what they do in a tick comes before what the client does.
        let other = Other::join(&mut sim);
        let server = sim.connect();
        let wire = Arc::new(Mutex::new(Wire {
            delay,
            ..Wire::default()
        }));
        let end = Box::new(Delayed(Arc::clone(&wire)));
        let view = ViewDistance::new(2);
        let client = Client::join(end, Arc::clone(&content), jobs, view).unwrap();
        let mut game = Self {
            content,
            sim,
            server,
            wire,
            client,
            screen: Screen::default(),
            other,
        };
        let started = Instant::now();
        // The server lights and sends more than the view distance, so wait for that as well.
        let mut quiet = 0;
        while quiet < 3 + 2 * delay {
            let before = (game.other.columns.len(), game.client.world.stats().columns);
            game.step(&ActionState::default());
            let after = (game.other.columns.len(), game.client.world.stats().columns);
            let done = game.client.is_loaded() && !game.sim.is_busy() && before == after;
            quiet = if done { quiet + 1 } else { 0 };
            assert!(started.elapsed() < Duration::from_secs(30), "stuck");
            std::thread::sleep(Duration::from_micros(200));
        }
        // Out of the way.
        game.other.go(DVec3::new(-2.5, 66.0, -2.5));
        game.rest();
        game
    }

    fn state(&self, name: &str) -> BlockState {
        self.content.blocks.state(name).unwrap()
    }

    /// A frame that is as long as a tick, in the order of the real game.
    fn step(&mut self, actions: &ActionState) {
        self.client.steer(actions, TICK_SECONDS);
        self.client.world.finish_meshes(&mut self.screen);
        self.client.interact(actions, TICK_SECONDS).unwrap();
        self.client.send_move().unwrap();
        let mut wire = self.wire.lock().unwrap();
        let now = wire.now;
        while let Some((_, msg)) = wire.up.pop_front_if(|(at, _)| *at <= now) {
            self.server.send(msg).unwrap();
        }
        self.sim.tick();
        let at = wire.now + wire.delay;
        while let Some(msg) = self.server.try_recv().unwrap() {
            wire.down.push_back((at, msg));
        }
        drop(wire);
        self.client.receive(&mut self.screen, None).unwrap();
        let camera = common::camera(self.client.player.eye());
        self.client.world.start_meshes(&camera);
        self.client.world.wait_for_meshes(&mut self.screen);
        self.other.read();
        self.wire.lock().unwrap().now += 1;
    }

    /// A sixtieth of a second, a third of a tick. The clocks of client and server need not agree
    /// on which frame a tick comes in: `sends` is for the client's, `ticks` for the server's.
    fn frame(&mut self, actions: &mut ActionState, sends: bool, ticks: bool) {
        const DT: f64 = 1.0 / 60.0;
        self.client.steer(actions, DT);
        self.client.interact(actions, DT).unwrap();
        actions.end_frame();
        if sends {
            self.client.send_move().unwrap();
        }
        if ticks {
            let mut wire = self.wire.lock().unwrap();
            let now = wire.now;
            while let Some((_, msg)) = wire.up.pop_front_if(|(at, _)| *at <= now) {
                self.server.send(msg).unwrap();
            }
            self.sim.tick();
            let at = wire.now + wire.delay;
            while let Some(msg) = self.server.try_recv().unwrap() {
                wire.down.push_back((at, msg));
            }
        }
        self.client.receive(&mut self.screen, None).unwrap();
        if ticks {
            self.wire.lock().unwrap().now += 1;
            self.other.read();
        }
    }

    /// One press of a button, let go within the frame.
    fn click(&mut self, action: Action) {
        let mut actions = ActionState::default();
        actions.press(action);
        actions.release(action);
        self.step(&actions);
    }

    /// Until every message has arrived and every mesh is there.
    fn rest(&mut self) {
        let delay = self.wire.lock().unwrap().delay;
        // And until no guess is left.
        for _ in 0..10 + 2 * delay {
            self.step(&ActionState::default());
        }
        while !self.client.world.is_meshed() {
            self.step(&ActionState::default());
        }
    }

    fn look_at(&mut self, at: DVec3) {
        let way = (at - self.client.player.eye()).normalize();
        let yaw = way.x.atan2(-way.z) as f32;
        self.client.player.look(yaw, way.y.asin() as f32);
    }

    /// Looks at the middle of the top of a block.
    fn look_on(&mut self, pos: BlockPos) {
        self.look_at(pos.min_corner() + DVec3::new(0.5, 0.999, 0.5));
        let hit = self.client.target().expect("within reach");
        assert_eq!((hit.pos, hit.face), (pos, Direction::Up));
    }

    fn seen(&self, pos: BlockPos) -> BlockState {
        self.client.world.block(pos).unwrap()
    }

    /// The client has given up all pretence: blocks, light and pictures are as the server says.
    fn check(&self) {
        self.check_world();
        for &pos in self.other.columns.keys() {
            if self.client.world.is_surrounded(pos) {
                (0..12).for_each(|i| self.check_mesh(pos.section(i)));
            }
        }
    }

    /// The same without the pictures.
    fn check_world(&self) {
        assert_eq!(self.client.unanswered_edits(), 0);
        assert!(self.client.world.has_shown_edits());
        let mut count = 0;
        for (&pos, theirs) in &self.other.columns {
            let Some(ours) = self.client.world.column(pos) else {
                continue;
            };
            count += 1;
            assert!(ours.sections == theirs.sections, "blocks at {pos:?}");
            // By value: a section that is dark all over may still be stored voxel by voxel.
            for (i, (ours, theirs)) in ours.light.iter().zip(&theirs.light).enumerate() {
                let same = Arc::ptr_eq(ours, theirs) || ours == theirs || {
                    let mut light = [[Light::new(0, 0); SECTION_VOLUME]; 2];
                    ours.copy_to(&mut light[0]);
                    theirs.copy_to(&mut light[1]);
                    light[0] == light[1]
                };
                assert!(same, "light in {:?}", pos.section(i));
            }
        }
        assert!(count >= 9, "only {count} columns to compare");
    }

    fn check_mesh(&self, pos: SectionPos) {
        let mesh = expected(&self.client.world, &self.content, pos);
        match self.screen.meshes.get(&pos) {
            Some(shown) => assert!(*shown == mesh, "the picture of {pos:?} is old"),
            None => assert!(mesh.is_empty(), "nothing is shown of {pos:?}"),
        }
    }
}

fn each(test: impl Fn(Game, u32)) {
    for transport in BOTH {
        for delay in DELAYS {
            test(Game::new(transport, delay), delay);
        }
    }
}

#[test]
fn an_edit_is_seen_at_once_and_the_server_agrees() {
    each(|mut game, delay| {
        let planks = game.state("planks");
        assert!(game.client.take("planks"));
        let pos = BlockPos::new(3, FLOOR, 1);
        game.look_on(pos);
        for (action, there) in [(Action::Break, BlockState::AIR), (Action::Place, planks)] {
            if action == Action::Place {
                // Against the side of the hole.
                game.look_at(DVec3::new(3.5, f64::from(FLOOR) + 0.5, 0.999));
                assert_eq!(game.client.target().unwrap().face, Direction::South);
            }
            game.click(action);
            assert_eq!(game.seen(pos), there);
            assert!(game.client.world.has_shown_edits(), "in the same frame");
            if delay > 0 {
                assert_eq!(game.client.unanswered_edits(), 1);
                assert_ne!(game.other.columns[&pos.column()].get(pos), there);
            }
            for _ in 0..3 + 2 * delay {
                game.step(&ActionState::default());
                assert_eq!(game.seen(pos), there);
            }
            game.rest();
            assert_eq!(game.other.columns[&pos.column()].get(pos), there);
            game.check();
        }
        assert_eq!(game.client.refused_edits(), 0);
    });
}

#[test]
fn what_is_placed_turns_as_the_player_looks_and_the_server_takes_it() {
    each(|mut game, _| {
        // Onto the floor in the east, against the south of one block, and high on the east of
        // another.
        for (item, at, pos, placed) in [
            (
                "planks_stairs",
                DVec3::new(4.5, 63.999, 2.5),
                BlockPos::new(4, 64, 2),
                "planks_stairs[facing=east,half=bottom]",
            ),
            (
                "torch",
                DVec3::new(1.5, 64.5, 0.999),
                BlockPos::new(1, 64, 1),
                "torch[mount=north]",
            ),
            (
                "cobble_slab",
                DVec3::new(-0.001, 64.8, 1.5),
                BlockPos::new(0, 64, 1),
                "cobble_slab[half=top]",
            ),
        ] {
            assert!(game.client.take(item));
            game.look_at(at);
            game.click(Action::Place);
            assert_eq!(game.seen(pos), game.state(placed), "{placed}");
            game.rest();
            let there = game.other.columns[&pos.column()].get(pos);
            assert_eq!(there, game.state(placed));
        }
        assert_eq!(game.client.refused_edits(), 0);
        game.check();
    });
}

/// The surface shows how deep the water is, and is in the section above the one with the edit.
#[test]
fn a_block_placed_deep_in_water_changes_the_surface_over_it() {
    for transport in BOTH {
        let mut game = Game::beside(true, 3, transport, 1);
        assert!(game.client.take("planks"));
        let pos = BlockPos::new(4, POOL[0].y, 2);
        let surface = BlockPos::new(4, POOL[1].y, 2).section();
        assert_ne!(pos.section(), surface);
        game.look_on(pos.step(Direction::Down));
        let before = game.screen.meshes[&surface].clone();
        game.click(Action::Place);
        assert_eq!(game.seen(pos), game.state("planks"));
        assert!(game.screen.meshes[&surface] != before);
        game.check_mesh(surface);
        game.rest();
        assert_eq!(game.client.refused_edits(), 0);
        game.check();
    }
}

#[test]
fn a_refused_edit_leaves_no_trace() {
    each(|mut game, delay| {
        assert!(game.client.take("bricks"));
        // The client is not told where others are, so it cannot know that somebody stands here.
        let floor = BlockPos::new(4, FLOOR, 4);
        let pos = floor.step(Direction::Up);
        game.other.go(DVec3::new(4.5, 64.0, 4.5));
        game.rest();
        game.look_on(floor);
        let before = game.client.world.column(pos.column()).unwrap().clone();
        let shown = game.screen.meshes[&floor.section()].clone();
        game.click(Action::Place);
        if delay > 0 {
            assert_eq!(game.seen(pos), game.state("bricks"));
            assert!(game.screen.meshes[&floor.section()] != shown);
        }
        game.rest();
        assert_eq!(game.client.refused_edits(), 1);
        assert_eq!(game.seen(pos), BlockState::AIR);
        let after = game.client.world.column(pos.column()).unwrap();
        assert!(after.light == before.light && after.sections == before.sections);
        assert!(game.screen.meshes[&floor.section()] == shown);
        game.check();
    });
}

#[test]
fn two_quick_edits_of_one_block_both_count() {
    each(|mut game, delay| {
        assert!(game.client.take("glass"));
        let glass = game.state("glass");
        let pos = BlockPos::new(3, FLOOR, 1);
        game.look_on(pos);
        game.click(Action::Break);
        assert_eq!(game.seen(pos), BlockState::AIR);
        game.look_at(DVec3::new(3.5, f64::from(FLOOR) + 0.5, 0.999));
        game.click(Action::Place);
        // The answer to the first must not bring the hole back.
        for _ in 0..4 + 2 * delay {
            assert_eq!(game.seen(pos), glass);
            game.step(&ActionState::default());
        }
        game.rest();
        assert_eq!(game.other.columns[&pos.column()].get(pos), glass);
        assert_eq!(game.client.refused_edits(), 0);
        game.check();
    });
}

#[test]
fn an_edit_in_the_corner_of_a_section_remeshes_all_it_touches() {
    each(|mut game, _| {
        let sections: Vec<_> = (0..8)
            .map(|i| SectionPos::new(-(i & 1), 1 + (i >> 1 & 1), -(i >> 2)))
            .collect();
        let before: Vec<_> = (sections.iter())
            .map(|pos| game.screen.meshes[pos].clone())
            .collect();
        game.look_on(CORNER);
        game.screen.uploads.clear();
        game.click(Action::Break);
        for (pos, before) in sections.iter().zip(&before) {
            assert!(game.screen.uploads.contains(pos), "{pos:?}");
            assert!(game.screen.meshes[pos] != *before, "{pos:?} looks the same");
            game.check_mesh(*pos);
        }
        game.rest();
        game.check();
    });
}

/// Somebody else is quicker, and the news of that arrives while the client waits for its answer.
#[test]
fn what_others_do_to_a_block_in_the_meantime_is_neither_lost_nor_repeated() {
    each(|mut game, delay| {
        let (stone, glass) = (game.state("stone"), game.state("glass"));
        let bedrock = game.state("bedrock");
        // Accepted: the client breaks what has become glass. Refused: it has become bedrock,
        // which nobody breaks, and that is what has to be there in the end, not the stone.
        for (pos, instead, left) in [
            (BlockPos::new(3, FLOOR, 1), glass, BlockState::AIR),
            (BlockPos::new(1, FLOOR, 3), bedrock, bedrock),
        ] {
            game.other.go(DVec3::new(3.5, 66.0, 3.5));
            game.rest();
            assert_eq!(game.seen(pos), stone);
            game.look_on(pos);
            game.other.dig(pos);
            // Against the floor next to it.
            game.other
                .put(pos.step(Direction::East), Direction::West, instead);
            let refused = game.client.refused_edits();
            game.click(Action::Break);
            for _ in 0..2 * delay {
                assert_eq!(game.seen(pos), BlockState::AIR, "the edit flickers");
                game.step(&ActionState::default());
            }
            game.rest();
            assert_eq!(game.seen(pos), left);
            let refused = game.client.refused_edits() - refused;
            assert_eq!(
                (refused, game.other.refused),
                (u32::from(left == bedrock), 0)
            );
            game.check();
        }
    });
}

#[test]
fn a_column_that_comes_again_does_not_undo_an_edit() {
    each(|mut game, delay| {
        let pos = BlockPos::new(3, FLOOR, 1);
        let column = Arc::clone(&game.other.columns[&pos.column()]);
        game.look_on(pos);
        game.click(Action::Break);
        if delay == 0 {
            return;
        }
        let again = (0, ServerMsg::ColumnLoaded(column));
        game.wire.lock().unwrap().down.push_front(again);
        for _ in 0..2 + 2 * delay {
            game.step(&ActionState::default());
            assert_eq!(game.seen(pos), BlockState::AIR);
        }
        game.rest();
        game.check();
    });
}

#[test]
fn nobody_builds_into_themselves() {
    each(|mut game, _| {
        assert!(game.client.take("stone"));
        let feet = BlockPos::containing(game.client.player.position);
        let under = feet.step(Direction::Down);
        game.look_on(under);
        game.click(Action::Place);
        assert_eq!(game.client.unanswered_edits(), 0);
        assert_eq!(game.seen(feet), BlockState::AIR);
        // From the air there is room.
        game.client.player.set_flying(true);
        let above = game.client.player.position + DVec3::Y * 1.01;
        game.client.player.teleport(above);
        game.click(Action::Place);
        assert_eq!(game.seen(feet), game.state("stone"));
        game.rest();
        assert_eq!(game.client.refused_edits(), 0);
        game.check();
    });
}

/// Both players do whatever they like to the same few blocks, in one place after the other. Each
/// time both see the same in the end. Later edits would hide what went wrong with earlier ones,
/// so there are only a few in each place.
#[test]
fn random_edits_of_two_players_end_in_one_world() {
    // A fixed sequence of random numbers (xorshift).
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = move |end: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) % end
    };
    // In solid rock, light only comes through the holes, so that it matters which are refused.
    let games = BOTH
        .into_iter()
        .flat_map(|t| DELAYS.map(|delay| (t, delay)));
    for ((transport, delay), layers) in games.flat_map(|game| [(game, 1), (game, THICK)]) {
        let mut game = Game::on(layers, transport, delay);
        let names = ["stone", "glass", "ice", "leaves", "bedrock"];
        game.client.player.set_flying(true);
        let (mut most, mut refused) = (0, 0);
        for spot in 0..32 {
            let middle = BlockPos::new(spot % 8 * 6 - 21, FLOOR, spot / 8 * 9 - 13);
            let above = middle.min_corner() + DVec3::new(0.5, 3.0, 0.5);
            game.client.player.teleport(above);
            game.other.go(above);
            game.client.player.look(0.0, -1.5);
            let place = |random: &mut dyn FnMut(u64) -> u64| {
                let [x, z] = [0; 2].map(|_| random(3) as i32 - 1);
                BlockPos::new(middle.x + x, FLOOR + 1 - random(4) as i32, middle.z + z)
            };
            let before = game.client.refused_edits();
            for _ in 0..2 + random(8) {
                // Often on in the same direction, and often both at the same block.
                if random(3) == 0 {
                    game.look_at(place(&mut random).min_corner() + 0.5);
                }
                let pos = match game.client.target() {
                    Some(hit) if random(2) == 0 => hit.pos,
                    _ => place(&mut random),
                };
                match random(4) {
                    0 => {}
                    1 => game.other.dig(pos),
                    // Something else in place of what is there.
                    _ => {
                        let state = game.state(names[random(5) as usize]);
                        let side = Direction::ALL[random(6) as usize];
                        game.other.dig(pos);
                        game.other.put(pos.step(side), side.opposite(), state);
                    }
                }
                assert!(game.client.take(names[random(4) as usize]));
                match random(5) {
                    0 => game.step(&ActionState::default()),
                    1 => game.click(Action::Place),
                    _ => game.click(Action::Break),
                }
                most = most.max(game.client.unanswered_edits());
            }
            game.rest();
            game.check_world();
            refused += game.client.refused_edits() - before;
        }
        // Or this would have shown nothing.
        assert!(delay == 0 || (most > 1 && refused > 5), "{most} {refused}");
        game.check();
    }
}

/// A hole that is refused has let in light that the next one was guessed by. The server finds
/// that nothing has changed there, so it says nothing about it.
#[test]
fn light_that_came_through_a_refused_hole_goes_out() {
    each(|mut game, _| {
        let top = BlockPos::new(-1, FLOOR + 1, -1);
        game.client.player.set_flying(true);
        game.client.player.teleport(DVec3::new(-0.5, 66.0, -0.5));
        game.look_on(top);
        game.click(Action::Break);
        game.rest();
        let upper = top.step(Direction::Down);
        let lower = upper.step(Direction::Down);
        let bedrock = game.state("bedrock");
        game.look_on(upper);
        game.other.dig(upper);
        (game.other).put(upper.step(Direction::East), Direction::West, bedrock);
        game.click(Action::Break);
        if game.client.target().is_some_and(|hit| hit.pos != lower) {
            // Without a delay the client knows by now, and does not see the lower one.
            return;
        }
        game.click(Action::Break);
        game.rest();
        assert_eq!(game.client.refused_edits(), 1);
        assert_eq!(game.seen(lower), BlockState::AIR);
        game.check();
    });
}

/// Every way in which frames, ticks of the client and ticks of the server can fall together, in
/// both transports.
fn on_foot(test: impl Fn(Game, &dyn Fn(u32) -> (bool, bool), u32)) {
    for transport in BOTH {
        for delay in DELAYS {
            for (client, server) in (0..9).map(|i| (i / 3, i % 3)) {
                let mut game = Game::on(THICK, transport, delay);
                game.client.player.set_flying(false);
                game.rest();
                let clocks = |frame| (frame % 3 == client, frame % 3 == server);
                test(game, &clocks, client + 3 * server);
            }
        }
    }
}

/// Steps into gaps that were opened in the same tick, and blocks where the player has just been.
#[test]
fn who_digs_and_builds_on_foot_is_never_put_back() {
    on_foot(|mut game, clocks, _| {
        use Action::{Break, Jump, MoveForward, Place};
        assert!(game.client.take("stone"));
        let mut frame = 0;
        let mut hold = |game: &mut Game, held: &[Action], pitches: [f32; 2], frames: u32| {
            let from = game.client.player.position;
            let mut actions = ActionState::default();
            held.iter().for_each(|action| actions.press(*action));
            for _ in 0..frames {
                // From one to the other in turn, to clear the way for head and feet.
                game.client.player.look(0.0, pitches[frame as usize % 2]);
                let (sends, ticks) = clocks(frame);
                game.frame(&mut actions, sends, ticks);
                frame += 1;
            }
            game.client.player.position - from
        };
        let down = [-1.55; 2];
        let up = hold(&mut game, &[Jump, Place], down, 180).y;
        assert!(up > 2.5, "built up by {up}");
        let dug = hold(&mut game, &[Break], down, 240).y;
        assert!(dug < -6.0, "dug down by {dug}");
        let along = hold(&mut game, &[Break, MoveForward], [0.0, -0.8], 180).z;
        assert!(along < -3.0, "dug along by {along}");
        // Into the wall ahead, which is where they walk to.
        hold(&mut game, &[Place, MoveForward], [-0.4, -0.8], 60);
        game.rest();
        let client = &game.client;
        assert_eq!((client.corrections(), client.refused_edits()), (0, 0));
        game.check();
    });
}

/// Several blocks per step, so that the player clicks from a place that no move tells.
#[test]
fn clicks_in_a_fast_fall_count() {
    on_foot(|mut game, clocks, seed| {
        assert!(game.client.take("planks"));
        game.client.player.set_flying(true);
        let height = 110.0 + f64::from(seed) * 0.7;
        game.client.player.teleport(DVec3::new(2.5, height, 2.5));
        game.rest();
        game.client.player.set_flying(false);
        game.client.player.look(0.0, -1.55);
        let mut actions = ActionState::default();
        let (mut fastest, mut clicks, mut frame) = (0.0_f64, 0, 0);
        // Not much longer than the fall, or the clicks would be more than the server takes.
        while clicks < 20 {
            assert!(frame < 600, "only {clicks} clicks");
            // A new click whenever something is in reach.
            if game.client.target().is_some() {
                let action = [Action::Break, Action::Place][frame as usize % 2];
                actions.press(action);
                actions.release(action);
                clicks += 1;
                fastest = fastest.max(-game.client.player.velocity.y);
            }
            let (sends, ticks) = clocks(frame);
            game.frame(&mut actions, sends, ticks);
            frame += 1;
        }
        assert!(fastest > 25.0, "{fastest}");
        game.rest();
        let client = &game.client;
        assert_eq!((client.corrections(), client.refused_edits()), (0, 0));
        game.check();
    });
}

#[test]
fn whatever_one_player_does_on_foot_is_believed() {
    on_foot(|mut game, clocks, seed| {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(u64::from(seed) + 1);
        let mut random = |end: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) % end
        };
        assert!(game.client.take("glass"));
        let mut actions = ActionState::default();
        for frame in 0..400 {
            if frame % 8 == 0 {
                actions = ActionState::default();
                for (action, chance) in [
                    (Action::MoveForward, 70),
                    (Action::Jump, 40),
                    (Action::Sprint, 30),
                    (Action::Sneak, 10),
                    (Action::Break, 60),
                    (Action::Place, 50),
                ] {
                    if random(100) < chance {
                        actions.press(action);
                    }
                }
                let yaw = random(628) as f32 / 100.0;
                game.client
                    .player
                    .look(yaw, random(180) as f32 / 100.0 - 1.5);
            }
            let (sends, ticks) = clocks(frame);
            game.frame(&mut actions, sends, ticks);
        }
        game.rest();
        let client = &game.client;
        assert_eq!((client.corrections(), client.refused_edits()), (0, 0));
        game.check();
    });
}
