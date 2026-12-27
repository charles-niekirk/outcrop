//! In which order to draw the blended faces of a section: those that are hidden before those that
//! hide them.
//!
//! Every face lies in a box, mostly a flat one. If a plane along the grid separates two of them,
//! the one on the eye's side cannot be hidden by the other. So a plane that no face crosses splits
//! them all: first those beyond it, then those in it, of which none hides another, then those on
//! the eye's side. What is left where there is no such plane is compared in pairs.
//!
//! All that depends only on which side of the planes the eye is, so an order stays right until the
//! eye crosses one.

use std::{cmp::Reverse, collections::BinaryHeap, ops::Range};

/// The lowest and the highest corner of a face, in sixteenths of a block from the section's.
pub(super) type Bounds = [[u16; 3]; 2];

/// Up to this many are compared at once, as looking for a plane takes longer.
const FEW: usize = 8;
/// The most pairs to compare for one section. Beyond that, those further away go first, which is
/// wrong for some that differ much in size.
const MOST_PAIRS: usize = 1 << 14;
/// How long it takes to look at a face for a plane, in pairs.
const LOOK: usize = 8;
/// One more than the highest coordinate in a section.
const ENDS: usize = 32 * 16 + 1;

/// Where the eye may go without a new order: strictly inside, or exactly where it was.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Valid {
    eye: [f64; 3],
    around: [[f64; 2]; 3],
}

impl Valid {
    /// Wherever the eye is.
    pub const ALWAYS: Self = Self {
        eye: [0.0; 3],
        around: [[f64::NEG_INFINITY, f64::INFINITY]; 3],
    };

    pub fn holds(&self, eye: [f64; 3]) -> bool {
        (0..3).all(|i| {
            let [low, high] = self.around[i];
            (low < eye[i] && eye[i] < high) || eye[i] == self.eye[i]
        })
    }

    /// Only on this side of a plane.
    fn end_at(&mut self, axis: usize, plane: f64) {
        let [low, high] = &mut self.around[axis];
        if plane <= self.eye[axis] {
            *low = low.max(plane);
        }
        if plane >= self.eye[axis] {
            *high = high.min(plane);
        }
    }
}

/// Whether all faces lie in one plane along the grid. None hides another then.
pub(super) fn is_flat(faces: &[Bounds]) -> bool {
    lie_in_a_plane(faces.iter())
}

fn lie_in_a_plane<'a>(mut faces: impl Iterator<Item = &'a Bounds>) -> bool {
    let Some(first) = faces.next() else {
        return true;
    };
    let mut flat = [0, 1, 2].map(|i| first[0][i] == first[1][i]);
    for [low, high] in faces {
        for i in 0..3 {
            flat[i] &= low[i] == first[0][i] && high[i] == first[0][i];
        }
        if flat == [false; 3] {
            return false;
        }
    }
    flat != [false; 3]
}

/// Working memory for [`sort`].
#[derive(Debug, Default)]
pub(super) struct Scratch {
    /// What still has to be sorted.
    ranges: Vec<Range<usize>>,
    parted: Vec<u32>,
    /// Distance and index, furthest first.
    far: Vec<(f32, u32)>,
    sides: Vec<Side>,
    /// Faces in the plane that most of them are in, by axis and height.
    planes: Vec<u16>,
    /// Those that are in it, and those that are not.
    flat: Vec<u32>,
    others: Vec<u32>,
    /// Pairs of which the first has to go before the second.
    pairs: Vec<[u32; 2]>,
    /// The second ones, and where those of each first one end.
    after: Vec<u32>,
    ends: Vec<u32>,
    /// How many undrawn ones have to go before each. Also marks those that are done.
    before: Vec<u32>,
    ready: BinaryHeap<Reverse<u32>>,
}

const DONE: u32 = u32::MAX;

