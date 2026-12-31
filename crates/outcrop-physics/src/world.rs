//! What bodies collide with.

use glam::DVec3;
use outcrop_content::{BlockRegistry, Corner, Shape, StateProps};
use outcrop_types::{BlockPos, BlockState, Direction, MAX_Y, MIN_Y};

use crate::Aabb;

/// What one voxel holds for a body.
#[derive(Clone, Copy, Debug)]
pub struct Cell<'a> {
    /// What stops a body, counted from the block's lowest corner. The boxes stay within the
    /// block: collision only looks at the blocks that a body passes.
    pub solid: &'a [Aabb],
    pub fluid: bool,
    /// Which way a fluid runs here, along x and z. Zero where it stands still.
    pub flow: [i8; 2],
    /// False where nothing is loaded. Such a cell is solid, and a body in one does not move.
    pub known: bool,
}

impl Cell<'_> {
    pub const EMPTY: Cell<'static> = Cell {
        solid: &[],
        fluid: false,
        flow: [0; 2],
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
/// The lower half and the upper half.
const SLABS: [[Aabb; 1]; 2] = [
    [part([0.0; 3], [1.0, 0.5, 1.0])],
    [part([0.0, 0.5, 0.0], [1.0; 3])],
];
/// The boxes of stairs, and how many of them count. First the half that they fill, then what is
/// raised: the side that they rise to, or the quarter that an outer corner leaves of it, and the
/// other quarter of an inner corner.
///
/// That quarter has a box of its own, because a player may be standing there when stairs bend:
/// nobody is held by a box that they are in, and all others go on holding them.
type Stairs = ([Aabb; 3], usize);

/// By half, facing and corner, each by its number.
static STAIRS: [[[Stairs; Corner::ALL.len()]; 6]; 2] = {
    let mut all = [[[(SHAPELESS, 0); Corner::ALL.len()]; 6]; 2];
    let mut half = 0;
    while half < 2 {
        let mut side = 0;
        while side < 6 {
            let mut corner = 0;
            while corner < Corner::ALL.len() {
                all[half][side][corner] = stairs(half, Direction::ALL[side], Corner::ALL[corner]);
                corner += 1;
            }
            side += 1;
        }
        half += 1;
    }
    all
};
const SHAPELESS: [Aabb; 3] = [FULL[0]; 3];

const fn stairs(half: usize, facing: Direction, corner: Corner) -> Stairs {
    let slab = SLABS[half][0];
    let raised = SLABS[1 - half][0];
    let ahead = side_of(raised, facing);
    let Some(side) = corner.side(facing) else {
        return ([slab, ahead, ahead], 2);
    };
    match corner {
        Corner::OuterLeft | Corner::OuterRight => {
            let quarter = side_of(ahead, side);
            ([slab, quarter, quarter], 2)
        }
        _ => {
            let quarter = side_of(side_of(raised, side), facing.opposite());
            ([slab, ahead, quarter], 3)
        }
    }
}

/// The half of a box on this side of the middle of its block.
const fn side_of(mut part: Aabb, side: Direction) -> Aabb {
    match side {
        Direction::Down => part.max.y = 0.5,
        Direction::Up => part.min.y = 0.5,
        Direction::North => part.max.z = 0.5,
        Direction::South => part.min.z = 0.5,
        Direction::West => part.max.x = 0.5,
        Direction::East => part.min.x = 0.5,
    }
    part
}

/// The boxes of a block state. They fill the same eighths of the block as
/// [`StateProps::octants`].
pub fn boxes_of(props: &StateProps) -> &'static [Aabb] {
    match props.shape {
        _ if !props.collision => &[],
        Shape::Slab => &SLABS[usize::from(props.upper)],
        Shape::Stairs => {
            let (parts, count) =
                &STAIRS[usize::from(props.upper)][props.facing.index()][props.corner as usize];
            &parts[..*count]
        }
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
        let fluid = props.shape == Shape::Fluid;
        Cell {
            solid: boxes_of(props),
            fluid,
            flow: if fluid { self.flow(pos, props) } else { [0; 2] },
            known: true,
        }
    }
}

impl<F: Fn(BlockPos) -> Option<BlockState>> Voxels<'_, F> {
    /// A fluid runs towards where the same fluid stands lower, and away from where it stands
    /// higher. Not into anything else.
    fn flow(&self, pos: BlockPos, here: &StateProps) -> [i8; 2] {
        let mut flow = [0i8; 2];
        for (side, [x, z]) in [
            (Direction::North, [0, -1]),
            (Direction::South, [0, 1]),
            (Direction::West, [-1, 0]),
            (Direction::East, [1, 0]),
        ] {
            let Some(next) = (self.get)(pos.step(side)) else {
                continue;
            };
            let next = self.blocks.props(next);
            if next.block == here.block {
                // At most seven each way.
                let fall = next.level as i8 - here.level as i8;
                flow[0] += x * fall;
                flow[1] += z * fall;
            }
        }
        flow
    }
}
