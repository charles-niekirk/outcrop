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
