//! Lava: darker crust adrift on a bright melt. Alpha is 0, as the tint is only for an eye inside
//! it.

use super::canvas::{Canvas, with_alpha};
use super::noise;
use super::palette::hex;

/// The melt shines through in wandering veins, and the crust between them glows less the further
/// it is from one.
pub fn lava() -> Canvas {
    let shades = [
        hex(0xFF_D05A),
        hex(0xF9_A034),
        hex(0xE8_7226),
        hex(0xCF_5320),
        hex(0xAF_3E1F),
    ];
    // Veins run where smooth noise crosses its middle.
    let crossing = |x: i32, y: i32| {
        let smooth = 3 * noise::value(205, x, y, 4, 4) + 2 * noise::value(206, x, y, 8, 4);
        (smooth - 5 * 128).abs() + noise::value(207, x, y, 2, 2) / 3
    };
    let bands = noise::bands(208, crossing, &[7, 13, 24, 32, 24]);
    Canvas::from_fn(|x, y| with_alpha(shades[bands.at(x, y)], 0))
}
