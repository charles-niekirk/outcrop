//! What can only be seen from inside: that the rules hold for every block of a world that has come
//! to rest, and that what does not fit into a tick is done later.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{
    ClientMsg, ClientTransport, ColumnGenerator, FallingBlock, PROTOCOL_VERSION, ServerMsg,
};
use outcrop_types::ColumnPos;
use outcrop_world::{Column, ColumnStage, Section};

use super::*;
use crate::{ServerConfig, Sim, TransportKind};

fn content() -> Arc<Content> {
    static CONTENT: OnceLock<Arc<Content>> = OnceLock::new();
    let load = || {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Content::load(&[pack]).unwrap()
    };
    Arc::clone(CONTENT.get_or_init(load))
}

fn state(name: &str) -> BlockState {
    content().blocks.state(name).unwrap()
}

/// The lowest free block over flat rock.
const GROUND: i32 = 64;

struct Flat;

impl ColumnGenerator for Flat {
    fn generate(&self, pos: ColumnPos) -> Column {
        let mut column = Column::empty(pos);
        column.sections[..6].fill(Arc::new(Section::uniform(state("stone"))));
        column.recompute_heights(|state| !state.is_air());
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(0, 150, 0)
    }

    fn version(&self) -> u32 {
        1
    }
}

struct Land {
    sim: Sim,
    client: Box<dyn ClientTransport>,
}

impl Land {
    /// With the 3×3 columns around the origin active, and a few more. All that come are there and
    /// lit, and the client has what it can see: a test that begins while columns still arrive goes
    /// by how fast the machine is.
    fn new() -> Self {
        let jobs = Arc::new(JobPool::new(2).unwrap());
        let config = ServerConfig {
            transport: TransportKind::Local,
            ..ServerConfig::new(1, content(), Arc::new(Flat), jobs)
        };
        let mut sim = Sim::new(config).unwrap();
        let mut client = sim.connect();
        client
            .send(ClientMsg::Hello {
                protocol: PROTOCOL_VERSION,
                name: "tester".into(),
                view_distance: 2,
            })
            .unwrap();
        let mut land = Self { sim, client };
        let started = Instant::now();
        // A whole tick with nothing on its way before it or after it has changed nothing, and nor
        // will the next one.
        let mut quiet = false;
        while !quiet {
            quiet = !land.sim.is_busy();
            land.tick();
            quiet &= !land.sim.is_busy() && land.chunks().counts().1 == 0;
            assert!(started.elapsed().as_secs() < 30, "stuck");
            std::thread::yield_now();
        }
        let mut near = around(ColumnPos::new(0, 0));
        assert!(near.all(|pos| land.chunks().updates.is_active(pos)));
        land
    }

    fn tick(&mut self) {
        self.sim.tick();
        while self.client.try_recv().unwrap().is_some() {}
    }

    fn chunks(&mut self) -> Mut<'_, Chunks> {
        self.sim.world_mut().resource_mut::<Chunks>()
    }

    fn get(&mut self, pos: BlockPos) -> BlockState {
        self.chunks().get(pos.column()).unwrap().get(pos)
    }

    fn set(&mut self, pos: BlockPos, state: BlockState) {
        self.chunks().set_block(pos, state).expect("loaded");
    }

    /// Ticks until nothing waits and nothing falls.
    fn rest(&mut self) {
        for _ in 0..5000 {
            let updates = &self.chunks().updates;
            if updates.waiting() == 0 && updates.falling.is_empty() {
                return;
            }
            self.tick();
        }
        panic!("it goes on and on");
    }

    /// Everything in the part of the world where something happens.
    fn blocks(&mut self, room: &Room) -> Vec<(BlockPos, BlockState)> {
        room.places().map(|pos| (pos, self.get(pos))).collect()
    }

    /// Checks that every block of a fluid has the level that those around it give it, and that none
    /// touches what turns it to stone.
    #[track_caller]
    fn check_levels(&mut self, room: &Room, what: &str) {
        self.rest();
        let content = content();
        let wrong = (self.sim.world_mut()).resource_scope(|world, mut chunks: Mut<'_, Chunks>| {
            let world = Surroundings {
                content: &content,
                drops: false,
                chunks: &mut chunks,
                blocks: &content.blocks,
                lighting: world.resource::<Lighting>(),
                time: WorldTime(0),
                fallen: Vec::new(),
                room: 0,
                changes: 0,
            };
            room.places().find_map(|pos| fluid::wrong(&world, pos))
        });
        assert_eq!(wrong, None, "{what}");
    }

    /// Wakes every block, and checks that none has anything to do.
    #[track_caller]
    fn check_rules(&mut self, room: &Room, what: &str) {
        self.rest();
        let before = self.blocks(room);
        for &(pos, _) in &before {
            self.chunks().updates.schedule(pos, 1, 0);
        }
        self.rest();
        for (pos, is) in before {
            let should = self.get(pos);
            let name = |state| content().blocks.name(state);
            assert!(
                is == should,
                "{what}: {} at {pos:?} should be {}",
                name(is),
                name(should)
            );
        }
    }
}

