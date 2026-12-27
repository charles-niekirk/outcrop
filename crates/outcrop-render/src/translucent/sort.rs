//! In which order to draw the blended faces of a section: those that are hidden before those that
//! hide them.
//!
//! Every face lies in a box, mostly a flat one. If a plane along the grid separates two of them,
//! the one on the eye's side cannot be hidden by the other. That depends only on which side of
//! each such plane the eye is, so an order stays right until the eye crosses one.

/// The lowest and the highest corner of a face, in sixteenths of a block from the section's.
pub(super) type Bounds = [[u16; 3]; 2];

/// Up to this many faces every pair is looked at. With more, those further away go first, which
/// is wrong for some that differ much in size.
const EXACT: usize = 256;
const WORDS: usize = EXACT / 64;

/// For the budget of a frame: about how long sorting takes, in pairs of faces.
pub(super) fn work(faces: usize) -> usize {
    if faces <= EXACT {
        faces * faces / 2
    } else {
        16 * faces
    }
}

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
}

/// Whether all faces lie in one plane along the grid. None hides another then.
pub(super) fn is_flat(faces: &[Bounds]) -> bool {
    let Some(first) = faces.first() else {
        return true;
    };
    (0..3).any(|i| {
        let mut ends = faces.iter().flat_map(|[low, high]| [low[i], high[i]]);
        ends.all(|end| end == first[0][i])
    })
}

/// Working memory for [`sort`].
#[derive(Debug, Default)]
pub(super) struct Scratch {
    /// Distance and index, furthest first.
    far: Vec<(f32, u32)>,
}

/// Fills `order` with the indices of `faces` in the order to draw them for an `eye` in the same
/// units. Returns how long that is right.
pub(super) fn sort(
    faces: &[Bounds],
    eye: [f64; 3],
    scratch: &mut Scratch,
    order: &mut Vec<u32>,
) -> Valid {
    let far = &mut scratch.far;
    far.clear();
    far.extend(faces.iter().zip(0..).map(|([low, high], i)| {
        let along = |k: usize| f64::from(low[k] + high[k]) / 2.0 - eye[k];
        let distance: f64 = [0, 1, 2].map(along).iter().map(|d| d * d).sum();
        (distance as f32, i)
    }));
    // The index makes the order the same everywhere.
    far.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    order.clear();
    if faces.len() > EXACT {
        order.extend(far.iter().map(|&(_, i)| i));
        let nearest = far.last().map_or(0.0, |&(distance, _)| f64::from(distance));
        // A block, and more from further away.
        let step = 16.0_f64.max(nearest.sqrt() / 8.0);
        return Valid {
            eye,
            around: eye.map(|at| [at - step, at + step]),
        };
    }

    // From here on, faces are numbered as in `far`.
    let sides: [Side; EXACT] = std::array::from_fn(|i| {
        far.get(i).map_or(Side::default(), |&(_, face)| {
            Side::new(&faces[face as usize], eye)
        })
    });
    let sides = &sides[..faces.len()];
    // How many undrawn ones must go before each, and which must go after it.
    let mut before = [0_u16; EXACT];
    let mut after = [[0_u64; WORDS]; EXACT];
    for (i, a) in sides.iter().enumerate() {
        for (j, b) in sides.iter().enumerate().skip(i + 1) {
            let (first, second) = match (a.can_hide(b), b.can_hide(a)) {
                (true, false) => (j, i),
                (false, true) => (i, j),
                // Neither hides the other, or their boxes overlap. Then the further one goes first
                // by itself.
                _ => continue,
            };
            before[second] += 1;
            after[first][second / 64] |= 1 << (second % 64);
        }
    }
    let mut left = [0_u64; WORDS];
    for i in 0..sides.len() {
        left[i / 64] |= 1 << (i % 64);
    }
    let mut ready = [0_u64; WORDS];
    for i in bits(left) {
        if before[i] == 0 {
            ready[i / 64] |= 1 << (i % 64);
        }
    }
    // The furthest that nothing holds up. If they hold up each other in a circle, the furthest.
    while let Some(i) = bits(ready).next().or_else(|| bits(left).next()) {
        order.push(far[i].1);
        ready[i / 64] &= !(1 << (i % 64));
        left[i / 64] &= !(1 << (i % 64));
        for j in bits(after[i]) {
            before[j] -= 1;
            if before[j] == 0 {
                ready[j / 64] |= left[j / 64] & 1 << (j % 64);
            }
        }
    }

    let mut valid = Valid {
        eye,
        ..Valid::ALWAYS
    };
    for end in faces.iter().flatten() {
        for i in 0..3 {
            let at = f64::from(end[i]);
            let [low, high] = &mut valid.around[i];
            if at <= eye[i] {
                *low = low.max(at);
            }
            if at >= eye[i] {
                *high = high.min(at);
            }
        }
    }
    valid
}

fn bits(words: [u64; WORDS]) -> impl Iterator<Item = usize> {
    (0..).zip(words).flat_map(|(w, mut word)| {
        std::iter::from_fn(move || {
            let i = word.trailing_zeros() as usize;
            word &= word.wrapping_sub(1);
            (i < 64).then_some(64 * w + i)
        })
    })
}

/// A face, and on which axes the eye is at or beyond its ends.
#[derive(Clone, Copy, Default)]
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
            let valid = sort(&faces, eye, &mut Scratch::default(), &mut order);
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
        let valid = sort(
            &faces,
            [8.0, 8.0, 40.0],
            &mut Scratch::default(),
            &mut order,
        );
        assert_eq!(order, [0, 1]);
        assert!(valid.holds([15.0, 1.0, 33.0]) && valid.holds([8.0, 8.0, 1e6]));
        assert!(!valid.holds([8.0, 8.0, 31.0]) && !valid.holds([17.0, 8.0, 40.0]));
        let valid = sort(
            &faces,
            [8.0, 8.0, -1.0],
            &mut Scratch::default(),
            &mut order,
        );
        assert_eq!(order, [1, 0]);
        assert!(valid.holds([8.0, 8.0, -1.0]) && !valid.holds([8.0, 8.0, 1.0]));
        // On a plane it holds only there.
        let valid = sort(
            &faces,
            [8.0, 8.0, 32.0],
            &mut Scratch::default(),
            &mut order,
        );
        assert!(valid.holds([8.0, 8.0, 32.0]) && !valid.holds([8.0, 8.0, 32.5]));
    }

    #[test]
    fn many_faces_go_by_their_distance() {
        let face = |i: u16| [[0, i, 0], [16, i, 16]];
        let faces: Vec<_> = (0..EXACT as u16 + 9).map(face).collect();
        let mut order = vec![];
        let valid = sort(
            &faces,
            [8.0, 1000.0, 8.0],
            &mut Scratch::default(),
            &mut order,
        );
        assert!(order.is_sorted());
        assert!(valid.holds([8.0, 1010.0, 8.0]) && !valid.holds([8.0, 1500.0, 8.0]));
    }
}
