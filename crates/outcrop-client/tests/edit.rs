//! A client that breaks and places blocks, a real server, and a connection between them that
//! takes its time. A second player, who predicts nothing, shows what the server thinks.

mod common;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Screen, content, expected};
use glam::{DVec3, Vec3};
use outcrop_client::{Action, ActionState, Client, ViewDistance};
use outcrop_content::{Content, Corner, Shape};
use outcrop_jobs::JobPool;
use outcrop_mesh::{Neighbourhood, Scratch, SectionMesh, mesh_section};
use outcrop_physics::outline_of;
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
    hollow: Hollow,
}

/// What else there is in the floor.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hollow {
    None,
    /// Filled with water, see [`POOL`].
    Pool,
    /// Closed on all sides, see [`CAVE`], and where players begin.
    Cave,
}

/// The lowest and the highest block of the room.
const CAVE: [BlockPos; 2] = [BlockPos::new(8, 40, 8), BlockPos::new(13, 43, 13)];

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
        let ([low, high], inside) = match self.hollow {
            Hollow::Cave => (CAVE, BlockState::AIR),
            _ => (POOL, water),
        };
        for y in low.y..=high.y {
            for (x, z) in (low.x..=high.x).flat_map(|x| (low.z..=high.z).map(move |z| (x, z))) {
                let block = BlockPos::new(x, y, z);
                if self.hollow != Hollow::None && block.column() == pos {
                    column.set(block, inside);
                }
            }
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        match self.hollow {
            Hollow::Cave => CAVE[0].step(Direction::South).step(Direction::East),
            _ => BlockPos::new(2, FLOOR + 1, 2),
        }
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
    /// Steps that light takes longer than all else, as if the client had no time left to read it.
    /// What comes after it waits.
    light_delay: u32,
    up: VecDeque<(u32, ClientMsg)>,
    down: VecDeque<(u32, ServerMsg)>,
}

