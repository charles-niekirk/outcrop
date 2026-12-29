//! Lava: darker crust adrift on a bright melt. Alpha is 0, as the tint is only for an eye inside
//! it.

use super::canvas::{Canvas, with_alpha};
use super::noise;
use super::palette::hex;

/// The frames of the animation: four fields of noise, and three steps from each to the next.
pub const FRAMES: u32 = 4 * STEPS as u32;
const STEPS: i32 = 4;

/// The melt shines through in wandering veins, and the crust between them glows less the further
/// it is from one. The veins move from one field of noise to another and round again, and as the
/// colours go by rank, every frame has the same of each.
pub fn lava(frame: u32) -> Canvas {
    // Close to each other, so that the pattern does not stand out over a whole lake of it.
    let shades = [
        hex(0xF4_A640),
        hex(0xE8_8A30),
        hex(0xDA_7028),
        hex(0xCB_5A22),
        hex(0xBB_4A20),
    ];
    let key = frame as i32 / STEPS;
    let step = frame as i32 % STEPS;
    // Between two keys, so that what moves is the noise and not the colours.
    let blend = |seed: u32, x: i32, y: i32, cell_w: i32, cell_h: i32| {
        let at = |key: i32| noise::value(seed + 10 * (key % 4) as u32, x, y, cell_w, cell_h);
        (at(key) * (STEPS - step) + at(key + 1) * step) / STEPS
    };
    // Veins run where smooth noise crosses its middle. A lake shows hundreds of tiles side by
    // side, so no part of one may glow more than another.
    let crossing = |x: i32, y: i32| {
        let smooth = 3 * blend(905, x, y, 4, 4) + 2 * blend(906, x, y, 2, 2);
        (smooth - 5 * 128).abs() + blend(907, x, y, 1, 1) / 3
    };
    let bands = noise::bands(208, noise::evened(crossing, 2), &[5, 11, 24, 33, 27]);
    Canvas::from_fn(|x, y| with_alpha(shades[bands.at(x, y)], 0))
}