/// A part of the world, walled in where nothing may flow out.
struct Room {
    low: BlockPos,
    high: BlockPos,
}

impl Room {
    fn new(width: i32, height: i32) -> Self {
        // Across the borders of four columns.
        let low = BlockPos::new(-width / 2, GROUND, -width / 2);
        let high = BlockPos::new(low.x + width - 1, GROUND + height - 1, low.z + width - 1);
        Self { low, high }
    }

    fn places(&self) -> impl Iterator<Item = BlockPos> + use<> {
        let (low, high) = (self.low, self.high);
        (low.y..=high.y).flat_map(move |y| {
            (low.z..=high.z)
                .flat_map(move |z| (low.x..=high.x).map(move |x| BlockPos::new(x, y, z)))
        })
    }

    fn wall_in(&self, land: &mut Land) {
        let around = Self {
            low: BlockPos::new(self.low.x - 1, self.low.y, self.low.z - 1),
            high: BlockPos::new(self.high.x + 1, self.high.y, self.high.z + 1),
        };
        for pos in around.places() {
            let inside = (self.low.x..=self.high.x).contains(&pos.x)
                && (self.low.z..=self.high.z).contains(&pos.z);
            if !inside {
                land.set(pos, state("stone"));
            }
        }
    }
}

/// How near a block is to its source goes by what is above the one next to it, which is not one of
/// its own neighbours.
#[test]
fn a_waterfall_changes_the_levels_around_where_it_lands() {
    let room = Room::new(20, 6);
    let mut land = Land::new();
    room.wall_in(&mut land);
    let at = |x, y| BlockPos::new(x, GROUND + y, 0);
    let level = |land: &mut Land, x| {
        let state = land.get(at(x, 0));
        let content = content();
        let props = content.blocks.props(state);
        (props.shape == outcrop_content::Shape::Fluid).then_some(props.level)
    };
    // A spout under the ceiling, out of which water comes down and nowhere else.
    for side in [
        Direction::North,
        Direction::South,
        Direction::West,
        Direction::East,
    ] {
        land.set(at(-4, 3).step(side), state("stone"));
    }
    // Along the ground from a source to the left of where that lands.
    land.set(at(-5, 0), state("water"));
    land.check_rules(&room, "a source");
    assert_eq!(
        [-4, -3, -2].map(|x| level(&mut land, x)),
        [1, 2, 3].map(Some)
    );
    // It falls on a block that has level 1 already, and must have the next one hear of it.
    land.set(at(-4, 3), state("water"));
    land.rest();
    assert_eq!(
        [-4, -3, -2].map(|x| level(&mut land, x)),
        [1, 1, 2].map(Some)
    );
    land.check_rules(&room, "a fall next to it");
    // And of its end.
    land.set(at(-4, 3), BlockState::AIR);
    land.rest();
    assert_eq!(
        [-4, -3, -2].map(|x| level(&mut land, x)),
        [1, 2, 3].map(Some)
    );
    land.check_rules(&room, "the fall is gone");
}

