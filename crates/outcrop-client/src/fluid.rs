//! Where the fluid around the eye is open above, and how much light comes from there.
//!
//! What lies over the eye alone does not say that: one block in the sea is no surface, and a few
//! steps into a cave it is not yet dark. So this looks for the nearest place where the fluid has
//! nothing at all over it, along ways through the fluid. All that comes of it changes evenly while
//! the eye moves.

use outcrop_content::{BlockRegistry, Shape};
use outcrop_types::{BlockId, BlockPos, BlockState};

/// How many blocks to go at most. From there on no light comes in.
const REACH: usize = 8;
/// From here on, what is over the surface begins to go under in the fog, as if the surface were
/// higher. Once it is out of reach it can make no difference.
const CLEAR: f64 = 4.0;
/// How much higher the surface is where nothing is open: more than one can see through.
const FAR: f64 = 32.0;
/// Two blocks in the middle, between which the eye is, and what is in reach of them.
const SIZE: usize = 2 * REACH + 2;
/// How far up a fluid is followed.
const HIGHEST: i32 = 64;

/// What is known of a block: whether it is of the fluid, and if that is open above, how much light
/// comes from the sky there.
const UNKNOWN: u8 = 0;
const OTHER: u8 = 1;
const CLOSED: u8 = 2;
const OPEN: u8 = 3;

/// What the search reads of a world.
pub(crate) trait Blocks {
    /// `None` where nothing is known.
    fn block(&self, pos: BlockPos) -> Option<BlockState>;
    fn sky_light(&self, pos: BlockPos) -> u8;
}

/// The way from a block to where its fluid is open above.
#[derive(Clone, Copy, Debug)]
struct Way {
    /// [`REACH`] if there is none.
    steps: usize,
    /// The highest block of the fluid there.
    top: Option<BlockPos>,
    /// What is left of the light of all such places, 0 to 1.
    light: f64,
}

/// The same for the eye.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Opening {
    pub steps: f64,
    pub top: Option<BlockPos>,
    pub light: f64,
}

impl Opening {
    /// How much higher than it is the surface seems.
    pub fn lift(&self) -> f64 {
        let beyond = ((self.steps - CLEAR) / (REACH as f64 - CLEAR)).max(0.0);
        FAR * beyond * beyond
    }
}

/// Finds the [`Opening`]. Remembers it for as long as the eye stays between the same blocks and
/// nothing changes there.
#[derive(Debug, Default)]
pub(crate) struct Openings {
    /// For which blocks the ways are.
    of: Option<(BlockPos, BlockId)>,
    ways: [Option<Way>; 8],
    known: Vec<u8>,
    /// A bit for each of the 8 blocks that the search has come from.
    seen: Vec<u8>,
    /// Places in the window.
    queue: Vec<[usize; 3]>,
}

impl Openings {
    /// The world is no longer what it was between two places, both included. Has to be called for
    /// every change of blocks and light.
    pub fn changed(&mut self, low: BlockPos, high: BlockPos) {
        let is_seen = self.of.is_some_and(|(corner, _)| {
            let beside = |at: i32, low: i32, high: i32| {
                low <= at + REACH as i32 + 1 && high >= at - REACH as i32
            };
            beside(corner.x, low.x, high.x)
                && beside(corner.z, low.z, high.z)
                // Up to the block over the highest fluid.
                && beside(corner.y, low.y - HIGHEST - 1, high.y)
        });
        if is_seen {
            self.of = None;
        }
    }

    /// For an eye that is `part` of the way from the middle of the block at `corner` to that of the
    /// one after it on each axis. `None` if none of these
    /// blocks is of the fluid `kind`.
    pub fn around(
        &mut self,
        registry: &BlockRegistry,
        world: &impl Blocks,
        kind: BlockId,
        (corner, part): (BlockPos, [f64; 3]),
    ) -> Option<Opening> {
        if self.of != Some((corner, kind)) {
            self.of = Some((corner, kind));
            self.known.clear();
            self.known.resize(SIZE.pow(3), UNKNOWN);
            self.seen.clear();
            self.seen.resize(SIZE.pow(3), 0);
            for i in 0..8 {
                let search = Search {
                    registry,
                    world,
                    kind,
                    corner,
                };
                self.ways[i] = self.way(&search, i);
            }
        }
        let mut sum = Opening {
            steps: 0.0,
            top: None,
            light: 0.0,
        };
        let (mut total, mut nearest) = (0.0, (usize::MAX, 0.0));
        for (i, way) in self.ways.iter().enumerate() {
            let Some(way) = way else {
                continue;
            };
            let weight: f64 = (0..3)
                .map(|axis| {
                    if i >> axis & 1 == 1 {
                        part[axis]
                    } else {
                        1.0 - part[axis]
                    }
                })
                .product();
            total += weight;
            sum.steps += weight * way.steps as f64;
            sum.light += weight * way.light;
            let better = way.steps < nearest.0 || way.steps == nearest.0 && weight > nearest.1;
            if way.top.is_some() && better {
                nearest = (way.steps, weight);
                sum.top = way.top;
            }
        }
        (total > 0.0).then(|| Opening {
            steps: sum.steps / total,
            light: sum.light / total,
            ..sum
        })
    }