/// Fills `order` with the indices of `faces` in the order to draw them for an `eye` in the same
/// units. Returns how long that is right, and about how much work it was, in pairs of faces.
pub(super) fn sort(
    faces: &[Bounds],
    eye: [f64; 3],
    scratch: &mut Scratch,
    order: &mut Vec<u32>,
) -> (Valid, usize) {
    order.clear();
    order.extend(0..faces.len() as u32);
    let mut valid = Valid {
        eye,
        ..Valid::ALWAYS
    };
    let (mut work, mut pairs) = (0, 0);
    scratch.ranges.clear();
    scratch.ranges.push(0..faces.len());
    while let Some(range) = scratch.ranges.pop() {
        let part = &mut order[range.clone()];
        work += LOOK * part.len();
        if lie_in_a_plane(part.iter().map(|&i| &faces[i as usize])) {
            continue;
        }
        let plane = (part.len() > FEW)
            .then(|| find_plane(faces, part))
            .flatten();
        let Some((axis, plane)) = plane else {
            pairs += compare(faces, part, scratch, &mut valid, MOST_PAIRS - pairs);
            continue;
        };
        // Those beyond it, seen from the eye, then those in it.
        let is_above = eye[axis] > f64::from(plane);
        // An eye between the two sides sees none of one through the other, so nothing changes
        // before it reaches the first face of the other side.
        let ends = part.iter().map(|&i| faces[i as usize].map(|end| end[axis]));
        let next = if is_above {
            ends.map(|[_, high]| high)
                .filter(|&high| high <= plane)
                .max()
        } else {
            ends.map(|[low, _]| low).filter(|&low| low >= plane).min()
        };
        valid.end_at(axis, next.unwrap_or(plane).into());
        let place = |&i: &u32| {
            let [low, high] = faces[i as usize].map(|end| end[axis]);
            match (low < plane, high > plane) {
                (false, false) => 1,
                (is_below, _) if is_below == is_above => 0,
                _ => 2,
            }
        };
        scratch.parted.clear();
        let mut ends = [0; 3];
        for (k, end) in ends.iter_mut().enumerate() {
            let those = part.iter().filter(|i| place(i) == k);
            scratch.parted.extend(those);
            *end = range.start + scratch.parted.len();
        }
        part.copy_from_slice(&scratch.parted);
        scratch.ranges.push(range.start..ends[0]);
        scratch.ranges.push(ends[1]..ends[2]);
    }
    (valid, work + pairs)
}

/// A plane that no face crosses and that has some on both sides, or in it and on one side. The one
/// that is the most in the middle.
fn find_plane(faces: &[Bounds], part: &[u32]) -> Option<(usize, u16)> {
    const WORDS: usize = ENDS.div_ceil(64);
    // A bit for each plane that a face crosses.
    let mut crossed = [[0_u64; WORDS]; 3];
    let (mut least, mut most) = ([u16::MAX; 3], [0; 3]);
    for &i in part {
        let [low, high] = faces[i as usize];
        for axis in 0..3 {
            least[axis] = least[axis].min(low[axis]);
            most[axis] = most[axis].max(high[axis]);
            let (from, to) = (usize::from(low[axis]) + 1, usize::from(high[axis]));
            if from >= to {
                continue;
            }
            // From `from` up to, but without `to`.
            for (word, bits) in crossed[axis].iter_mut().enumerate().take((to - 1) / 64 + 1) {
                let start = 64 * word;
                if start + 64 > from {
                    let first = u64::MAX << from.saturating_sub(start);
                    let last = u64::MAX >> (start + 64).saturating_sub(to);
                    *bits |= first & last;
                }
            }
        }
    }
    let mut best: Option<(u16, usize, u16)> = None;
    for axis in 0..3 {
        let (low, high) = (least[axis], most[axis]);
        let free = |&at: &u16| crossed[axis][usize::from(at) / 64] >> (at % 64) & 1 == 0;
        let middle = low + (high - low) / 2;
        let below = (low + 1..=middle).rev().find(free);
        let above = (middle + 1..high).find(free);
        for at in below.into_iter().chain(above) {
            let share = (at - low).min(high - at);
            if best.is_none_or(|(most, ..)| share > most) {
                best = Some((share, axis, at));
            }
        }
    }
    let best = best.map(|(_, axis, at)| (axis, at));
    best.or_else(|| {
        // At the very end, if there are faces in the plane.
        let ends = (0..3).flat_map(|axis| [(axis, least[axis]), (axis, most[axis])]);
        let mut ends = ends.filter(|&(axis, at)| {
            (part.iter()).any(|&i| faces[i as usize].iter().all(|end| end[axis] == at))
        });
        ends.next()
    })
}

