//! Sand and sandstone.

use super::canvas::{Canvas, opaque};
use super::noise::{dither, hash};
use super::palette::{hex, ramp};

/// Pale grains in soft wind ripples.
pub fn sand() -> Canvas {
    /// How far the ripple has drifted in each column.
    const DRIFT: [i32; 16] = [0, 0, 1, 1, 2, 2, 2, 1, 1, 0, 0, -1, -1, -1, -1, 0];
    let shades = ramp(hex(0xD9_BF8A), 11);
    Canvas::from_fn(|x, y| {
        let mut level = match (y + DRIFT[x as usize]).rem_euclid(8) {
            0 => 3,
            1 => 2 + i32::from(dither(x, y, 8)),
            4 => 1 + i32::from(dither(x, y, 8)),
            _ => 2,
        };
        level += match hash(81, x, y) % 13 {
            0 => -1,
            1 => 1,
            _ => 0,
        };
        opaque(shades[level.clamp(0, 4) as usize])
    })
}

/// Sand pressed into beds: a smooth cap, then layers divided by dark, wandering seams.
pub fn sandstone() -> Canvas {
    const UPPER: [i32; 16] = [0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, -1, -1, 0, 0, 0];
    const LOWER: [i32; 16] = [0, 1, 1, 0, 0, 0, 0, -1, -1, -1, 0, 0, 1, 1, 0, 0];
    /// The base of the lowest bed, kept uneven so that stacked blocks do not show a ruled line.
    const BASE: [i32; 16] = [1, 1, 1, 0, 0, 0, 1, 1, 1, 1, 0, 0, 0, 0, 1, 1];
    let shades = ramp(hex(0xC7_A671), 11);
    let mut canvas = Canvas::from_fn(|x, y| {
        let (upper, lower) = (4 + UPPER[x as usize], 10 + LOWER[x as usize]);
        let base = 14 + BASE[x as usize];
        let level = if y == upper || y == lower {
            0
        } else if y == base {
            1
        } else if y < upper || y == upper + 1 || y == lower + 1 {
            // The cap, and the lit top of each bed.
            3
        } else if y < lower {
            2
        } else {
            1 + i32::from(y > base || hash(82, x, y).is_multiple_of(4))
        };
        opaque(shades[level as usize])
    });
    const PITS: [(i32, i32); 7] = [(3, 2), (12, 2), (7, 7), (14, 8), (1, 8), (9, 13), (4, 12)];
    for (x, y) in PITS {
        canvas.put(x, y, shades[1]);
        canvas.put(x + 1, y, shades[1]);
        canvas.put(x + 1, y + 1, shades[4]);
    }
    canvas
}