    /// The way from the block `start` of the 8, going one step further at a time.
    fn way(&mut self, search: &Search<'_, impl Blocks>, start: usize) -> Option<Way> {
        let first = [0, 1, 2].map(|axis| REACH + (start >> axis & 1));
        if search.look(&mut self.known, first) == OTHER {
            return None;
        }
        let mut way = Way {
            steps: REACH,
            top: None,
            light: 0.0,
        };
        self.queue.clear();
        self.queue.push(first);
        self.seen[index(first)] |= 1 << start;
        let mut from = 0;
        for steps in 0..REACH {
            let left = 1.0 - steps as f64 / REACH as f64;
            // The rest would add nothing.
            if way.top.is_some() && left <= way.light || from == self.queue.len() {
                break;
            }
            let to = self.queue.len();
            for i in from..to {
                let at = self.queue[i];
                let here = self.known[index(at)];
                if here >= OPEN {
                    let light = f64::from(here - OPEN) / 15.0;
                    way.light = way.light.max(light - (1.0 - left));
                    if way.top.is_none() {
                        way.steps = steps;
                        way.top = Some(search.top(search.pos(at)));
                    }
                }
                for axis in 0..3 {
                    for next in [at[axis].checked_sub(1), Some(at[axis] + 1)] {
                        let Some(next) = next.filter(|&next| next < SIZE) else {
                            continue;
                        };
                        let mut beside = at;
                        beside[axis] = next;
                        let seen = &mut self.seen[index(beside)];
                        if *seen >> start & 1 == 1 {
                            continue;
                        }
                        *seen |= 1 << start;
                        if search.look(&mut self.known, beside) != OTHER {
                            self.queue.push(beside);
                        }
                    }
                }
            }
            from = to;
        }
        Some(way)
    }
}

fn index([x, y, z]: [usize; 3]) -> usize {
    (y * SIZE + z) * SIZE + x
}

struct Search<'a, W> {
    registry: &'a BlockRegistry,
    world: &'a W,
    kind: BlockId,
    corner: BlockPos,
}

impl<W: Blocks> Search<'_, W> {
    fn pos(&self, at: [usize; 3]) -> BlockPos {
        let [x, y, z] = at.map(|c| c as i32 - REACH as i32);
        BlockPos::new(self.corner.x + x, self.corner.y + y, self.corner.z + z)
    }

    fn is_fluid(&self, pos: BlockPos) -> bool {
        let props = self
            .world
            .block(pos)
            .map(|state| self.registry.props(state));
        props.is_some_and(|p| p.block == self.kind && p.shape == Shape::Fluid)
    }

    /// The highest block of the fluid over one of it.
    fn top(&self, pos: BlockPos) -> BlockPos {
        let above = (1..=HIGHEST).map(|up| BlockPos::new(pos.x, pos.y + up, pos.z));
        above
            .take_while(|&pos| self.is_fluid(pos))
            .last()
            .unwrap_or(pos)
    }

    /// Finds out about a block, and at once about all of the fluid over it.
    fn look(&self, known: &mut [u8], at: [usize; 3]) -> u8 {
        if known[index(at)] != UNKNOWN {
            return known[index(at)];
        }
        let pos = self.pos(at);
        if !self.is_fluid(pos) {
            known[index(at)] = OTHER;
            return OTHER;
        }
        // What is over it is over all of the fluid below, so each column is gone up only once.
        let mut top = pos;
        let mut from_above = None;
        for up in 1..=HIGHEST {
            let next = BlockPos::new(pos.x, pos.y + up, pos.z);
            let level = at[1] + up as usize;
            let seen = if level < SIZE {
                known[index([at[0], level, at[2]])]
            } else {
                UNKNOWN
            };
            if seen >= CLOSED {
                from_above = Some(seen);
                break;
            }
            if seen == OTHER || !self.is_fluid(next) {
                break;
            }
            top = next;
        }
        let over = BlockPos::new(top.x, top.y + 1, top.z);
        // By the same rule as `FluidSurface::open`, or the surface would jump where they differ.
        let what = from_above.unwrap_or_else(|| {
            let is_closed = self.world.block(over).is_some_and(|state| {
                let props = self.registry.props(state);
                props.shape != Shape::None && props.block != self.kind
            });
            if is_closed {
                CLOSED
            } else {
                OPEN + self.world.sky_light(over).min(15)
            }
        });
        for up in 0..=(top.y - pos.y) as usize {
            if at[1] + up < SIZE {
                known[index([at[0], at[1] + up, at[2]])] = what;
            }
        }
        what
    }
}
