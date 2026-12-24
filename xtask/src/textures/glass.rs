//! Window glass. Alpha is opacity.

use super::canvas::{Canvas, with_alpha};
use super::palette::hex;

/// A pane of old, sea-green glass held by pewter clips at its corners. It is uneven: thicker
/// along the foot, with trapped bubbles and one steep sheen. Where four blocks meet, the clips
/// make a small diamond.
pub fn glass() -> Canvas {
    let pane = with_alpha(hex(0xC4_E2D4), 30);
    // The cut edge catches little light above and on the left, and gathers colour below.
    let top = with_alpha(hex(0xD6_EDDF), 84);
    let left = with_alpha(hex(0xC4_E2D4), 70);
    let right = with_alpha(hex(0x8E_B5A8), 116);
    let foot = with_alpha(hex(0x74_A096), 160);
    let mut canvas = Canvas::from_fn(|x, y| {
        if y == 15 {
            foot
        } else if x == 15 {
            right
        } else if y == 0 {
            top
        } else if x == 0 {
            left
        } else if y == 14 && (3..10).contains(&x) {
            with_alpha(hex(0x8E_B5A8), 90)
        } else {
            pane
        }
    });

    // The sheen leans one pixel in three, not along the diagonal.
    for y in 3..13 {
        let x = 7 - y / 3;
        canvas.set(x, y, with_alpha(hex(0xF4_F8E8), 104));
        canvas.set(x + 1, y, with_alpha(hex(0xF4_F8E8), 58));
    }

    // Bubbles: lit at the upper left, shadowed at the lower right.
    for (x, y) in [(11, 4), (9, 10)] {
        canvas.set(x, y, with_alpha(hex(0xFB_FCEE), 176));
        canvas.set(x + 1, y, with_alpha(hex(0xD6_EDDF), 82));
        canvas.set(x, y + 1, with_alpha(hex(0xD6_EDDF), 82));
        canvas.set(x + 1, y + 1, with_alpha(hex(0x6E_988E), 150));
    }
    canvas.set(12, 12, with_alpha(hex(0xFB_FCEE), 130));

    let pewter = with_alpha(hex(0x77_7078), 236);
    let solder = with_alpha(hex(0xB4_ABA8), 244);
    const CLIP: [(i32, i32); 6] = [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (0, 2)];
    for (dx, dy) in CLIP {
        for (x, y) in [(dx, dy), (15 - dx, dy), (dx, 15 - dy), (15 - dx, 15 - dy)] {
            canvas.set(x, y, pewter);
        }
    }
    // Light from the upper left picks out one spot on each clip.
    for (x, y) in [(0, 0), (13, 0), (0, 13), (14, 14)] {
        canvas.set(x, y, solder);
    }
    canvas
}
