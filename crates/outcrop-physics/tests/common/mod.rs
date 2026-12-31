//! A world of boxes put where a test wants them.

#![allow(dead_code, reason = "each test binary uses a part of this")]

use std::collections::HashMap;

use glam::DVec3;
use outcrop_physics::{Aabb, Body, BodyState, Cell, CollisionWorld, FULL, MoveIntent, step};
use outcrop_types::{BlockPos, TICK_SECONDS};

pub const fn part(min: [f64; 3], max: [f64; 3]) -> Aabb {
    Aabb::new(
        DVec3::new(min[0], min[1], min[2]),
        DVec3::new(max[0], max[1], max[2]),
    )
}

pub const SLAB: [Aabb; 1] = [part([0.0; 3], [1.0, 0.5, 1.0])];
pub const UPPER_SLAB: [Aabb; 1] = [part([0.0, 0.5, 0.0], [1.0, 1.0, 1.0])];
/// Stairs that rise towards the east.
pub const STAIRS: [Aabb; 2] = [SLAB[0], part([0.5, 0.5, 0.0], [1.0, 1.0, 1.0])];

#[derive(Clone, Copy, Debug)]
pub enum Block {
    Full,
    Slab,
    UpperSlab,
    Stairs,
    Water,
    /// Water that runs east.
    Stream,
    Unknown,
}

/// Air wherever nothing is said, and a floor whose top is at 0 unless it was taken away.
#[derive(Default)]
pub struct World {
    blocks: HashMap<BlockPos, Block>,
    pub no_floor: bool,
}

impl World {
    pub fn flat() -> Self {
        Self::default()
    }

    pub fn put(&mut self, x: i32, y: i32, z: i32, block: Block) -> &mut Self {
        self.blocks.insert(BlockPos::new(x, y, z), block);
        self
    }

    /// Fills the box of blocks between two corners, both included.
    pub fn fill(&mut self, from: [i32; 3], to: [i32; 3], block: Block) -> &mut Self {
        for y in from[1]..=to[1] {
            for z in from[2]..=to[2] {
                for x in from[0]..=to[0] {
                    self.put(x, y, z, block);
                }
            }
        }
        self
    }
}

impl CollisionWorld for World {
    fn cell(&self, pos: BlockPos) -> Cell<'_> {
        let solid = |solid| Cell {
            solid,
            ..Cell::EMPTY
        };
        match self.blocks.get(&pos) {
            Some(Block::Full) => Cell::SOLID,
            Some(Block::Slab) => solid(&SLAB),
            Some(Block::UpperSlab) => solid(&UPPER_SLAB),
            Some(Block::Stairs) => solid(&STAIRS),
            Some(Block::Water) => Cell {
                fluid: true,
                ..Cell::EMPTY
            },
            Some(Block::Stream) => Cell {
                fluid: true,
                flow: [1, 0],
                ..Cell::EMPTY
            },
            Some(Block::Unknown) => Cell::UNKNOWN,
            None if pos.y < 0 && !self.no_floor => solid(&FULL),
            None => Cell::EMPTY,
        }
    }
}

/// A player with its feet at a place.
pub fn player(x: f64, y: f64, z: f64) -> BodyState {
    BodyState::new(Body::PLAYER, DVec3::new(x, y, z))
}

/// Yaw towards +X.
pub const EAST: f32 = std::f32::consts::FRAC_PI_2;

pub fn walk(yaw: f32) -> MoveIntent {
    MoveIntent {
        forward: 1.0,
        yaw,
        ..MoveIntent::default()
    }
}

/// Steps at the rate of the game for this long.
pub fn run(state: &mut BodyState, input: &MoveIntent, world: &World, seconds: f64) {
    for _ in 0..(seconds / TICK_SECONDS).round() as u32 {
        step(state, input, world, TICK_SECONDS);
    }
}

/// A player who has settled onto the floor.
pub fn standing(world: &World, x: f64, y: f64, z: f64) -> BodyState {
    let mut state = player(x, y, z);
    run(&mut state, &MoveIntent::default(), world, 0.5);
    state
}
