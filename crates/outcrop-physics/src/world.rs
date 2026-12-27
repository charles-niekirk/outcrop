//! What bodies collide with.

use glam::DVec3;
use outcrop_content::{BlockRegistry, Shape, StateProps};
use outcrop_types::{BlockPos, BlockState, MAX_Y, MIN_Y};

use crate::Aabb;

/// What one voxel holds for a body.
#[derive(Clone, Copy, Debug)]
pub struct Cell<'a> {
    /// What stops a body, counted from the block's lowest corner. The boxes stay within the
    /// block: collision only looks at the blocks that a body passes.
    pub solid: &'a [Aabb],
    pub fluid: bool,
    /// False where nothing is loaded. Such a cell is solid, and a body in one does not move.
    pub known: bool,
}

impl Cell<'_> {
    pub const EMPTY: Cell<'static> = Cell {
        solid: &[],
        fluid: false,
        known: true,
    };
    pub const SOLID: Cell<'static> = Cell {
        solid: &FULL,
        ..Cell::EMPTY
    };
    pub const UNKNOWN: Cell<'static> = Cell {
        known: false,
        ..Cell::SOLID
    };
}

/// The blocks around a body.
pub trait CollisionWorld {
    fn cell(&self, pos: BlockPos) -> Cell<'_>;
}

const fn part(min: [f64; 3], max: [f64; 3]) -> Aabb {
    Aabb::new(
        DVec3::new(min[0], min[1], min[2]),
        DVec3::new(max[0], max[1], max[2]),
    )
}

/// A whole block.
pub const FULL: [Aabb; 1] = [part([0.0; 3], [1.0; 3])];
const SLAB: [Aabb; 1] = [part([0.0; 3], [1.0, 0.5, 1.0])];
/// Rising towards the north. Which way a stair faces becomes part of its state with PR-205.
const STAIRS: [Aabb; 2] = [SLAB[0], part([0.0, 0.5, 0.0], [1.0, 1.0, 0.5])];

/// The boxes of a block state.
pub fn boxes_of(props: &StateProps) -> &'static [Aabb] {
    match props.shape {
        _ if !props.collision => &[],
        Shape::Slab => &SLAB,
        Shape::Stairs => &STAIRS,
        _ => &FULL,
    }
}

/// A world of blocks. `get` says what is at a place, or `None` where nothing is loaded.
///
/// Below the world is solid, so that nobody falls out of it, and above it is empty.
pub struct Voxels<'a, F> {
    blocks: &'a BlockRegistry,
    get: F,
}

impl<'a, F: Fn(BlockPos) -> Option<BlockState>> Voxels<'a, F> {
    pub fn new(blocks: &'a BlockRegistry, get: F) -> Self {
        Self { blocks, get }
    }
}

impl<F: Fn(BlockPos) -> Option<BlockState>> CollisionWorld for Voxels<'_, F> {
    #[inline]
    fn cell(&self, pos: BlockPos) -> Cell<'_> {
        if pos.y < MIN_Y {
            return Cell::SOLID;
        }
        if pos.y >= MAX_Y {
            return Cell::EMPTY;
        }
        let Some(state) = (self.get)(pos) else {
            return Cell::UNKNOWN;
        };
        if state.is_air() {
            return Cell::EMPTY;
        }
        let props = self.blocks.props(state);
        Cell {
            solid: boxes_of(props),
            fluid: props.shape == Shape::Fluid,
            known: true,
        }
    }
}
