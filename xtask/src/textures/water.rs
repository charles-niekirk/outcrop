//! Water, in grey for the water tint. Alpha is opacity.

use super::canvas::{Canvas, with_alpha};
use super::noise;
use super::palette::grey;

/// The frames of the animation. The waves move one pixel a frame and meet themselves again.
pub const FRAMES: u32 = 16;

/// How far a column of the crests lags or leads at each step of a wave that travels across the
/// texture, so that they sway rather than slide.
const SWAY: [i32; 16] = [0, 0, 0, 1, 1, 1, 1, 0, 0, 0, -1, -1, -1, -1, 0, 0];

/// Every frame is the first with each column moved down on its own, around the edge. So all
/// frames have the same colours, and the same mean, which the renderer draws the waves against.
pub fn water(frame: u32) -> Canvas {
    let still = still();
    let t = frame as i32;
    Canvas::from_fn(|x, y| {
        let sway = SWAY[(x + t).rem_euclid(16) as usize] - SWAY[x as usize];
        still.get(x, y - t - sway)
    })
}

/// Gentle wave crests. Very quiet, since it is seen in large sheets.
fn still() -> Canvas {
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