/// Any landscape with springs that come and go.
#[test]
fn every_block_of_a_world_at_rest_is_as_the_rules_say() {
    // A fixed sequence of random numbers (xorshift).
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 32) % below
    };
    let room = Room::new(14, 7);
    let places: Vec<_> = room.places().collect();
    let mut land = Land::new();
    room.wall_in(&mut land);
    for round in 0..40 {
        for &pos in &places {
            let solid = random(4) == 0;
            land.set(
                pos,
                if solid {
                    state("stone")
                } else {
                    BlockState::AIR
                },
            );
        }
        let mut springs = Vec::new();
        for step in 0..12 {
            if springs.len() > 2 && random(3) == 0 {
                let spring = springs.swap_remove(random(springs.len() as u64) as usize);
                land.set(spring, BlockState::AIR);
            } else {
                let spring = places[random(places.len() as u64) as usize];
                let fluid = if random(3) == 0 { "lava" } else { "water" };
                land.set(spring, state(fluid));
                springs.push(spring);
            }
            // Sometimes in the middle of what the last one began.
            if random(2) == 0 {
                (0..random(30)).for_each(|_| land.tick());
            } else {
                land.check_levels(&room, &format!("round {round}, step {step}"));
            }
        }
        land.check_levels(&room, &format!("round {round}"));
    }
}

#[test]
fn no_more_than_so_many_blocks_fall_at_once_and_all_land() {
    const WIDTH: i32 = 40;
    let mut land = Land::new();
    let floor = Room::new(WIDTH, 1);
    let sand = state("sand");
    for pos in floor.places() {
        land.set(BlockPos::new(pos.x, GROUND + 30, pos.z), sand);
    }
    let mut most = 0;
    for _ in 0..1000 {
        land.tick();
        most = most.max(land.chunks().updates.falling.len());
    }
    assert_eq!(most, falling::MOST);
    land.rest();
    for pos in floor.places() {
        assert_eq!(land.get(pos), sand, "{pos:?}");
        let above = BlockPos::new(pos.x, GROUND + 30, pos.z);
        assert_eq!(land.get(above), BlockState::AIR);
    }
}

#[test]
fn no_more_than_so_many_blocks_change_in_a_tick_and_all_do() {
    const WIDTH: i32 = 48;
    const HEIGHT: i32 = 10;
    let mut land = Land::new();
    let room = Room::new(WIDTH, HEIGHT);
    room.wall_in(&mut land);
    let is_top = |pos: &BlockPos| pos.y == GROUND + HEIGHT - 1;
    let mut before = land.blocks(&room);
    for (pos, block) in before.iter_mut().filter(|(pos, _)| is_top(pos)) {
        land.set(*pos, state("water"));
        *block = state("water");
    }
    // Every one of them wants to run down at the same time.
    let mut most = 0;
    while land.chunks().updates.waiting() > 0 {
        land.tick();
        let now = land.blocks(&room);
        let changed = now.iter().zip(&before).filter(|(a, b)| a != b).count();
        most = most.max(changed);
        before = now;
    }
    // The last one that was woken may have changed as many as it has sides.
    assert!(
        (CHANGES_PER_TICK..CHANGES_PER_TICK + 5).contains(&most),
        "{most}"
    );
    for (pos, block) in before {
        let level = if is_top(&pos) {
            "water"
        } else {
            "water[level=1]"
        };
        assert_eq!(block, state(level), "{pos:?}");
    }
}

#[test]
fn no_more_than_so_many_blocks_are_woken_in_a_tick_and_all_are() {
    const WIDTH: i32 = 72;
    const ALL: usize = (WIDTH * WIDTH) as usize;
    let mut land = Land::new();
    // Within the 3 columns from -32 to 64.
    let low = BlockPos::new(-20, GROUND, -20);
    let high = BlockPos::new(low.x + WIDTH - 1, GROUND, low.z + WIDTH - 1);
    let room = Room { low, high };
    room.wall_in(&mut land);
    land.rest();
    // They lie still, but each has to be asked.
    for pos in room.places() {
        land.set(pos, state("water"));
    }
    let mut left = Vec::new();
    while land.chunks().updates.waiting() > 0 {
        land.tick();
        left.push(land.chunks().updates.waiting());
    }
    left.dedup();
    assert_eq!(left, [ALL, ALL - WOKEN_PER_TICK, 0]);
}

