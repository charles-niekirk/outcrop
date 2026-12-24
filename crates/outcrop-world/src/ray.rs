use glam::DVec3;
use outcrop_types::{BlockPos, Direction};

/// Where a [`raycast`] ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub pos: BlockPos,
    /// The side the ray came in through. If it started inside the block, the side that most
    /// faces back along the ray.
    pub face: Direction,
    /// Blocks from the origin to the point of entry. Zero if the ray started inside.
    pub distance: f64,
}

/// One axis of the walk.
#[derive(Clone, Copy)]
struct Axis {
    origin: f64,
    dir: f64,
    /// The voxel the ray is in.
    voxel: i32,
    /// The way to the next voxel.
    step: Direction,
}

impl Axis {
    /// Distance along the ray to the next voxel on this axis.
    ///
    /// Worked out from the voxel each time. Adding up steps instead would drift on long rays.
    fn next(&self) -> f64 {
        if self.dir > 0.0 {
            (f64::from(self.voxel) + 1.0 - self.origin) / self.dir
        } else if self.dir < 0.0 {
            (f64::from(self.voxel) - self.origin) / self.dir
        } else {
            f64::INFINITY
        }
    }
}

/// Walks along a ray and returns the first block for which `hit` is true.
///
/// `hit` sees every voxel the ray passes through once, nearest first, beginning with the one
/// that contains `origin`. The walk ends after `max` blocks. `dir` need not be normalised; the
/// result is `None` if it is zero, or if any input is not a usable number. That includes a `dir` so
/// short or long that its squared length leaves the range of `f64`, such as 1e-200 or 1e160.
///
/// A voxel owns its lower faces, as in [`BlockPos::containing`]: a ray running along an edge
/// stays in one row of voxels. One that crosses an edge exactly also visits a voxel beside it
/// (stepping on X before Y before Z), so it cannot slip between two blocks that meet there.
pub fn raycast(
    origin: DVec3,
    dir: DVec3,
    max: f64,
    mut hit: impl FnMut(BlockPos) -> bool,
) -> Option<RayHit> {
    let dir = dir.try_normalize()?;
    let start = BlockPos::containing(origin);
    // Not true for NaN, infinities and points further out than block positions reach.
    if start.min_corner() != origin.floor() || max.is_nan() || max < 0.0 {
        return None;
    }

    let axis = |origin, dir, voxel, back, forth| Axis {
        origin,
        dir,
        voxel,
        step: if dir > 0.0 { forth } else { back },
    };
    let mut axes = [
        axis(origin.x, dir.x, start.x, Direction::West, Direction::East),
        axis(origin.y, dir.y, start.y, Direction::Down, Direction::Up),
        axis(origin.z, dir.z, start.z, Direction::North, Direction::South),
    ];

    let mut main = axes[0];
    for axis in &axes[1..] {
        if axis.dir.abs() > main.dir.abs() {
            main = *axis;
        }
    }
    let mut face = main.step.opposite();
    let mut distance = 0.0;
    loop {
        let pos = BlockPos::new(axes[0].voxel, axes[1].voxel, axes[2].voxel);
        if hit(pos) {
            return Some(RayHit {
                pos,
                face,
                distance,
            });
        }
        let next = axes.each_ref().map(Axis::next);
        let nearest = if next[0] <= next[1] && next[0] <= next[2] {
            0
        } else if next[1] <= next[2] {
            1
        } else {
            2
        };
        distance = next[nearest];
        if distance > max {
            return None;
        }
        let axis = &mut axes[nearest];
        let forward = if axis.dir > 0.0 { 1 } else { -1 };
        // `None` at the edge of what a block position can hold.
        axis.voxel = axis.voxel.checked_add(forward)?;
        face = axis.step.opposite();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Every voxel visited, with the face and distance of entry.
    fn walk(origin: DVec3, dir: DVec3, max: f64) -> Vec<RayHit> {
        let mut seen = Vec::new();
        raycast(origin, dir, max, |pos| {
            seen.push(pos);
            false
        });
        // Stopping at the n-th voxel must not change the way there.
        (0..seen.len())
            .map(|n| {
                let mut calls = 0;
                let hit = raycast(origin, dir, max, |_| {
                    calls += 1;
                    calls > n
                })
                .unwrap();
                assert_eq!(hit.pos, seen[n]);
                hit
            })
            .collect()
    }

    fn positions(origin: DVec3, dir: DVec3, max: f64) -> Vec<(i32, i32, i32)> {
        walk(origin, dir, max)
            .iter()
            .map(|hit| (hit.pos.x, hit.pos.y, hit.pos.z))
            .collect()
    }

    #[test]
    fn hits_the_face_it_came_through() {
        let block = BlockPos::new(-4, -7, -10);
        let centre = block.min_corner() + 0.5;
        for face in Direction::ALL {
            let (x, y, z) = face.offset();
            let out = DVec3::new(f64::from(x), f64::from(y), f64::from(z));
            let hit = raycast(centre + out * 3.0, -out * 0.1, 5.0, |pos| pos == block).unwrap();
            assert_eq!((hit.pos, hit.face, hit.distance), (block, face, 2.5));
        }
    }

    #[test]
    fn starting_inside_a_block() {
        let origin = DVec3::new(-0.5, 0.5, 0.5);
        let hit = raycast(origin, DVec3::new(0.1, -3.0, 1.0), 0.0, |_| true).unwrap();
        assert_eq!(hit.pos, BlockPos::new(-1, 0, 0));
        assert_eq!((hit.face, hit.distance), (Direction::Up, 0.0));
    }

    #[test]
    fn the_end_of_the_ray_is_exact() {
        let origin = DVec3::new(0.5, 0.5, 0.5);
        assert_eq!(walk(origin, DVec3::X, 2.5).len(), 4);
        assert_eq!(walk(origin, DVec3::X, 2.49).len(), 3);
        assert_eq!(walk(origin, DVec3::X, 0.0).len(), 1);
    }

    #[test]
    fn along_an_edge_it_stays_in_one_row() {
        let corner = DVec3::new(-2.0, -3.0, -4.0);
        assert_eq!(
            positions(corner, DVec3::X, 2.0),
            [(-2, -3, -4), (-1, -3, -4), (0, -3, -4)]
        );
        // The start lies on the border and belongs to the voxel above it.
        assert_eq!(
            positions(corner, DVec3::NEG_X, 1.5),
            [(-2, -3, -4), (-3, -3, -4), (-4, -3, -4)]
        );
    }

    #[test]
    fn through_an_edge_it_cannot_slip_between_blocks() {
        let diagonal = DVec3::new(1.0, 0.0, 1.0);
        assert_eq!(
            positions(DVec3::new(-1.5, 0.5, -1.5), diagonal, 2.2),
            [(-2, 0, -2), (-1, 0, -2), (-1, 0, -1), (0, 0, -1), (0, 0, 0)]
        );
        let corner = positions(DVec3::splat(0.5), DVec3::NEG_ONE, 1.0);
        assert_eq!(corner, [(0, 0, 0), (-1, 0, 0), (-1, -1, 0), (-1, -1, -1)]);
    }

    #[test]
    fn unusable_input_is_a_miss() {
        let nan = f64::NAN;
        let always = |_| true;
        assert_eq!(raycast(DVec3::ZERO, DVec3::ZERO, 5.0, always), None);
        assert_eq!(raycast(DVec3::ZERO, DVec3::splat(nan), 5.0, always), None);
        assert_eq!(raycast(DVec3::splat(nan), DVec3::X, 5.0, always), None);
        assert_eq!(raycast(DVec3::INFINITY, DVec3::X, 5.0, always), None);
        assert_eq!(raycast(DVec3::splat(1e10), DVec3::X, 5.0, always), None);
        assert_eq!(raycast(DVec3::ZERO, DVec3::X, nan, always), None);
        assert_eq!(raycast(DVec3::ZERO, DVec3::X, -1.0, always), None);
        // Runs into the end of the coordinates instead of overflowing.
        let edge = DVec3::new(f64::from(i32::MAX), 0.0, 0.0);
        assert_eq!(raycast(edge, DVec3::X, f64::INFINITY, |_| false), None);
    }

    /// Where the ray enters and leaves a voxel, by clipping it against the voxel's three slabs.
    fn overlap(pos: BlockPos, origin: DVec3, dir: DVec3, max: f64) -> (f64, f64) {
        let low = pos.min_corner();
        let (mut enter, mut leave) = (0.0_f64, max);
        for axis in 0..3 {
            if dir[axis] == 0.0 {
                if origin[axis] < low[axis] || origin[axis] >= low[axis] + 1.0 {
                    return (1.0, 0.0);
                }
            } else {
                let a = (low[axis] - origin[axis]) / dir[axis];
                let b = (low[axis] + 1.0 - origin[axis]) / dir[axis];
                enter = enter.max(a.min(b));
                leave = leave.min(a.max(b));
            }
        }
        (enter, leave)
    }

    /// Often a whole or half number, so that rays meet edges and corners exactly.
    fn coordinate(range: std::ops::Range<i32>) -> impl Strategy<Value = f64> {
        let exact = (range.start * 2..range.end * 2).prop_map(|n| f64::from(n) / 2.0);
        prop_oneof![f64::from(range.start)..f64::from(range.end), exact]
    }

    fn vector(range: std::ops::Range<i32>) -> impl Strategy<Value = DVec3> {
        let one = || coordinate(range.clone());
        (one(), one(), one()).prop_map(|(x, y, z)| DVec3::new(x, y, z))
    }

    proptest! {
        #[test]
        fn matches_clipping_every_voxel(
            origin in vector(-3..3), dir in vector(-2..2), max in 0.0..6.0_f64
        ) {
            const EPS: f64 = 1e-9;
            prop_assume!(dir.length() > 1e-3);
            let hits = walk(origin, dir, max);
            let dir = dir.normalize();

            prop_assert_eq!(hits[0].pos, BlockPos::containing(origin));
            for pair in hits.windows(2) {
                // One step at a time, forwards, through the face that is reported.
                prop_assert_eq!(pair[1].pos.step(pair[1].face), pair[0].pos);
                prop_assert!(pair[1].distance >= pair[0].distance);
                let (x, y, z) = pair[1].face.offset();
                let out = DVec3::new(f64::from(x), f64::from(y), f64::from(z));
                prop_assert!(out.dot(dir) < 0.0);
            }
            for hit in &hits {
                let (enter, leave) = overlap(hit.pos, origin, dir, max);
                prop_assert!(enter <= leave + EPS, "{hit:?} is not on the ray");
                prop_assert!((hit.distance - enter).abs() < EPS, "{hit:?} entered at {enter}");
            }
            // Steps only go forwards, so nothing can repeat. Now nothing may be missing.
            for x in -11..11 {
                for y in -11..11 {
                    for z in -11..11 {
                        let pos = BlockPos::new(x, y, z);
                        let (enter, leave) = overlap(pos, origin, dir, max);
                        if leave - enter > EPS {
                            prop_assert!(hits.iter().any(|h| h.pos == pos), "missed {pos:?}");
                        }
                    }
                }
            }
        }
    }
}
