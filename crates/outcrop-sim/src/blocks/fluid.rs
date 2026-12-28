//! Water and lava.
//!
//! A fluid is a source, or has a level that says how far it is from one: 1 next to it, or below
//! it, and one more with each block along the ground, up to 7. Each block of it finds its own
//! level from those around it, and ends when nothing feeds it. It runs down where it can, and
//! else sideways, towards the nearest place where it can go down.

use outcrop_content::{Fluid, Shape};
use outcrop_types::{BlockPos, BlockState, Direction};

use super::{Behaviour, Surroundings};

/// After what falls.
const PRIORITY: u8 = 1;
/// The level of a source.
const SOURCE: u8 = 0;
/// The furthest from a source that a fluid gets on level ground.
const LAST: u8 = 7;
/// How far it looks for a place to go down.
const REACH: i32 = 4;
/// Sources around a place that make another one there.
const RENEWING: usize = 2;

const SIDES: [Direction; 4] = [
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];
/// A bit for each of [`SIDES`].
const ALL_SIDES: u8 = 0b1111;

/// The level of a state, if it is this fluid.
fn level_of(fluid: &Fluid, world: &Surroundings, state: BlockState) -> Option<u8> {
    (fluid.levels.contains(&state)).then(|| world.blocks.props(state).level)
}

fn level_at(fluid: &Fluid, world: &Surroundings, pos: BlockPos) -> Option<u8> {
    level_of(fluid, world, world.get(pos)?)
}

/// Whether the fluid may run into this block. Never into another fluid, whichever it is.
fn takes(world: &Surroundings, state: BlockState) -> bool {
    let props = world.blocks.props(state);
    props.replaceable && props.shape != Shape::Fluid
}

fn takes_at(world: &Surroundings, pos: BlockPos) -> bool {
    world.get(pos).is_some_and(|state| takes(world, state))
}

/// How far a block of the fluid is from its source for those next to it: as near as can be if more
/// of it comes from above.
fn distance(fluid: &Fluid, world: &Surroundings, pos: BlockPos, level: u8) -> u8 {
    let fed = level_at(fluid, world, pos.step(Direction::Up)).is_some();
    if fed { SOURCE } else { level }
}

/// The level that a block that is no source should have by what is around it, or `None` if
/// nothing feeds it.
fn fed_level(fluid: &Fluid, world: &Surroundings, pos: BlockPos) -> Option<u8> {
    let mut nearest = LAST;
    let mut sources = 0;
    for side in SIDES {
        let next = pos.step(side);
        if let Some(level) = level_at(fluid, world, next) {
            nearest = nearest.min(distance(fluid, world, next, level));
            sources += usize::from(level == SOURCE);
        }
    }
    if fluid.renews && sources >= RENEWING {
        // Not in the air, where it runs down instead.
        let rests = world.get(pos.step(Direction::Down)).is_none_or(|below| {
            level_of(fluid, world, below) == Some(SOURCE) || world.blocks.props(below).collision
        });
        if rests {
            return Some(SOURCE);
        }
    }
    if level_at(fluid, world, pos.step(Direction::Up)).is_some() {
        return Some(1);
    }
    (nearest < LAST).then_some(nearest + 1)
}

/// The sides on which the nearest place to go down is, or all if there is none within [`REACH`].
fn ways_down(fluid: &Fluid, world: &Surroundings, pos: BlockPos) -> u8 {
    const WIDTH: i32 = 2 * REACH + 1;
    /// The blocks at most `REACH` steps away, and one.
    const CELLS: usize = (2 * REACH * (REACH + 1) + 1) as usize;
    let index = |x: i32, z: i32| ((z + REACH) * WIDTH + x + REACH) as usize;
    // By which sides each block is reached in the fewest steps, and in how many.
    let mut sides = [0_u8; (WIDTH * WIDTH) as usize];
    let mut steps = [0_u8; (WIDTH * WIDTH) as usize];
    let mut found = [(0_i32, 0_i32); CELLS];
    let mut len = 1;
    let mut layer = 0..1;
    for step in 1..=REACH as u8 {
        let mut down = 0;
        for i in layer.clone() {
            let (x, z) = found[i];
            for (bit, side) in SIDES.iter().enumerate() {
                let (dx, _, dz) = side.offset();
                let (nx, nz) = (x + dx, z + dz);
                let n = index(nx, nz);
                let by = if step == 1 {
                    1 << bit
                } else {
                    sides[index(x, z)]
                };
                if (nx, nz) == (0, 0) || (steps[n] != 0 && steps[n] != step) {
                    continue;
                }
                let next = BlockPos::new(pos.x + nx, pos.y, pos.z + nz);
                if steps[n] == 0 {
                    let passes = world.get(next).is_some_and(|state| {
                        takes(world, state) || level_of(fluid, world, state).unwrap_or(0) > SOURCE
                    });
                    if !passes {
                        continue;
                    }
                    steps[n] = step;
                    found[len] = (nx, nz);
                    len += 1;
                }
                sides[n] |= by;
            }
        }
        layer = layer.end..len;
        for &(x, z) in &found[layer.clone()] {
            let below = BlockPos::new(pos.x + x, pos.y - 1, pos.z + z);
            let goes_down = world.get(below).is_some_and(|state| {
                takes(world, state) || level_of(fluid, world, state).is_some()
            });
            if goes_down {
                down |= sides[index(x, z)];
            }
        }
        if down != 0 {
            return down;
        }
    }
    ALL_SIDES
}