/// Any field of stairs that are all the wrong corner, much larger than what is done in a tick.
#[test]
fn stairs_are_put_right_a_bounded_number_in_a_tick() {
    const WIDTH: i32 = 48;
    let mut land = Land::new();
    let room = Room::new(WIDTH, 1);
    let mut before = Vec::new();
    for (i, pos) in room.places().enumerate() {
        let i = i as i32;
        let facing = ["north", "south", "west", "east"][(i.wrapping_mul(0x9E37) >> 5 & 3) as usize];
        let name = format!("cobble_stairs[facing={facing},corner=inner_left]");
        land.set(pos, state(&name));
        before.push((pos, state(&name)));
    }
    let mut most = 0;
    let mut wrong = 0;
    while land.chunks().updates.waiting() > 0 {
        land.tick();
        let now = land.blocks(&room);
        let changed = now.iter().zip(&before).filter(|(a, b)| a != b).count();
        (most, wrong) = (most.max(changed), wrong + changed);
        before = now;
    }
    assert_eq!(most, CHANGES_PER_TICK);
    // Each changed once: none of them had to follow another.
    assert!(wrong > CHANGES_PER_TICK && wrong < before.len(), "{wrong}");
    let chunks = land.chunks();
    let get = |pos: BlockPos| Some(chunks.get(pos.column())?.get(pos));
    for (pos, there) in before {
        let joined = content().blocks.joined(there, pos, get);
        assert_eq!(joined, Some(there), "{pos:?}");
    }
}

/// Stairs at the edge of what is loaded: whether there are others next to them, nobody knows.
#[test]
fn stairs_wait_for_a_missing_neighbour_and_do_not_guess() {
    let mut land = Land::new();
    let column = |x| ColumnPos::new(x, 0);
    let edge = (0..).find(|&x| land.chunks().get(column(x + 1)).is_none());
    let edge = edge.unwrap();
    assert!(!land.chunks().updates.is_active(column(edge)));
    // The last block of the last column, and one behind it that bends it.
    let here = BlockPos::new(edge * 32 + 31, GROUND, 5);
    let behind = here.step(Direction::East);
    let west = |corner| state(&format!("cobble_stairs[facing=west,corner={corner}]"));
    land.set(here, west("inner_right"));
    for _ in 0..20 {
        land.tick();
        // Or there would be nothing to wait for.
        assert!(land.chunks().get(column(edge + 1)).is_none());
        assert_eq!(land.get(here), west("inner_right"));
    }

    // The player comes nearer.
    let go = ClientMsg::Move(outcrop_protocol::MoveInput {
        seq: 1,
        position: glam::DVec3::new(f64::from(here.x), 100.0, 5.0),
        velocity: glam::Vec3::ZERO,
        yaw: 0.0,
        pitch: 0.0,
        on_ground: false,
        sneaking: false,
        flying: true,
    });
    land.client.send(go).unwrap();
    let started = Instant::now();
    while !land.chunks().updates.is_active(column(edge)) {
        land.tick();
        assert!(started.elapsed().as_secs() < 30, "stuck");
        std::thread::yield_now();
    }
    land.rest();
    assert_eq!(land.get(here), west("straight"));
    land.set(behind, state("planks_stairs[facing=south]"));
    land.rest();
    assert_eq!(land.get(here), west("inner_left"));
}

/// A client in the same process keeps the last list until it has the next one.
#[test]
fn the_list_of_what_falls_is_used_again() {
    let mut land = Land::new();
    for x in 0..20 {
        land.set(BlockPos::new(x, GROUND + 100, 0), state("sand"));
    }
    let mut last: Option<Arc<Vec<FallingBlock>>> = None;
    let mut lists = Vec::new();
    for _ in 0..40 {
        land.sim.tick();
        while let Some(msg) = land.client.try_recv().unwrap() {
            if let ServerMsg::FallingBlocks(list) = msg {
                assert!(last.as_ref().is_none_or(|last| !Arc::ptr_eq(last, &list)));
                lists.push((Arc::as_ptr(&list), list.as_ptr()));
                last = Some(list);
            }
        }
    }
    assert!(lists.len() > 30, "{}", lists.len());
    lists.sort_unstable();
    lists.dedup();
    assert_eq!(lists.len(), 2);
}