/// Sorts by comparing each with each, except those in the plane that most of them are in. Returns
/// how many pairs that were, at most `limit`: with more, the order goes by distance alone.
fn compare(
    faces: &[Bounds],
    part: &mut [u32],
    scratch: &mut Scratch,
    valid: &mut Valid,
    limit: usize,
) -> usize {
    let eye = valid.eye;
    let far = &mut scratch.far;
    far.clear();
    far.extend(part.iter().map(|&i| {
        let [low, high] = &faces[i as usize];
        let along = |k: usize| f64::from(low[k] + high[k]) / 2.0 - eye[k];
        let distance: f64 = [0, 1, 2].map(along).iter().map(|d| d * d).sum();
        (distance as f32, i)
    }));
    // The index makes the order the same everywhere.
    far.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    for (at, &(_, i)) in part.iter_mut().zip(&*far) {
        *at = i;
    }

    // From here on, faces are numbered as in `far`.
    let common = if part.len() > FEW {
        fullest_plane(faces, part, &mut scratch.planes)
    } else {
        None
    };
    let (flat, others) = (&mut scratch.flat, &mut scratch.others);
    flat.clear();
    others.clear();
    for (i, &face) in (0..).zip(&*part) {
        let in_plane = |(axis, at)| {
            faces[face as usize]
                .iter()
                .all(|end: &[u16; 3]| end[axis] == at)
        };
        if common.is_some_and(in_plane) {
            flat.push(i);
        } else {
            others.push(i);
        }
    }
    let count = others.len() * flat.len() + others.len() * others.len() / 2;
    if count > limit {
        let nearest = far.last().map_or(0.0, |&(distance, _)| f64::from(distance));
        // A block, and more from further away.
        let step = 16.0_f64.max(nearest.sqrt() / 8.0);
        for (axis, at) in eye.into_iter().enumerate() {
            valid.end_at(axis, at - step);
            valid.end_at(axis, at + step);
        }
        return 0;
    }

    let sides = &mut scratch.sides;
    sides.clear();
    sides.extend(part.iter().map(|&i| Side::new(&faces[i as usize], eye)));
    let pairs = &mut scratch.pairs;
    pairs.clear();
    for (n, &i) in others.iter().enumerate() {
        let one = &sides[i as usize];
        for &j in others[n + 1..].iter().chain(&*flat) {
            let other = &sides[j as usize];
            match (one.can_hide(other), other.can_hide(one)) {
                (true, false) => pairs.push([j, i]),
                (false, true) => pairs.push([i, j]),
                // Neither hides the other, or their boxes overlap. Then the further one goes first
                // by itself.
                _ => {}
            }
        }
    }

    // The pairs by their first ones.
    let (before, ends, after) = (&mut scratch.before, &mut scratch.ends, &mut scratch.after);
    before.clear();
    before.resize(sides.len(), 0);
    ends.clear();
    ends.resize(sides.len() + 1, 0);
    for &[first, second] in &*pairs {
        before[second as usize] += 1;
        ends[first as usize + 1] += 1;
    }
    for i in 1..ends.len() {
        ends[i] += ends[i - 1];
    }
    after.clear();
    after.resize(pairs.len(), 0);
    for &[first, second] in &*pairs {
        let at = &mut ends[first as usize];
        after[*at as usize] = second;
        *at += 1;
    }

    let ready = &mut scratch.ready;
    ready.clear();
    ready.extend(
        (0..)
            .zip(&*before)
            .filter(|(_, n)| **n == 0)
            .map(|(i, _)| Reverse(i)),
    );
    let mut furthest = 0;
    for at in part.iter_mut() {
        // The furthest that nothing holds up. If they hold up each other in a circle, the furthest.
        let i = ready.pop().map_or_else(
            || {
                while before[furthest] == DONE {
                    furthest += 1;
                }
                furthest
            },
            |Reverse(i)| i as usize,
        );
        *at = far[i].1;
        before[i] = DONE;
        // Filling them has moved each end to the place of the next.
        let start = if i == 0 { 0 } else { ends[i - 1] };
        for &j in &after[start as usize..ends[i] as usize] {
            let left = &mut before[j as usize];
            if *left != DONE {
                *left -= 1;
                if *left == 0 {
                    ready.push(Reverse(j));
                }
            }
        }
    }

    for i in &*part {
        for end in faces[*i as usize] {
            (0..3).for_each(|axis| valid.end_at(axis, end[axis].into()));
        }
    }
    count
}

/// The plane that has the most faces in it, if any has.
fn fullest_plane(faces: &[Bounds], part: &[u32], planes: &mut Vec<u16>) -> Option<(usize, u16)> {
    planes.clear();
    planes.resize(3 * ENDS, 0);
    let mut best = (0, None);
    for &i in part {
        let [low, high] = faces[i as usize];
        for axis in (0..3).filter(|&axis| low[axis] == high[axis]) {
            let count = &mut planes[axis * ENDS + usize::from(low[axis])];
            *count = count.saturating_add(1);
            if *count > best.0 {
                best = (*count, Some((axis, low[axis])));
            }
        }
    }
    best.1
}