/// Lets a fluid that flows on the four sides of the block below `pos` hear that `pos` has changed:
/// how near the block below is to its source goes by whether there is more of it above, see
/// [`distance`]. Sources need not hear of it, as nothing around them changes what they are. So the
/// lakes that came with the terrain still lie still.
pub(super) fn tell_beside_below(world: &mut Surroundings, pos: BlockPos) {
    let below = pos.step(Direction::Down);
    for side in SIDES {
        let beside = below.step(side);
        let flows = world.get(beside).is_some_and(|state| {
            let props = world.blocks.props(state);
            props.shape == Shape::Fluid && props.level != SOURCE
        });
        if flows {
            world.tell(beside);
        }
    }
}

/// Whether the fluid touches the one that turns it to stone.
fn hardens(fluid: &Fluid, world: &Surroundings, pos: BlockPos) -> bool {
    fluid.hardens.is_some_and(|hardens| {
        let is_other = |state| world.blocks.block_of(state) == hardens.by;
        (Direction::ALL.iter()).any(|&side| world.get(pos.step(side)).is_some_and(is_other))
    })
}

impl Behaviour for Fluid {
    fn on_neighbour_changed(&self, world: &mut Surroundings, pos: BlockPos, _: BlockState) {
        let now = hardens(self, world, pos);
        let delay = if now { 1 } else { u32::from(self.ticks) };
        world.wake(pos, delay, PRIORITY);
    }

    fn on_scheduled(&self, world: &mut Surroundings, pos: BlockPos, state: BlockState) {
        let mut level = world.blocks.props(state).level;
        if let Some(stone) = self.hardens.filter(|_| hardens(self, world, pos)) {
            let source = level == SOURCE;
            world.set(pos, if source { stone.source } else { stone.flowing });
            return;
        }
        if level != SOURCE {
            let Some(fed) = fed_level(self, world, pos) else {
                world.set(pos, BlockState::AIR);
                return;
            };
            if fed != level {
                world.set(pos, self.levels[usize::from(fed)]);
                // It is running dry, and must not run on. It will be woken again for the change.
                if fed > level {
                    return;
                }
                level = fed;
            }
        }

        let below = pos.step(Direction::Down);
        if takes_at(world, below) {
            world.set(below, self.levels[1]);
            return;
        }
        if level != SOURCE && level_at(self, world, below).is_some() {
            return;
        }
        let next = distance(self, world, pos, level) + 1;
        if next > LAST || !SIDES.iter().any(|&side| takes_at(world, pos.step(side))) {
            return;
        }
        let ways = ways_down(self, world, pos);
        for (bit, side) in SIDES.iter().enumerate() {
            let to = pos.step(*side);
            if ways & (1 << bit) != 0 && takes_at(world, to) {
                world.set(to, self.levels[usize::from(next)]);
            }
        }
    }
}

/// The place, the level there and the one that it should have, if the rules say otherwise. A fluid
/// that should have turned to stone, or be gone, should have none.
#[cfg(test)]
pub(super) fn wrong(world: &Surroundings, pos: BlockPos) -> Option<(BlockPos, u8, Option<u8>)> {
    let state = world.get(pos)?;
    let Some(outcrop_content::Behaviour::Fluid(fluid)) = world.blocks.behaviour(state) else {
        return None;
    };
    let level = world.blocks.props(state).level;
    let should = if hardens(fluid, world, pos) {
        None
    } else if level == SOURCE {
        Some(SOURCE)
    } else {
        fed_level(fluid, world, pos)
    };
    (should != Some(level)).then_some((pos, level, should))
}
