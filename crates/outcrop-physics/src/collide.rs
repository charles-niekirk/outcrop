//! Boxes against the boxes of the world, one axis at a time.

use glam::DVec3;
use outcrop_types::BlockPos;

use crate::CollisionWorld;

/// How far a box may reach into another and still only touch it. Positions are sums of floating
/// point numbers, so a body that rests on a face may be a hair inside. All comparisons of faces
/// allow this much, and nothing else does.
pub const EPSILON: f64 = 1.0e-7;

/// A box with faces along the axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: DVec3,
    pub max: DVec3,
}

impl Aabb {
    pub const fn new(min: DVec3, max: DVec3) -> Self {
        Self { min, max }
    }

    #[inline]
    pub fn translated(self, by: DVec3) -> Self {
        Self::new(self.min + by, self.max + by)
    }

    /// Whether the boxes reach into each other. Touching faces do not.
    #[inline]
    pub fn overlaps(&self, other: &Self) -> bool {
        (0..3).all(|axis| self.overlaps_on(other, axis))
    }

    #[inline]
    fn overlaps_on(&self, other: &Self, axis: usize) -> bool {
        self.min[axis] < other.max[axis] - EPSILON && self.max[axis] > other.min[axis] + EPSILON
    }
}

/// The first and last block that a range along one axis reaches into.
#[inline]
fn blocks(from: f64, to: f64) -> std::ops::RangeInclusive<i32> {
    from.floor() as i32..=to.floor() as i32
}

/// Calls `found` with every solid box of the blocks in these ranges, until it returns true.
#[inline]
fn any_solid(
    world: &impl CollisionWorld,
    [x, y, z]: [std::ops::RangeInclusive<i32>; 3],
    mut found: impl FnMut(Aabb) -> bool,
) -> bool {
    for y in y {
        for z in z.clone() {
            for x in x.clone() {
                let pos = BlockPos::new(x, y, z);
                for part in world.cell(pos).solid {
                    if found(part.translated(pos.min_corner())) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn ranges(area: &Aabb) -> [std::ops::RangeInclusive<i32>; 3] {
    [0, 1, 2].map(|axis| blocks(area.min[axis] + EPSILON, area.max[axis] - EPSILON))
}

/// Whether the box reaches into anything solid.
pub fn collides(world: &impl CollisionWorld, area: &Aabb) -> bool {
    any_solid(world, ranges(area), |solid| solid.overlaps(area))
}

/// Whether the box `to` reaches into something solid that the box `from` did not.
pub(crate) fn enters(world: &impl CollisionWorld, from: &Aabb, to: &Aabb) -> bool {
    any_solid(world, ranges(to), |solid| {
        solid.overlaps(to) && !solid.overlaps(from)
    })
}

/// How far of `delta` along one axis the box gets before it meets something. What the box is in
/// already does not stop it, so that a body that got stuck can leave.
pub(crate) fn sweep(world: &impl CollisionWorld, area: &Aabb, axis: usize, delta: f64) -> f64 {
    if delta == 0.0 {
        return 0.0;
    }
    let mut ranges = ranges(area);
    ranges[axis] = if delta > 0.0 {
        blocks(area.max[axis] - EPSILON, area.max[axis] + delta)
    } else {
        blocks(area.min[axis] + delta, area.min[axis] + EPSILON)
    };
    let [a, b] = match axis {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    };
    let mut allowed = delta;
    any_solid(world, ranges, |solid| {
        if area.overlaps_on(&solid, a) && area.overlaps_on(&solid, b) {
            if delta > 0.0 && area.max[axis] <= solid.min[axis] + EPSILON {
                allowed = allowed.min((solid.min[axis] - area.max[axis]).max(0.0));
            } else if delta < 0.0 && area.min[axis] >= solid.max[axis] - EPSILON {
                allowed = allowed.max((solid.max[axis] - area.min[axis]).min(0.0));
            }
        }
        false
    });
    allowed
}

/// How a box moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moved {
    pub delta: DVec3,
    /// For each axis, whether something was in the way.
    pub blocked: [bool; 3],
}

/// Sweeps the box along `delta`, one axis at a time in this order.
pub(crate) fn move_in_order(
    world: &impl CollisionWorld,
    mut area: Aabb,
    delta: DVec3,
    order: [usize; 3],
) -> Moved {
    let mut moved = Moved {
        delta: DVec3::ZERO,
        blocked: [false; 3],
    };
    for axis in order {
        let step = sweep(world, &area, axis, delta[axis]);
        moved.delta[axis] = step;
        moved.blocked[axis] = step != delta[axis];
        let mut by = DVec3::ZERO;
        by[axis] = step;
        area = area.translated(by);
    }
    moved
}

/// Moves the box by `delta` as far as the world allows, sliding along what is in the way. The
/// axis with the most to move goes first.
pub fn move_box(world: &impl CollisionWorld, area: Aabb, delta: DVec3) -> Moved {
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| delta[b].abs().total_cmp(&delta[a].abs()));
    move_in_order(world, area, delta, order)
}

/// Whether there is something to stand on under the box, at most `depth` below it.
pub fn is_supported(world: &impl CollisionWorld, area: &Aabb, depth: f64) -> bool {
    let below = Aabb::new(
        DVec3::new(area.min.x, area.min.y - depth - 2.0 * EPSILON, area.min.z),
        DVec3::new(area.max.x, area.min.y, area.max.z),
    );
    collides(world, &below)
}
