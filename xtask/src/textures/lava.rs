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
    let shades = [
        hex(0xFF_D05A),
        hex(0xF9_A034),
        hex(0xE8_7226),
        hex(0xCF_5320),
        hex(0xAF_3E1F),
    ];
    let key = frame as i32 / STEPS;
    let step = frame as i32 % STEPS;
    // Between two keys, so that what moves is the noise and not the colours.
    let blend = |seed: u32, x: i32, y: i32, cell_w: i32, cell_h: i32| {
        let at = |key: i32| noise::value(seed + 10 * (key % 4) as u32, x, y, cell_w, cell_h);
        (at(key) * (STEPS - step) + at(key + 1) * step) / STEPS
    };
    // Veins run where smooth noise crosses its middle.
    let crossing = |x: i32, y: i32| {
        let smooth = 3 * blend(205, x, y, 4, 4) + 2 * blend(206, x, y, 8, 4);
        (smooth - 5 * 128).abs() + blend(207, x, y, 2, 2) / 3
    };
    let bands = noise::bands(208, crossing, &[7, 13, 24, 32, 24]);
    Canvas::from_fn(|x, y| with_alpha(shades[bands.at(x, y)], 0))
}
