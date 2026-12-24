//! Cells around jittered points on the torus, for stones and pebbles.

use super::canvas::SIZE;
use super::noise::hash;

/// Fixed point: this many units to a pixel.
const UNIT: i32 = 16;
const SPAN: i32 = SIZE * UNIT;

pub struct Cells(Vec<(i32, i32)>);

impl Cells {
    /// One point in each tile of a `columns` × `rows` grid, moved by up to `jitter` sixteenths of
    /// a pixel. Every other row is shifted by half a tile, like courses of stones.
    pub fn new(seed: u32, columns: i32, rows: i32, jitter: i32) -> Self {
        let mut points = Vec::new();
        for row in 0..rows {
            for column in 0..columns {
                let h = hash(seed, column, row);
                let shift = |bits: u32| (bits % (2 * jitter as u32 + 1)) as i32 - jitter;
                let stagger = if row % 2 == 1 { SPAN / columns / 2 } else { 0 };
                points.push((
                    (column * SPAN + SPAN / 2) / columns + stagger + shift(h & 0xFFFF),
                    (row * SPAN + SPAN / 2) / rows + shift(h >> 16),
                ));
            }
        }
        Self(points)
    }

    /// The cell a pixel belongs to: the index of the nearest point.
    pub fn at(&self, x: i32, y: i32) -> usize {
        let centre = |v: i32| v.rem_euclid(SIZE) * UNIT + UNIT / 2;
        let gap = |a: i32, b: i32| {
            let d = (a - b).rem_euclid(SPAN);
            d.min(SPAN - d)
        };
        let (px, py) = (centre(x), centre(y));
        (0..self.0.len())
            .min_by_key(|&i| {
                let (dx, dy) = (gap(px, self.0[i].0), gap(py, self.0[i].1));
                dx * dx + dy * dy
            })
            .expect("a grid has at least one point")
    }

    /// Whether the pixel lies in the one-pixel seam along the right and lower edge of its cell.
    pub fn seam(&self, x: i32, y: i32) -> bool {
        let own = self.at(x, y);
        self.at(x + 1, y) != own || self.at(x, y + 1) != own
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plain way to find the nearest point on a torus: lay copies of the points all around
    /// the tile and search the nine of them.
    #[test]
    fn cells_agree_with_a_search_over_nine_copies() {
        for (seed, columns, rows, jitter) in [(21, 3, 3, 26), (35, 5, 5, 30), (65, 4, 4, 18)] {
            let cells = Cells::new(seed, columns, rows, jitter);
            // One pixel beyond each edge too, as `seam` looks there.
            for y in -1..=SIZE {
                for x in -1..=SIZE {
                    let centre = |v: i32| v.rem_euclid(SIZE) * UNIT + UNIT / 2;
                    let (px, py) = (centre(x), centre(y));
                    let distance = |&(cx, cy): &(i32, i32)| {
                        [-SPAN, 0, SPAN]
                            .into_iter()
                            .flat_map(|sx| [-SPAN, 0, SPAN].map(|sy| (cx + sx - px, cy + sy - py)))
                            .map(|(dx, dy)| dx * dx + dy * dy)
                            .min()
                    };
                    let nearest = (0..cells.0.len()).min_by_key(|&i| distance(&cells.0[i]));
                    assert_eq!(Some(cells.at(x, y)), nearest, "({x}, {y}), seed {seed}");
                }
            }
        }
    }
}
