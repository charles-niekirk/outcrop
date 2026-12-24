//! Window glass. Alpha is opacity.

use super::canvas::{Canvas, with_alpha};
use super::palette::hex;

/// A nearly clear pane in a thin frame, with two glints.
pub fn glass() -> Canvas {
    let pane = with_alpha(hex(0xCF_E8EC), 36);
    let lit = with_alpha(hex(0xEC_F8F8), 232);
    let shaded = with_alpha(hex(0x9C_BEC6), 232);
    let glint = with_alpha(hex(0xFF_FCF2), 150);
    let mut canvas = Canvas::from_fn(|x, y| {
        if y == 0 || x == 0 {
            lit
        } else if y == 15 || x == 15 {
            shaded
        } else {
            pane
        }
    });
    const GLINTS: [(i32, i32); 9] = [
        (6, 3),
        (5, 4),
        (4, 5),
        (3, 6),
        (8, 4),
        (7, 5),
        (12, 10),
        (11, 11),
        (10, 12),
    ];
    for (x, y) in GLINTS {
        canvas.set(x, y, glint);
    }
    canvas
}
