use std::ops::Range;

use glam::DVec3;
use outcrop_types::{Direction, SECTION_SIZE, SectionPos};

use crate::Frustum;

/// The order in which a section's quads lie in the buffer. An eye outside the section sees one
/// direction of each axis, and here most of those triples are neighbours, so that one draw
/// covers them.
pub(super) const ORDER: [Direction; 6] = [
    Direction::Down,
    Direction::West,
    Direction::North,
    Direction::Up,
    Direction::East,
    Direction::South,
];

/// Quads that face away are drawn all the same if there are no more than this between two ranges
/// that are visible. On an M4 Pro another draw takes the CPU some 65 ns and a hidden quad the GPU
/// some 2 ns. That is even at 32, but the CPU has less time to spare.
const BRIDGE: u32 = 64;

/// The directions, as bits of [`ORDER`], whose faces in `section` can be seen from `eye`.
/// Never leaves out one that can.
#[inline]
pub(super) fn facing(eye: DVec3, section: SectionPos) -> u8 {
    let min = section.origin().min_corner();
    let max = min + DVec3::splat(f64::from(SECTION_SIZE));
    // Faces along +X lie between `min.x + 1` and `max.x`, and are seen from a greater x.
    let flags = [
        eye.y < max.y,
        eye.x < max.x,
        eye.z < max.z,
        eye.y > min.y,
        eye.x > min.x,
        eye.z > min.z,
    ];
    flags
        .iter()
        .enumerate()
        .map(|(i, &seen)| u8::from(seen) << i)
        .sum()
}

/// The ranges of quads to draw for the directions in `facing`. `ends` holds where each direction
/// of [`ORDER`] ends, and the first starts at `start`.
#[inline]
pub(super) fn runs(start: u32, ends: &[u32; 6], facing: u8, mut draw: impl FnMut(Range<u32>)) {
    let mut run = start..start;
    let mut from = start;
    for (i, &to) in ends.iter().enumerate() {
        if facing >> i & 1 == 1 && to > from {
            if run.is_empty() {
                run = from..to;
            } else if from - run.end <= BRIDGE {
                run.end = to;
            } else {
                draw(std::mem::replace(&mut run, from..to));
            }
        }
        from = to;
    }
    if !run.is_empty() {
        draw(run);
    }
}

/// Fills `order` with the sections that `frustum` sees, nearest first. The lower half of each
/// entry is an index into `sections`.
pub(super) fn visible(
    sections: &[SectionPos],
    eye: DVec3,
    frustum: &Frustum,
    order: &mut Vec<u64>,
) {
    const HALF: DVec3 = DVec3::splat(SECTION_SIZE as f64 / 2.0);
    order.clear();
    for (i, &section) in sections.iter().enumerate() {
        if frustum.sees_section(section) {
            let middle = section.origin().min_corner() + HALF;
            // The bits of positive floats sort like the numbers.
            let distance = (middle - eye).length_squared() as f32;
            order.push(u64::from(distance.to_bits()) << 32 | i as u64);
        }
    }
    order.sort_unstable();
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::Camera;

    fn bit(direction: Direction) -> u8 {
        1 << ORDER.iter().position(|d| *d == direction).unwrap()
    }

    proptest! {
        /// Every face of every block in the section, by the definition of facing.
        #[test]
        fn no_face_that_can_be_seen_is_left_out(
            eye in prop::array::uniform3(-80.0_f64..80.0),
            section in prop::array::uniform3(-2..2_i32),
        ) {
            let section = SectionPos::new(section[0], section[1], section[2]);
            let facing = facing(DVec3::from(eye), section);
            let min = section.origin().min_corner();
            for face in Direction::ALL {
                let axis = face.axis() as usize;
                let sees = |block: i32| {
                    let plane = min[axis] + f64::from(block) + f64::from(face.is_positive());
                    if face.is_positive() { eye[axis] > plane } else { eye[axis] < plane }
                };
                if (0..32).any(sees) {
                    prop_assert!(facing & bit(face) != 0, "{:?}", face);
                }
                // One block outside, the opposite face is really dropped.
                let outside = if face.is_positive() {
                    eye[axis] < min[axis]
                } else {
                    eye[axis] > min[axis] + 32.0
                };
                prop_assert!(!outside || facing & bit(face) == 0, "{:?}", face);
            }
        }

        #[test]
        fn runs_cover_what_faces_the_eye_and_little_else(
            start in 0_u32..1000,
            counts in prop::array::uniform6(prop_oneof![Just(0_u32), 1..2 * BRIDGE, 200..5000_u32]),
            facing in 0_u8..64,
        ) {
            let mut end = start;
            let ends = counts.map(|count| {
                end += count;
                end
            });
            let mut drawn = vec![];
            runs(start, &ends, facing, |run| drawn.push(run));

            let mut from = start;
            for (i, to) in ends.into_iter().enumerate() {
                if facing >> i & 1 == 1 && to > from {
                    let whole = |run: &Range<u32>| run.start <= from && to <= run.end;
                    prop_assert_eq!(drawn.iter().filter(|run| whole(run)).count(), 1);
                }
                from = to;
            }
            // In order, apart, and starting and ending with quads that face the eye.
            prop_assert!(drawn.windows(2).all(|w| w[1].start - w[0].end > BRIDGE));
            let total: u32 = drawn.iter().map(|run| run.end - run.start).sum();
            let facing_quads: u32 =
                (0..6).filter(|i| facing >> i & 1 == 1).map(|i| counts[i]).sum();
            prop_assert!(total >= facing_quads);
            prop_assert!(total - facing_quads <= 5 * BRIDGE);
            prop_assert_eq!(drawn.is_empty(), facing_quads == 0);
        }
    }

    #[test]
    fn sections_come_nearest_first_and_only_from_the_frustum() {
        let camera = Camera {
            position: DVec3::new(16.0, 16.0, 16.0),
            yaw: 0.0,
            pitch: 0.0,
            fov_y: 1.0,
            aspect: 1.0,
        };
        let sections = [-3, 2, -1, 0, -2].map(|z| SectionPos::new(0, 0, z));
        let mut order = vec![7; 3];
        visible(&sections, camera.position, &camera.frustum(), &mut order);
        // The one behind is missing.
        let order: Vec<_> = order.iter().map(|entry| *entry as u32).collect();
        assert_eq!(order, [3, 2, 4, 0]);
    }
}
