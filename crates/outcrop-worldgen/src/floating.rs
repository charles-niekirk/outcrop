//! Finds rocks that hang in the air with nothing under them.
//!
//! Very rough ground leaves a few, which look like mistakes. A piece counts as one if it is small
//! and touches no other rock, not even at a corner of the lattice. Whether it does is decided for
//! the piece as a whole, from as far around as it can reach, so all columns that it lies in agree.

use crate::density::Plane;

/// How many lattice points around a column have to be known. A piece that is less than so many
/// cells wide and reaches into the column ends before the edge of that.
pub const PAD: usize = 5;

/// Whether there is rock over something open, without which nothing floats. Cheap.
pub fn may_float<const N: usize>(layers: &[Plane<N>]) -> bool {
    layers.windows(2).any(|pair| {
        let (below, above) = (pair[0].as_flattened(), pair[1].as_flattened());
        let over = |(&below, &above): (&f32, &f32)| below <= 0.0 && above > 0.0;
        below.iter().zip(above).any(over)
    })
}

/// Calls `found` with `x`, `y` and `z` of each point of the pieces that float.
pub fn each<const N: usize>(layers: &[Plane<N>], mut found: impl FnMut([usize; 3])) {
    let solid = |[x, y, z]: [usize; 3]| layers[y][z][x] > 0.0;
    let mut seen = vec![[[false; N]; N]; layers.len()];
    let mut piece = Vec::new();
    // Every piece that floats has a point with something open below. All of the lowest layer is
    // solid, as the caller made it.
    for y in 1..layers.len() {
        for z in 0..N {
            for x in 0..N {
                if seen[y][z][x] || !solid([x, y, z]) || solid([x, y - 1, z]) {
                    continue;
                }
                piece.clear();
                piece.push([x, y, z]);
                seen[y][z][x] = true;
                let mut next = 0;
                while let Some(&at) = piece.get(next) {
                    next += 1;
                    for near in around(at, [N, layers.len(), N]) {
                        let [x, y, z] = near;
                        if solid(near) && !seen[y][z][x] {
                            seen[y][z][x] = true;
                            piece.push(near);
                        }
                    }
                }
                if is_small(&piece) {
                    piece.iter().for_each(|&at| found(at));
                }
            }
        }
    }
}

fn is_small(piece: &[[usize; 3]]) -> bool {
    [0, 2].into_iter().all(|axis| {
        let along = piece.iter().map(|at| at[axis]);
        let ends = along.clone().min().zip(along.max());
        ends.is_some_and(|(low, high)| high - low < PAD)
    })
}

/// The up to 26 points around one, and itself.
fn around(at: [usize; 3], size: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    let ranges: [_; 3] = std::array::from_fn(|i| at[i].saturating_sub(1)..(at[i] + 2).min(size[i]));
    let [xs, ys, zs] = ranges;
    ys.flat_map(move |y| {
        let xs = xs.clone();
        zs.clone()
            .flat_map(move |z| xs.clone().map(move |x| [x, y, z]))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: usize = 13;

    /// Ground of one layer, and rock at these points.
    fn found(rock: &[[usize; 3]]) -> Vec<[usize; 3]> {
        let mut layers = vec![[[-1.0; SIZE]; SIZE]; 12];
        layers[0] = [[1.0; SIZE]; SIZE];
        for &[x, y, z] in rock {
            layers[y][z][x] = 1.0;
        }
        let mut found = Vec::new();
        assert!(may_float(&layers) || rock.iter().all(|at| at[1] <= 1));
        each(&layers, |at| found.push(at));
        found.sort_unstable();
        found
    }

    #[test]
    fn small_pieces_float_and_what_is_held_does_not() {
        assert_eq!(found(&[[5, 1, 5]]), Vec::<[usize; 3]>::new());
        assert_eq!(found(&[[5, 4, 5], [5, 5, 6]]), [[5, 4, 5], [5, 5, 6]]);
        // Held at a corner of the lattice.
        let held = [[4, 1, 4], [5, 2, 5], [6, 3, 6]];
        assert_eq!(found(&held), Vec::<[usize; 3]>::new());
        // An arch that comes down on the other side.
        let arch = [[5, 1, 5], [5, 2, 5], [6, 3, 5], [7, 3, 5]];
        assert_eq!(found(&arch), Vec::<[usize; 3]>::new());
        // Too wide to be sure of.
        let beam: Vec<_> = (3..=8).map(|x| [x, 6, 6]).collect();
        assert_eq!(found(&beam), Vec::<[usize; 3]>::new());
        assert_eq!(found(&beam[..5]).len(), 5);
    }
}
