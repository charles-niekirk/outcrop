//! Fired bricks.

use super::canvas::{Canvas, opaque};
use super::noise::hash;
use super::palette::{hex, shade};

/// Courses of muted red bricks, each a little different, in pale mortar.
pub fn bricks() -> Canvas {
    let clay = [hex(0xA5_5643), hex(0x99_4C3D), hex(0xAE_6247)];
    let mortar = hex(0xB6_A795);
    Canvas::from_fn(|x, y| {
        let (course, line) = (y / 4, y % 4);
        let along = x + 4 * (course % 2) + 3;
        let (brick, column) = (along.rem_euclid(16) / 8, along.rem_euclid(8));
        if line == 3 || column == 7 {
            let level = -i32::from(hash(111, x, y).is_multiple_of(5));
            return opaque(shade(mortar, level, 16));
        }
        let base = clay[(hash(112, brick, course) % 3) as usize];
        let mut level = i32::from(line == 0 || column == 0) - i32::from(line == 2 || column == 6);
        if hash(113, x, y).is_multiple_of(8) {
            level -= 1;
        }
        opaque(shade(base, level, 14))
    })
}
