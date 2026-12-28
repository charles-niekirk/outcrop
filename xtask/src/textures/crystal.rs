//! Glowing crystal, and glass that the fire in the deep left behind.

use super::canvas::{Canvas, opaque};
use super::cells::Cells;
use super::noise::{self, hash};
use super::palette::{hex, ramp};

/// Amber crystals packed in dark rock. Each has its upper left edge bright and its lower right
/// edge deep, and some a white heart.
pub fn emberstone() -> Canvas {
    let shades = [
        hex(0xB8_501E),
        hex(0xE0_7E22),
        hex(0xF7_A62E),
        hex(0xFF_C84E),
        hex(0xFF_EEAA),
    ];
    let matrix = [hex(0x4E_2A24), hex(0x6E_3A26)];
    let crystals = Cells::new(271, 4, 4, 28);
    Canvas::from_fn(|x, y| {
        if crystals.seam(x, y) {
            return opaque(matrix[usize::from(hash(272, x, y).is_multiple_of(3))]);
        }
        let own = crystals.at(x, y);
        let tone = 2 + (hash(273, own as i32, 0) % 2) as i32 - i32::from(own.is_multiple_of(5));
        let lit = crystals.seam(x - 1, y) || crystals.seam(x, y - 1);
        let shaded = crystals.seam(x + 1, y) || crystals.seam(x, y + 1);
        let level = tone + i32::from(lit) - i32::from(shaded);
        opaque(shades[level.clamp(0, 4) as usize])
    })
}

/// Black glass with a violet depth, broken in curved flakes whose edges shine.
pub fn basalt_glass() -> Canvas {
    let body = ramp(hex(0x1D_1728), 6);
    let sheen = [hex(0x3A_3058), hex(0x5A_4E86), hex(0xA9_9CD6)];
    let mut canvas = Canvas::from_fn(|x, y| {
        let depth = noise::value(281, x, y, 8, 8) + noise::value(282, x, y, 4, 4) / 2;
        opaque(body[1 + usize::from(depth > 200) + usize::from(depth > 270)])
    });
    // Each arc is the lip of a flake: bright at its upper left, with a shadow under it.
    const ARCS: [&[(i32, i32)]; 3] = [
        &[
            (1, 7),
            (1, 6),
            (2, 5),
            (2, 4),
            (3, 3),
            (4, 2),
            (5, 2),
            (6, 1),
            (7, 1),
        ],
        &[
            (8, 12),
            (8, 11),
            (9, 10),
            (10, 9),
            (11, 8),
            (12, 8),
            (13, 7),
        ],
        &[(3, 15), (4, 14), (5, 13)],
    ];
    for arc in ARCS {
        for (i, &(x, y)) in arc.iter().enumerate() {
            let near_top = 2 * i >= arc.len() / 2 && 2 * i <= 3 * arc.len() / 2;
            canvas.put(x, y, sheen[usize::from(near_top)]);
            canvas.put(x + 1, y + 1, body[0]);
        }
    }
    for (x, y) in [(3, 3), (10, 9)] {
        canvas.put(x, y, sheen[2]);
    }
    canvas
}