impl Wire {
    /// What the server sends in this step.
    fn send_down(&mut self, msg: ServerMsg) {
        let is_light = matches!(msg, ServerMsg::LightChanged { .. });
        let late = if is_light { self.light_delay } else { 0 };
        self.down.push_back((self.now + self.delay + late, msg));
    }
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
        Self::with(Hollow::None, layers, transport, delay)
    }

    fn with(hollow: Hollow, layers: i32, transport: TransportKind, delay: u32) -> Self {
        let content = content();
        let jobs = Arc::new(JobPool::new(3).unwrap());
        let generator = Arc::new(Floor {
            content: Arc::clone(&content),
            layers,
            hollow,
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
        while let Some(msg) = self.server.try_recv().unwrap() {
            wire.send_down(msg);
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
            while let Some(msg) = self.server.try_recv().unwrap() {
                wire.send_down(msg);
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
        let mut game = Game::with(Hollow::Pool, 3, transport, 1);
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

/// Grass and water give way. Whichever side of the grass was clicked, what comes in its place
/// stands on the ground.
#[test]
fn what_gives_way_is_replaced() {
    for transport in BOTH {
        let mut game = Game::with(Hollow::Pool, 3, transport, 1);
        let floor = BlockPos::new(1, FLOOR, 3);
        let tuft = floor.step(Direction::Up);
        // Within reach.
        game.other.go(DVec3::new(-0.5, 65.0, 3.5));
        let grass = game.state("grass_tuft");
        for (item, placed) in [
            ("log", "log[axis=y]"),
            ("torch", "torch[mount=floor]"),
            ("planks_slab", "planks_slab[half=bottom]"),
            ("emberbell", "emberbell"),
        ] {
            game.other.put(floor, Direction::Up, grass);
            game.rest();
            assert!(game.client.take(item));
            game.look_at(tuft.min_corner() + DVec3::new(0.8, 0.7, 0.5));
            let hit = game.client.target().unwrap();
            assert_eq!(hit.pos, tuft);
            game.click(Action::Place);
            assert_eq!(game.seen(tuft), game.state(placed));
            game.rest();
            assert_eq!(
                game.other.columns[&tuft.column()].get(tuft),
                game.state(placed)
            );
            game.other.dig(tuft);
            game.rest();
        }
        // On the bottom of the pool, through the water.
        let pos = BlockPos::new(4, POOL[0].y, 2);
        game.look_on(pos.step(Direction::Down));
        assert!(game.client.take("torch"));
        game.click(Action::Place);
        assert_eq!(game.seen(pos), game.state("torch[mount=floor]"));
        game.rest();
        assert_eq!(game.client.refused_edits(), 0);
        game.check();
    }
}

/// Only what a block fills is in the way of a look.
#[test]
fn a_look_goes_past_a_slab_stairs_and_a_torch() {
    let mut game = Game::new(TransportKind::Local, 0);
    game.client.player.set_flying(true);
    // Level with the middle of the upper half of what stands on the floor.
    game.client
        .player
        .teleport(DVec3::new(4.5, 64.75 - 1.62, 4.5));
    let floor = BlockPos::new(4, FLOOR, 2);
    let pos = floor.step(Direction::Up);
    let behind = BlockPos::new(4, FLOOR + 1, 0);
    game.other.go(DVec3::new(6.5, 65.0, 2.5));
    let bricks = game.state("bricks");
    game.other
        .put(behind.step(Direction::Down), Direction::Up, bricks);
    for (name, height, at, face) in [
        ("cobble_slab[half=bottom]", 0.75, behind, Direction::South),
        ("cobble_slab[half=top]", 0.75, pos, Direction::South),
        // The step at the back, and nothing if it is at the front of the lower half.
        (
            "cobble_stairs[facing=north,half=bottom]",
            0.75,
            pos,
            Direction::South,
        ),
        (
            "cobble_stairs[facing=south,half=top]",
            0.75,
            pos,
            Direction::South,
        ),
        ("torch[mount=floor]", 0.9, behind, Direction::South),
        ("torch[mount=floor]", 0.5, pos, Direction::South),
        ("emberbell", 0.9, behind, Direction::South),
        ("emberbell", 0.5, pos, Direction::South),
    ] {
        let state = game.state(name);
        game.other.put(floor, Direction::Up, state);
        game.rest();
        assert_eq!(game.seen(pos), state);
        game.client.player.position.y = 64.0 + height - 1.62;
        game.client.player.look(0.0, 0.0);
        let hit = game.client.target().unwrap();
        assert_eq!((hit.pos, hit.face), (at, face), "{name} at {height}");
        if name.contains("facing=north") {
            // Half a block further back than the front of the lower half.
            assert!((hit.distance - 2.0).abs() < 1e-6, "{}", hit.distance);
        }
        game.other.dig(pos);
        game.rest();
    }
}

/// What is drawn of a torch or a plant is inside the box that a look hits. Plants may be higher:
/// their planes are, but most of what is painted on them is not.
#[test]
fn the_outline_of_what_has_no_box_goes_around_what_is_drawn() {
    let game = Game::new(TransportKind::Local, 0);
    let blocks = &game.content.blocks;
    let mut seen = 0;
    for state in (0..blocks.len()).map(|i| BlockState(i as u16)) {
        let props = blocks.props(state);
        if !matches!(props.shape, Shape::Torch | Shape::Cross) {
            continue;
        }
        seen += 1;
        let mut column = Column::empty(ColumnPos::new(0, 0));
        let pos = BlockPos::new(3, 70, 4);
        column.set(pos, state);
        let around = Neighbourhood::gather(pos.section(), |at| {
            let i = at.index_in_column()?;
            Some((
                Arc::clone(&column.sections[i]),
                Arc::clone(&column.light[i]),
            ))
        });
        let mut mesh = SectionMesh::default();
        mesh_section(&around, blocks, &mut Scratch::default(), &mut mesh);
        let quads = [&mesh.models, &mesh.blended];
        let corners = quads
            .into_iter()
            .flatten()
            .flat_map(|quad| quad.fields().corners);
        let low = pos.min_corner() - pos.section().origin().min_corner();
        let part = outline_of(props);
        let (mut min, mut max) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
        for corner in corners {
            let at = DVec3::from(corner.at.map(|c| f64::from(c) / 16.0)) - low;
            (min, max) = (min.min(at), max.max(at));
        }
        if props.shape == Shape::Cross {
            assert!(max.y >= part.max.y);
            max.y = part.max.y;
        }
        assert_eq!((min, max), (part.min, part.max), "{}", blocks.name(state));
    }
    assert!(seen >= 7);
}

/// Where a torch is placed or broken it gets light or dark once, and never back and forth, while
/// the client guesses and the server answers. By day, by night and in a cave: the light of blocks
/// knows no time of day.
#[test]
fn the_light_of_a_torch_only_goes_one_way() {
    for (hollow, transport) in [Hollow::None, Hollow::Cave]
        .into_iter()
        .flat_map(|hollow| BOTH.map(|transport| (hollow, transport)))
    {
        for delay in DELAYS {
            let mut game = Game::with(hollow, THICK, transport, delay);
            let feet = BlockPos::containing(game.client.player.position);
            let floor = BlockPos::new(feet.x + 2, feet.y - 1, feet.z + 1);
            let pos = floor.step(Direction::Up);
            let near = || {
                let range = |c: i32| c - 15..=c + 15;
                range(pos.y).flat_map(move |y| {
                    range(pos.z)
                        .flat_map(move |z| range(pos.x).map(move |x| BlockPos::new(x, y, z)))
                })
            };
            let light = |game: &Game| -> Vec<u8> {
                let world = &game.client.world;
                near()
                    .map(|pos| world.light(pos).unwrap().block())
                    .collect()
            };
            assert!(game.client.take("torch"));
            for action in [Action::Place, Action::Break] {
                let at = pos.min_corner() + DVec3::new(0.5, 0.3, 0.5);
                match action {
                    Action::Place => game.look_on(floor),
                    _ => game.look_at(at),
                }
                let mut frames = vec![light(&game)];
                game.click(action);
                frames.push(light(&game));
                for _ in 0..12 + 2 * delay {
                    game.step(&ActionState::default());
                    frames.push(light(&game));
                }
                let bright = frames.last().unwrap().iter().filter(|l| **l > 0).count();
                assert_eq!(bright > 50, action == Action::Place, "{bright}");
                for (i, pair) in frames.windows(2).enumerate() {
                    let one_way = pair[0].iter().zip(&pair[1]).all(|(a, b)| match action {
                        Action::Place => a <= b,
                        _ => a >= b,
                    });
                    assert!(one_way, "{hollow:?}, delay {delay}, {action:?}, frame {i}");
                }
                game.rest();
                game.check();
            }
            assert_eq!(game.client.refused_edits(), 0);
        }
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
    random_edits(&["stone", "glass", "ice", "leaves", "bedrock"]);
}

/// Most of them next to stairs, which join and let go with every one that counts, and have to
/// take that back with every one that does not.
#[test]
fn random_edits_of_stairs_end_in_one_world() {
    random_edits(&[
        "planks_stairs",
        "cobble_stairs[facing=east]",
        "planks_stairs[facing=south,half=top]",
        "cobble_stairs[half=top,corner=inner_left]",
        "bedrock",
    ]);
}

/// The client places all but the last of these.
fn random_edits(names: &[&str; 5]) {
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
                let item = names[random(4) as usize].split('[').next().unwrap();
                assert!(game.client.take(item));
                match random(5) {
                    0 => game.step(&ActionState::default()),
                    1 => game.click(Action::Place),
                    _ => game.click(Action::Break),
                }
                // Whatever is open, refused or done by the other one: no stairs are ever wrong.
                for y in FLOOR - 4..=FLOOR + 3 {
                    check_corners(&game, BlockPos::new(middle.x, y, middle.z));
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

/// What the world does by itself while the client edits the same place.
struct Race {
    action: Action,
    /// The block that the client clicks on.
    on: BlockPos,
    /// What is set on the server to begin with, after which things take their course.
    begin: Vec<(BlockPos, BlockState)>,
    /// All places that something may happen to.
    places: Vec<BlockPos>,
}

impl Race {
    /// Clicks once in each step from the beginning to when all is over, so that the edit gets to
    /// the server before, in and after every tick that matters. Each time client and server have
    /// to agree in the end. Calls `check` with the blocks at the places, and returns how many
    /// edits were made and how many of them refused.
    fn run(&self, game: &mut Game, check: impl Fn(&[BlockState])) -> (u32, u32) {
        let (mut made, refused) = (0, game.client.refused_edits());
        let before: Vec<_> = self.places.iter().map(|&pos| game.seen(pos)).collect();
        for step in 0..18 {
            for &(pos, state) in &self.begin {
                game.sim.set_block(pos, state).unwrap();
            }
            for _ in 0..step {
                game.step(&ActionState::default());
            }
            // Once the client knows what is there it may not get to click on this any more.
            if game.client.target().is_some_and(|hit| hit.pos == self.on) {
                game.click(self.action);
                made += 1;
            }
            for _ in 0..30 {
                game.step(&ActionState::default());
            }
            game.rest();
            game.check_world();
            let now = (self.places.iter()).map(|&pos| {
                game.check_mesh(pos.section());
                game.seen(pos)
            });
            check(&now.collect::<Vec<_>>());
            for (&pos, &state) in self.places.iter().zip(&before) {
                game.sim.set_block(pos, state).unwrap();
            }
            game.rest();
        }
        game.check();
        (made, game.client.refused_edits() - refused)
    }
}

/// Whoever comes first gets the place. If it is the sand, nothing is left of the edit, and if not
/// the sand lands on top.
#[test]
fn a_block_placed_where_sand_lands_is_there_or_leaves_no_trace() {
    each(|mut game, delay| {
        let floor = BlockPos::new(4, FLOOR, 4);
        let pos = floor.step(Direction::Up);
        let above = pos.step(Direction::Up);
        let (sand, bricks) = (game.state("sand"), game.state("bricks"));
        assert!(game.client.take("bricks"));
        game.look_on(floor);
        let high = BlockPos::new(pos.x, pos.y + 3, pos.z);
        let race = Race {
            action: Action::Place,
            on: floor,
            begin: vec![(high, sand)],
            places: vec![pos, above, high],
        };
        let (made, refused) = race.run(&mut game, |now| {
            let air = BlockState::AIR;
            assert!([[sand, air, air], [bricks, sand, air]].contains(&[now[0], now[1], now[2]]));
        });
        assert!(made > refused + 3, "{made} {refused}");
        // Without a delay the client sees the sand in time.
        assert_eq!(refused > 0, delay > 0, "{refused}");
    });
}

/// A trench in the floor that water runs along, with a plant in it.
#[test]
fn an_edit_where_water_flows_is_done_or_leaves_no_trace() {
    each(|mut game, delay| {
        let trench: Vec<_> = (2..7).map(|x| BlockPos::new(x, FLOOR, 4)).collect();
        for &pos in &trench {
            game.sim.set_block(pos, BlockState::AIR).unwrap();
        }
        // It would run out below a thin floor.
        for &pos in &trench {
            let stone = game.state("stone");
            let below = pos.step(Direction::Down);
            game.sim.set_block(below, stone).unwrap();
        }
        let (water, bricks) = (game.state("water"), game.state("bricks"));
        let level = |i| game.state(&format!("water[level={i}]"));
        let levels: Vec<_> = (0..5).map(level).collect();
        let middle = trench[2];
        game.client.player.set_flying(true);
        let over = middle.min_corner() + DVec3::new(0.5, 2.0, 0.5);
        game.client.player.teleport(over);
        game.rest();
        assert!(game.client.take("bricks"));

        // A block is put where the water comes to: it takes the place of that too.
        game.look_on(middle.step(Direction::Down));
        let race = Race {
            action: Action::Place,
            on: middle.step(Direction::Down),
            begin: vec![(trench[0], water)],
            places: trench.clone(),
        };
        let (made, refused) = race.run(&mut game, |now| {
            assert_eq!(now[..3], [levels[0], levels[1], bricks]);
            assert_eq!(now[3..], [BlockState::AIR; 2]);
        });
        assert_eq!((made, refused), (18, 0));

        // A plant is picked that the water washes away: then there is nothing left to pick.
        let tuft = game.state("grass_tuft");
        game.sim.set_block(middle, tuft).unwrap();
        game.rest();
        game.look_at(middle.min_corner() + DVec3::new(0.5, 0.4, 0.5));
        assert_eq!(game.client.target().unwrap().pos, middle);
        let race = Race {
            action: Action::Break,
            on: middle,
            ..race
        };
        let (made, refused) = race.run(&mut game, |now| assert_eq!(now, levels));
        assert!(made > refused + 3, "{made} {refused}");
        assert_eq!(refused > 0, delay > 0, "{refused}");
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

/// Where the player places stairs, for both halves of a block, and what they click on for that.
/// They fly over it, or under it.
struct Spot {
    half: &'static str,
    pos: BlockPos,
    against: BlockPos,
    stand: DVec3,
    pitch: f32,
}

const SPOTS: [Spot; 2] = [
    Spot {
        half: "bottom",
        pos: BlockPos::new(5, FLOOR + 1, 4),
        against: BlockPos::new(5, FLOOR, 4),
        stand: DVec3::new(5.5, FLOOR as f64 + 2.2, 4.5),
        pitch: -1.55,
    },
    Spot {
        half: "top",
        pos: BlockPos::new(5, FLOOR + 3, 4),
        against: BlockPos::new(5, FLOOR + 4, 4),
        stand: DVec3::new(5.5, FLOOR as f64 + 1.1, 4.5),
        pitch: 1.55,
    },
];

/// The place and all that are up to two blocks away on the same level.
fn level_around(pos: BlockPos) -> impl Iterator<Item = BlockPos> {
    let side = move |x| (-2..=2).map(move |z| BlockPos::new(pos.x + x, pos.y, pos.z + z));
    (-2..=2).flat_map(side)
}

/// Checks that all stairs that are seen around a place are as those beside them make them.
#[track_caller]
fn check_corners(game: &Game, pos: BlockPos) {
    let get = |pos| Some(game.seen(pos));
    for pos in level_around(pos) {
        let there = game.seen(pos);
        let joined = game.content.blocks.joined(there, pos, get);
        assert_eq!(joined, Some(there), "{pos:?}");
    }
}

fn yaw(facing: Direction) -> f32 {
    let (x, _, z) = facing.offset();
    (x as f32).atan2(-z as f32)
}

impl Spot {
    fn go(&self, game: &mut Game) {
        let stone = game.state("stone");
        game.sim.set_block(self.against, stone).unwrap();
        game.client.player.set_flying(true);
        game.client.player.teleport(self.stand);
        game.rest();
    }

    /// All that can be changed by an edit here, and what is next to that.
    fn places(&self) -> impl Iterator<Item = BlockPos> + use<> {
        level_around(self.pos)
    }

    fn seen(&self, game: &Game) -> Vec<BlockState> {
        self.places().map(|pos| game.seen(pos)).collect()
    }

    /// What there will be once this block is that, with all stairs as the rule has them.
    fn after(&self, game: &Game, pos: BlockPos, state: BlockState) -> Vec<BlockState> {
        let get = |at| {
            let there = if at == pos { state } else { game.seen(at) };
            Some(there)
        };
        let blocks = &game.content.blocks;
        (self.places())
            .map(|at| blocks.joined(get(at).unwrap(), at, get).unwrap())
            .collect()
    }

    /// Stairs of this half, facing that way.
    fn stairs(&self, game: &Game, block: &str, facing: Direction) -> BlockState {
        let half = self.half;
        let facing = format!("{facing:?}").to_lowercase();
        game.state(&format!("{block}[facing={facing},half={half}]"))
    }

    #[track_caller]
    fn check_corners(&self, game: &Game) {
        check_corners(game, self.pos);
    }

    /// Steps until all is over. What is seen stays as it is.
    #[track_caller]
    fn stays(&self, game: &mut Game, delay: u32, seen: &[BlockState]) {
        for _ in 0..4 + 2 * delay {
            assert_eq!(self.seen(game), seen);
            game.step(&ActionState::default());
        }
        game.rest();
        assert_eq!(self.seen(game), seen);
        game.check_world();
        self.places().for_each(|pos| game.check_mesh(pos.section()));
    }
}

/// Stairs beside those that are placed, by where they are and which way they rise, for some that
/// rise to the north.
const BESIDE: [&[(Direction, Direction)]; 8] = [
    &[(Direction::North, Direction::West)],
    &[(Direction::North, Direction::East)],
    &[(Direction::South, Direction::West)],
    &[(Direction::South, Direction::East)],
    // Those that are placed bend the ones next to them.
    &[(Direction::West, Direction::East)],
    &[
        (Direction::East, Direction::East),
        (Direction::West, Direction::West),
    ],
    &[
        (Direction::West, Direction::North),
        (Direction::North, Direction::West),
    ],
    &[
        (Direction::East, Direction::North),
        (Direction::North, Direction::West),
        (Direction::South, Direction::East),
    ],
];

/// In the very frame of the click all of them have the shape that they keep.
#[test]
fn stairs_join_and_let_go_in_the_frame_of_the_edit() {
    each(|mut game, delay| {
        assert!(game.client.take("planks_stairs"));
        for spot in &SPOTS {
            spot.go(&mut game);
            let mut bent = 0;
            for beside in BESIDE {
                for &(side, facing) in beside {
                    let state = spot.stairs(&game, "cobble_stairs", facing);
                    game.sim.set_block(spot.pos.step(side), state).unwrap();
                }
                game.rest();
                let before = spot.seen(&game);

                game.client.player.look(yaw(Direction::North), spot.pitch);
                assert_eq!(game.client.target().unwrap().pos, spot.against);
                let placed = spot.stairs(&game, "planks_stairs", Direction::North);
                let after = spot.after(&game, spot.pos, placed);
                game.click(Action::Place);
                assert!(game.client.world.has_shown_edits());
                assert!(delay == 0 || game.client.unanswered_edits() == 1);
                let others = before.iter().zip(&after).filter(|(a, b)| a != b).count() - 1;
                bent += others;
                spot.stays(&mut game, delay, &after);

                assert_eq!(game.client.target().unwrap().pos, spot.pos);
                game.click(Action::Break);
                spot.stays(&mut game, delay, &before);
                for &(side, _) in beside {
                    game.sim
                        .set_block(spot.pos.step(side), BlockState::AIR)
                        .unwrap();
                }
            }
            // Or only the placed ones have been looked at.
            assert!(bent >= 3, "{bent}");
        }
        assert_eq!(game.client.refused_edits(), 0);
        game.rest();
        game.check();
    });
}

/// The next edits come before the answer to the first, and build on what it did.
#[test]
fn quick_edits_of_stairs_all_count() {
    each(|mut game, delay| {
        assert!(game.client.take("planks_stairs"));
        for spot in &SPOTS {
            spot.go(&mut game);
            for (side, facing) in BESIDE[..4].iter().map(|beside| beside[0]) {
                let state = spot.stairs(&game, "cobble_stairs", facing);
                game.sim.set_block(spot.pos.step(side), state).unwrap();
                game.rest();
                let bare = spot.seen(&game);
                for towards in [Direction::North, Direction::East, Direction::South] {
                    game.client.player.look(yaw(towards), spot.pitch);
                    let placed = spot.stairs(&game, "planks_stairs", towards);
                    let after = spot.after(&game, spot.pos, placed);
                    game.click(Action::Place);
                    assert_eq!(spot.seen(&game), after);
                    game.click(Action::Break);
                    assert_eq!(spot.seen(&game), bare);
                }
                game.client.player.look(yaw(Direction::North), spot.pitch);
                let placed = spot.stairs(&game, "planks_stairs", Direction::North);
                let after = spot.after(&game, spot.pos, placed);
                game.click(Action::Place);
                spot.stays(&mut game, delay, &after);
                game.click(Action::Break);
                spot.stays(&mut game, delay, &bare);
                let pos = spot.pos.step(side);
                game.sim.set_block(pos, BlockState::AIR).unwrap();
            }
        }
        assert_eq!(game.client.refused_edits(), 0);
        game.rest();
        game.check();
    });
}

/// Somebody stands there whom the client does not know of. The stairs next to the place are as
/// they were, with their light and their picture, and none has joined what never came.
#[test]
fn refused_stairs_leave_no_trace_on_those_beside() {
    each(|mut game, delay| {
        assert!(game.client.take("planks_stairs"));
        for spot in &SPOTS {
            spot.go(&mut game);
            // Two that the new one bends, in both ways.
            for (side, facing) in [
                (Direction::West, Direction::East),
                (Direction::East, Direction::East),
            ] {
                let state = spot.stairs(&game, "cobble_stairs", facing);
                game.sim.set_block(spot.pos.step(side), state).unwrap();
            }
            let inside = spot.pos.min_corner() + DVec3::new(0.5, 0.1, 0.5);
            game.other.go(inside);
            game.rest();
            let before = spot.seen(&game);
            let column = game.client.world.column(spot.pos.column()).unwrap().clone();
            let shown = game.screen.meshes[&spot.pos.section()].clone();
            let refused = game.client.refused_edits();

            game.client.player.look(yaw(Direction::North), spot.pitch);
            game.click(Action::Place);
            if delay > 0 {
                let seen = spot.seen(&game);
                let count = seen.iter().zip(&before).filter(|(a, b)| a != b).count();
                assert_eq!(count, 3, "the new one and both beside it");
            }
            game.rest();
            assert_eq!(game.client.refused_edits(), refused + 1);
            assert_eq!(spot.seen(&game), before);
            let after = game.client.world.column(spot.pos.column()).unwrap();
            assert!(after.sections == column.sections && after.light == column.light);
            assert!(game.screen.meshes[&spot.pos.section()] == shown);
            game.check();
            game.other.go(DVec3::new(-2.5, 66.0, -2.5));
        }
    });
}

/// The client goes on editing beside stairs that somebody else breaks or puts there. Its own edits
/// say nothing about these, so what the server says of them is seen as soon as what it says of a
/// block far from here, in the frame that it comes in.
#[test]
fn what_others_do_to_stairs_beside_open_edits_is_seen_at_once() {
    // An edit every so many steps, or only one.
    for every in [1, 2, 4, 100] {
        each(|mut game, delay| {
            assert!(game.client.take("planks_stairs"));
            for spot in &SPOTS {
                spot.go(&mut game);
                game.other
                    .go(spot.pos.min_corner() + DVec3::new(3.0, 0.5, 0.5));
                // It stands ahead of the new ones, which bend by it and it by them.
                let beside = spot.pos.step(Direction::North);
                let against = spot.against.step(Direction::North);
                let far = BlockPos::new(8, spot.pos.y, 6);
                let west = spot.stairs(&game, "cobble_stairs", Direction::West);
                let east = spot.stairs(&game, "cobble_stairs", Direction::East);
                let stone = game.state("stone");
                game.sim.set_block(beside, west).unwrap();
                game.sim.set_block(far, stone).unwrap();
                game.sim.set_block(against, stone).unwrap();
                game.rest();
                let facing = |game: &Game| {
                    let props = game.content.blocks.props(game.seen(beside));
                    (props.shape == Shape::Stairs).then_some(props.facing)
                };
                for turned in [None, Some(Direction::East)] {
                    let mut seen = None;
                    for step in 0..24 {
                        if step == 2 {
                            game.other.dig(far);
                            game.other.dig(beside);
                            if turned.is_some() {
                                let face = if spot.half == "top" {
                                    Direction::Down
                                } else {
                                    Direction::Up
                                };
                                game.other.put(against, face, east);
                            }
                        }
                        game.client.player.look(yaw(Direction::North), spot.pitch);
                        if step % every == 0 {
                            let there = game.seen(spot.pos) == BlockState::AIR;
                            game.click(if there { Action::Place } else { Action::Break });
                        } else {
                            game.step(&ActionState::default());
                        }
                        let gone = game.seen(far) == BlockState::AIR;
                        let should = if gone { turned } else { Some(Direction::West) };
                        assert_eq!(
                            facing(&game),
                            should,
                            "{delay} late, step {step}, every {every}, {} refused",
                            game.other.refused
                        );
                        spot.check_corners(&game);
                        seen = seen.or(gone.then_some(step));
                    }
                    assert_eq!(game.other.refused, 0);
                    // While edits were open, or this would show nothing.
                    assert_eq!(seen, Some(2 + delay as usize));
                    game.rest();
                    game.check_world();
                    if game.seen(spot.pos) != BlockState::AIR {
                        game.sim.set_block(spot.pos, BlockState::AIR).unwrap();
                    }
                    game.sim.set_block(beside, west).unwrap();
                    game.sim.set_block(far, stone).unwrap();
                    game.rest();
                }
                game.sim.set_block(beside, BlockState::AIR).unwrap();
                game.sim.set_block(far, BlockState::AIR).unwrap();
                game.rest();
            }
            assert_eq!(game.client.refused_edits(), 0);
            game.check();
        });
    }
}

/// Stairs are refused, since somebody stands there whom the client does not know of, while it goes
/// on editing beside them. They go with the answer to their own edit and not to a later one.
#[test]
fn refused_stairs_go_at_once_while_others_beside_them_are_open() {
    each(|mut game, delay| {
        assert!(game.client.take("planks_stairs"));
        for spot in &SPOTS {
            // The player is over the place beside it, or under it.
            let beside = spot.pos.step(Direction::North);
            let next = Spot {
                pos: beside,
                against: spot.against.step(Direction::North),
                stand: spot.stand - DVec3::Z,
                ..*spot
            };
            spot.go(&mut game);
            next.go(&mut game);
            game.other
                .go(spot.pos.min_corner() + DVec3::new(0.5, 0.1, 0.5));
            game.rest();
            let refused = game.client.refused_edits();
            let near = if spot.half == "top" { 0.001 } else { 0.999 };
            game.look_at(spot.against.min_corner() + DVec3::new(0.5, near, 0.5));
            assert_eq!(game.client.target().unwrap().pos, spot.against);
            game.click(Action::Place);
            assert_eq!(game.seen(spot.pos) != BlockState::AIR, delay > 0);
            spot.check_corners(&game);
            let mut open = 0;
            for step in 0..24 {
                game.client.player.look(yaw(Direction::West), next.pitch);
                let is_free = game.seen(beside) == BlockState::AIR;
                game.click(if is_free {
                    Action::Place
                } else {
                    Action::Break
                });
                assert_ne!(game.seen(beside) == BlockState::AIR, is_free);
                let is_refused = game.client.refused_edits() > refused;
                let is_gone = game.seen(spot.pos) == BlockState::AIR;
                assert_eq!(is_gone, is_refused, "{delay} late, step {step}");
                open += u32::from(!is_gone);
                spot.check_corners(&game);
            }
            assert_eq!(open, (2 * delay).saturating_sub(1));
            assert_eq!(game.client.refused_edits(), refused + 1);
            game.rest();
            game.check_world();
            game.other.go(DVec3::new(-2.5, 66.0, -2.5));
            game.sim.set_block(beside, BlockState::AIR).unwrap();
            game.rest();
        }
        game.check();
    });
}

/// Stairs are accepted while others beside them are still open, by which they join otherwise than
/// the server has said so far. Only the corner is another one, so they were guessed rightly: it
/// gets dark in them once, and not bright again until the server's light comes.
#[test]
fn stairs_accepted_beside_an_open_edit_stay_dark() {
    for (refuses, light_delay) in [(false, 0), (false, 1), (true, 0), (true, 1)] {
        each(|mut game, delay| {
            game.wire.lock().unwrap().light_delay = light_delay;
            assert!(game.client.take("planks_stairs"));
            for spot in &SPOTS {
                // The player is over the place beside it, or under it.
                let beside = spot.pos.step(Direction::North);
                let next = Spot {
                    pos: beside,
                    against: spot.against.step(Direction::North),
                    stand: spot.stand - DVec3::Z,
                    ..*spot
                };
                spot.go(&mut game);
                next.go(&mut game);
                if refuses {
                    game.other
                        .go(beside.min_corner() + DVec3::new(0.5, 0.1, 0.5));
                    game.rest();
                }
                let refused = game.client.refused_edits();
                let light = |game: &Game| {
                    let light = game.client.world.light(spot.pos).unwrap();
                    (light.sky(), light.block())
                };
                let mut frames = vec![light(&game)];
                assert!(frames[0].0 > 0);
                let near = if spot.half == "top" { 0.001 } else { 0.999 };
                game.look_at(spot.against.min_corner() + DVec3::new(0.5, near, 0.5));
                game.click(Action::Place);
                frames.push(light(&game));
                let alone = game.seen(spot.pos);
                assert_ne!(alone, BlockState::AIR);
                game.client.player.look(yaw(Direction::West), next.pitch);
                game.click(Action::Place);
                frames.push(light(&game));
                let mut is_between = false;
                for _ in 0..12 + 2 * delay {
                    let is_there = game.seen(beside) != BlockState::AIR;
                    assert_eq!(game.seen(spot.pos) != alone, is_there);
                    is_between |= is_there && game.client.unanswered_edits() == 1;
                    spot.check_corners(&game);
                    game.step(&ActionState::default());
                    frames.push(light(&game));
                }
                // The first was accepted while the second was open, or this would show nothing.
                assert_eq!(is_between, delay > 0);
                let one_way = frames.windows(2).all(|pair| pair[0] >= pair[1]);
                assert!(
                    one_way,
                    "{delay} late, light {light_delay} more, {}: {frames:?}",
                    spot.half
                );
                assert_eq!(frames.last(), Some(&(0, 0)));
                assert_eq!(game.client.refused_edits() - refused, u32::from(refuses));
                assert_eq!(game.seen(beside) == BlockState::AIR, refuses);
                game.rest();
                game.check_world();
                game.other.go(DVec3::new(-2.5, 66.0, -2.5));
                game.sim.set_block(beside, BlockState::AIR).unwrap();
                game.rest();
            }
            game.check();
        });
    }
}

/// Stairs are broken, others are put beside them, and only the first of these is refused. The
/// broken ones come back in the corner that the open edit makes of them, and not in the one that
/// the server still has.
#[test]
fn stairs_that_come_back_join_what_is_still_open() {
    for (transport, delay) in BOTH.into_iter().flat_map(|t| [1, 2, 4].map(|d| (t, d))) {
        let mut game = Game::new(transport, delay);
        assert!(game.client.take("planks_stairs"));
        for spot in &SPOTS {
            spot.go(&mut game);
            let broken = spot.pos.step(Direction::North);
            let north = spot.stairs(&game, "cobble_stairs", Direction::North);
            game.sim.set_block(broken, north).unwrap();
            game.client
                .player
                .teleport(spot.stand + DVec3::new(0.9, 0.0, -1.0));
            game.rest();
            let refused = game.client.refused_edits();
            game.look_at(broken.min_corner() + 0.5);
            assert_eq!(game.client.target().unwrap().pos, broken);
            game.click(Action::Break);
            assert_eq!(game.seen(broken), BlockState::AIR);
            // To the server it was a click on a block that is not there.
            match game.wire.lock().unwrap().up.back_mut() {
                Some((_, ClientMsg::BreakBlock { pos, .. })) => *pos = spot.pos,
                other => panic!("{other:?}"),
            }
            let near = if spot.half == "top" { 0.001 } else { 0.999 };
            game.look_at(spot.against.min_corner() + DVec3::new(0.2, near, 0.1));
            assert_eq!(game.client.target().unwrap().pos, spot.against);
            game.click(Action::Place);
            let west = spot.stairs(&game, "planks_stairs", Direction::West);
            assert_eq!(game.seen(spot.pos), west);
            let half = spot.half;
            let bent = format!("cobble_stairs[facing=north,half={half},corner=inner_left]");
            let bent = game.state(&bent);
            let mut both = 0;
            for _ in 0..2 * delay + 4 {
                let is_refused = game.client.refused_edits() > refused;
                let should = if is_refused { bent } else { BlockState::AIR };
                assert_eq!(game.seen(broken), should);
                both += u32::from(is_refused && game.client.unanswered_edits() > 0);
                spot.check_corners(&game);
                game.step(&ActionState::default());
            }
            assert_eq!(both, 1, "refused, and the other one still open");
            game.rest();
            assert_eq!(game.client.refused_edits(), refused + 1);
            game.check();
            game.sim.set_block(broken, BlockState::AIR).unwrap();
        }
    }
}

/// Who makes stairs turn into something that fills the place where a player is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turns {
    /// An outer corner gets straight, since the player breaks the stairs ahead of it.
    Self_,
    /// The same by somebody else.
    Other,
    /// Straight stairs turn into an inner corner, by stairs that the world puts behind them. These
    /// are in the player as well, so nobody could place them.
    World,
    /// The same by somebody else, who may do so if the stairs behind become a corner themselves
    /// that is low where the player is.
    Corner,
}

/// The feet of a player are in the way of stairs that rise, or the head of those that hang down.
/// They are neither stuck nor thrown away, and the server believes them.
#[test]
fn who_stands_where_stairs_come_to_be_walks_out() {
    const FRAMES: u32 = 90;
    let games = BOTH
        .into_iter()
        .flat_map(|t| DELAYS.map(|delay| (t, delay)));
    for ((transport, delay), hanging) in games.flat_map(|game| [(game, false), (game, true)]) {
        let mut game = Game::new(transport, delay);
        // Hanging ones are over somebody who stands on slabs, with the head half a block in.
        let slab = game.state("planks_slab");
        if hanging {
            for (x, z) in (2..10).flat_map(|x| (1..9).map(move |z| (x, z))) {
                (game.sim)
                    .set_block(BlockPos::new(x, FLOOR + 1, z), slab)
                    .unwrap();
            }
        }
        // Near enough to dig, and in nobody's way.
        game.other.go(DVec3::new(8.0, f64::from(FLOOR) + 3.0, 4.5));
        let spot = &SPOTS[usize::from(hanging)];
        let feet = f64::from(FLOOR) + 1.5;
        let [ahead, behind] = [Direction::North, Direction::South].map(|side| spot.pos.step(side));
        let north = spot.stairs(&game, "planks_stairs", Direction::North);
        let west = spot.stairs(&game, "planks_stairs", Direction::West);
        let east = spot.stairs(&game, "planks_stairs", Direction::East);
        let south = spot.stairs(&game, "planks_stairs", Direction::South);
        let beyond = behind.step(Direction::East);
        let ways = Direction::ALL.into_iter().filter(|d| d.offset().1 == 0);
        for (turns, way) in [Turns::Self_, Turns::Other, Turns::World, Turns::Corner]
            .into_iter()
            .flat_map(|turns| ways.clone().map(move |way| (turns, way)))
        {
            let what = format!("{turns:?} {way:?}, hanging: {hanging}, {delay} late");
            // Out of the way until the stairs are there.
            game.client.player.set_flying(true);
            game.client
                .player
                .teleport(DVec3::new(2.5, feet + 5.0, 2.5));
            game.sim.set_block(spot.pos, north).unwrap();
            let (next, stand) = match turns {
                Turns::World | Turns::Corner => (BlockState::AIR, DVec3::new(5.81, feet, 4.81)),
                _ => (west, DVec3::new(5.81, feet, 4.19)),
            };
            game.sim.set_block(ahead, next).unwrap();
            game.sim.set_block(behind, BlockState::AIR).unwrap();
            let next = if turns == Turns::Corner {
                south
            } else {
                BlockState::AIR
            };
            game.sim.set_block(beyond, next).unwrap();
            game.rest();
            game.client.player.teleport(stand);
            game.client.player.set_flying(false);
            game.rest();
            let stood = game.client.player.position;
            assert!((stood - stand).length() < 0.01, "{what}: {stood}");
            let corrected = game.client.corrections();
            let before = game.seen(spot.pos);

            match turns {
                Turns::Self_ => {
                    // The part of it that rises, or its flat one.
                    let y = if hanging { 0.25 } else { 0.499 };
                    let x = if hanging { 0.45 } else { 0.8 };
                    game.look_at(ahead.min_corner() + DVec3::new(x, y, 0.6));
                    assert_eq!(game.client.target().unwrap().pos, ahead, "{what}");
                    game.click(Action::Break);
                }
                Turns::Other => {
                    game.other.dig(ahead);
                }
                Turns::World => {
                    game.sim.set_block(behind, east).unwrap();
                }
                Turns::Corner => {
                    game.other.put(beyond, Direction::West, east);
                }
            }
            game.rest();
            assert_ne!(game.seen(spot.pos), before, "{what}");
            let corners = [spot.pos, behind].map(|pos| {
                let props = game.content.blocks.props(game.seen(pos));
                (props.shape == Shape::Stairs).then_some(props.corner)
            });
            match turns {
                Turns::Self_ | Turns::Other => assert_eq!(corners[0], Some(Corner::Straight)),
                Turns::World => {
                    assert_eq!(corners, [Corner::InnerRight, Corner::Straight].map(Some))
                }
                Turns::Corner => {
                    assert_eq!(corners, [Corner::InnerRight, Corner::OuterRight].map(Some));
                }
            }
            let now = game.client.player.position;
            assert!((now - stood).length() < 0.01, "{what}: thrown to {now}");

            game.client.player.look(yaw(way), 0.0);
            let mut actions = ActionState::default();
            actions.press(Action::MoveForward);
            let mut last = now;
            for frame in 0..FRAMES {
                game.frame(&mut actions, frame % 3 == 0, frame % 3 == 1);
                let position = game.client.player.position;
                assert!(
                    (position - last).length() < 0.6,
                    "{what}: jumps to {position}"
                );
                last = position;
            }
            game.rest();
            let went = game.client.player.position - now;
            let (x, _, z) = way.offset();
            let along = went.x * f64::from(x) + went.z * f64::from(z);
            // To the head, the half that hung there from the start is a wall and still is, and so is
            // what hangs of the new corner behind.
            let is_wall = hanging
                && match way {
                    Direction::North => matches!(turns, Turns::World | Turns::Corner),
                    Direction::South => turns == Turns::Corner,
                    _ => false,
                };
            assert_eq!(along > 1.0, !is_wall, "{what}: went {went}");
            assert_eq!(game.client.corrections(), corrected, "{what}");
        }
        assert_eq!(game.client.refused_edits(), 0);
        game.check_world();
    }
}