/// A face, and on which axes the eye is at or beyond its ends.
#[derive(Clone, Copy, Debug, Default)]
struct Side {
    low: [u16; 3],
    high: [u16; 3],
    /// Whether the eye is not above the low end, and not below the high end.
    under: [bool; 3],
    over: [bool; 3],
}

impl Side {
    fn new(&[low, high]: &Bounds, eye: [f64; 3]) -> Self {
        let axes = [0, 1, 2];
        Self {
            low,
            high,
            under: axes.map(|i| eye[i] <= f64::from(low[i])),
            over: axes.map(|i| eye[i] >= f64::from(high[i])),
        }
    }

    /// Whether this face can cover some of `other`: unless a plane between them has the other on
    /// the eye's side.
    #[inline]
    fn can_hide(&self, other: &Self) -> bool {
        let mut can = true;
        for i in 0..3 {
            can &= !((other.high[i] <= self.low[i]) & self.under[i]);
            can &= !((other.low[i] >= self.high[i]) & self.over[i]);
        }
        can
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Where the ray from `eye` through `target` meets the flat box, as a multiple of the way.
    fn hit(face: &Bounds, eye: [f64; 3], target: [f64; 3]) -> Option<f64> {
        let [low, high] = face.map(|end| end.map(f64::from));
        let flat = (0..3).find(|&i| low[i] == high[i])?;
        let step = target[flat] - eye[flat];
        let t = (low[flat] - eye[flat]) / step;
        let inside = |i: usize| {
            let at = eye[i] + t * (target[i] - eye[i]);
            i == flat || low[i] < at && at < high[i]
        };
        (step != 0.0 && t > 0.0 && (0..3).all(inside)).then_some(t)
    }

    /// Faces of blocks on a small grid.
    fn face() -> impl Strategy<Value = Bounds> {
        let at = prop::array::uniform3(0_u16..6);
        let size = prop::array::uniform3(1_u16..4);
        (at, size, 0_usize..3).prop_map(|(at, mut size, flat)| {
            size[flat] = 0;
            let high = std::array::from_fn(|i| 16 * (at[i] + size[i]));
            [at.map(|c| 16 * c), high]
        })
    }

    /// Whether a face in `faces` ever has to go before itself, by way of others.
    fn has_circle(faces: &[Bounds], eye: [f64; 3]) -> bool {
        let sides: Vec<_> = faces.iter().map(|f| Side::new(f, eye)).collect();
        let mut left: Vec<usize> = (0..faces.len()).collect();
        loop {
            let free = left.iter().position(|&i| {
                (left.iter()).all(|&j| {
                    i == j || !(sides[i].can_hide(&sides[j]) && !sides[j].can_hide(&sides[i]))
                })
            });
            match free {
                Some(i) => left.remove(i),
                None => return !left.is_empty(),
            };
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(400))]

        /// Whatever one looks at, the nearer face was drawn after the further one, and that stays
        /// so for as long as the order says it does.
        #[test]
        fn what_hides_is_drawn_after_what_is_hidden(
            faces in prop::collection::vec(face(), 1..24),
            eye in prop::array::uniform3(-30.0..130.0_f64),
            moved in prop::array::uniform3(-9.0..9.0_f64),
            targets in prop::collection::vec(prop::array::uniform3(0.0..130.0_f64), 60),
        ) {
            let mut order = vec![];
            let (valid, _) = sort(&faces, eye, &mut Scratch::default(), &mut order);
            let mut all = order.clone();
            all.sort_unstable();
            prop_assert_eq!(all, (0..faces.len() as u32).collect::<Vec<_>>());
            prop_assume!(!has_circle(&faces, eye));

            let moved = [0, 1, 2].map(|i| eye[i] + moved[i]);
            for eye in [eye, moved] {
                if !valid.holds(eye) {
                    continue;
                }
                for target in &targets {
                    // Faces that cross each other have no right order.
                    let hits = order.iter().filter_map(|&i| hit(&faces[i as usize], eye, *target).map(|t| (i, t)));
                    let hits: Vec<_> = hits.collect();
                    for (n, &(i, a)) in hits.iter().enumerate() {
                        for &(j, b) in &hits[n + 1..] {
                            let (one, other) = (&faces[i as usize], &faces[j as usize]);
                            let apart = (0..3).any(|k| one[1][k] <= other[0][k] || other[1][k] <= one[0][k]);
                            prop_assert!(!apart || b <= a + 1e-9, "{one:?} at {a}, then {other:?} at {b}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_lake_needs_no_order() {
        let tile = |x: u16| [[x, 14, 0], [x + 16, 14, 16]];
        assert!(is_flat(&[tile(0), tile(16), tile(64)]));
        assert!(!is_flat(&[tile(0), [[16, 0, 0], [16, 14, 16]]]));
        assert!(is_flat(&[]));
        assert!(Valid::ALWAYS.holds([1e9, -1e9, 0.0]));
    }

    #[test]
    fn an_order_holds_until_a_plane_is_crossed() {
        let faces = [[[0, 0, 0], [16, 16, 0]], [[0, 0, 32], [16, 16, 32]]];
        let mut order = vec![];
        let (valid, _) = sort(
            &faces,
            [8.0, 8.0, 40.0],
            &mut Scratch::default(),
            &mut order,
        );
        assert_eq!(order, [0, 1]);
        assert!(valid.holds([15.0, 1.0, 33.0]) && valid.holds([8.0, 8.0, 1e6]));
        assert!(!valid.holds([8.0, 8.0, 31.0]) && !valid.holds([17.0, 8.0, 40.0]));
        let (valid, _) = sort(
            &faces,
            [8.0, 8.0, -1.0],
            &mut Scratch::default(),
            &mut order,
        );
        assert_eq!(order, [1, 0]);
        assert!(valid.holds([8.0, 8.0, -1.0]) && !valid.holds([8.0, 8.0, 1.0]));
        // On a plane it holds only there.
        let (valid, _) = sort(
            &faces,
            [8.0, 8.0, 32.0],
            &mut Scratch::default(),
            &mut order,
        );
        assert!(valid.holds([8.0, 8.0, 32.0]) && !valid.holds([8.0, 8.0, 32.5]));
    }

    /// Boxes that all overlap, which no order can be right for.
    #[test]
    fn what_takes_too_long_goes_by_distance() {
        let face = |i: u16| [[0, i, 0], [16, 480, 16]];
        let faces: Vec<_> = (0..400).map(face).collect();
        let mut order = vec![];
        let eye = [8.0, 1000.0, 8.0];
        let (valid, work) = sort(&faces, eye, &mut Scratch::default(), &mut order);
        assert!(order.is_sorted() && work < MOST_PAIRS);
        assert!(valid.holds([8.0, 1010.0, 8.0]) && !valid.holds([8.0, 1500.0, 8.0]));
    }

    /// A pool whose surface is one plane in many pieces, with panes standing in it in such a way
    /// that no plane parts the pieces.
    fn coast(pieces: &[u16], panes: &[[u16; 3]]) -> Vec<Bounds> {
        let mut faces = vec![];
        for (z, &length) in (0..32).zip(pieces.iter().cycle()) {
            let mut x = z % length;
            while x < 32 {
                let end = (x + length).min(32);
                faces.push([[16 * x, 14, 16 * z], [16 * end, 14, 16 * z + 16]]);
                x = end;
            }
        }
        for &[x, z, height] in panes {
            let [x, z, top] = [16 * x, 16 * z, 16 * height];
            faces.push([[x, 0, z], [x, top, z + 16]]);
            faces.push([[x + 16, 0, z], [x + 16, top, z + 16]]);
            faces.push([[x, 0, z], [x + 16, top, z]]);
            faces.push([[x, 0, z + 16], [x + 16, top, z + 16]]);
        }
        faces
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        /// With several hundred faces, as shallow water has.
        #[test]
        fn coasts_are_sorted_as_well_as_a_few_faces(
            pieces in prop::collection::vec(1_u16..5, 1..7),
            panes in prop::collection::vec([0_u16..32, 0_u16..32, 1_u16..5], 1..12),
            eye in [-100.0..600.0_f64, -40.0..200.0_f64, -100.0..600.0_f64],
        ) {
            let faces = coast(&pieces, &panes);
            let (order, work) = {
                let mut order = vec![];
                let (_, work) = sort(&faces, eye, &mut Scratch::default(), &mut order);
                (order, work)
            };
            prop_assert!(faces.len() > 250 && work < 160_000, "{} faces, {work}", faces.len());
            let mut all = order.clone();
            all.sort_unstable();
            prop_assert_eq!(all, (0..faces.len() as u32).collect::<Vec<_>>());
            let sides: Vec<_> = order.iter().map(|&i| Side::new(&faces[i as usize], eye)).collect();
            for (n, early) in sides.iter().enumerate() {
                for late in &sides[n + 1..] {
                    prop_assert!(
                        !early.can_hide(late) || late.can_hide(early),
                        "{early:?} is drawn before {late:?}"
                    );
                }
            }
        }
    }
}
