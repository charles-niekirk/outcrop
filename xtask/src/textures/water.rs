//! Water, in grey for the water tint. Alpha is opacity.

use super::canvas::{Canvas, with_alpha};
use super::noise;
use super::palette::grey;

/// Gentle wave crests. Very quiet, since it is seen in large sheets.
pub fn water() -> Canvas {
    /// How far the crest has moved in each column.
    const SWELL: [i32; 16] = [0, 0, 0, -1, -1, -1, -1, 0, 0, 0, 1, 1, 1, 1, 0, 0];
    Canvas::from_fn(|x, y| {
        // The second crest of the tile runs half a wave behind the first.
        let column = (x + 8 * ((y + 2).rem_euclid(16) / 8)) % 16;
        let phase = (y + SWELL[column as usize]).rem_euclid(8);
        let ripple = (noise::value(141, x, y, 4, 2) / 24) as u8;
        let (value, alpha) = match phase {
            2 if (3..13).contains(&column) => (242, 180),
            3 => (212, 174),
            6 | 7 => (166, 166),
            _ => (184, 168),
        };
        with_alpha(grey(value + ripple), alpha)
    })
}
