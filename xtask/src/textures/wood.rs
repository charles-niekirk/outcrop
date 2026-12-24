//! Logs and planks.

use super::canvas::{Canvas, opaque};
use super::noise::{self, hash};
use super::palette::{hex, ramp, shade};

const BARK: u32 = 0x66_4A34;

/// Upright ridges of bark that wander and break.
pub fn log_side() -> Canvas {
    /// The shade across the trunk; 0 is a furrow.
    const RIDGES: [usize; 16] = [3, 4, 2, 0, 2, 3, 2, 1, 0, 3, 4, 2, 1, 0, 2, 1];
    const WANDER: [i32; 16] = [0, 0, 0, 1, 1, 1, 0, 0, 0, 0, -1, -1, -1, 0, 0, 0];
    let shades = ramp(hex(BARK), 13);
    let mut canvas = Canvas::from_fn(|x, y| {
        let column = (x + WANDER[y as usize]).rem_euclid(16);
        let mut level = RIDGES[column as usize];
        if level > 0 && hash(91, column, y / 3).is_multiple_of(5) {
            level -= 1;
        }
        opaque(shades[level])
    });
    // Cracks across a ridge, lit underneath.
    const BREAKS: [(i32, i32); 5] = [(0, 4), (9, 2), (4, 9), (10, 11), (14, 14)];
    for (x, y) in BREAKS {
        for dx in 0..2 {
            canvas.put(x + dx, y, shades[0]);
            canvas.put(x + dx, y + 1, shades[4]);
        }
    }
    canvas
}

/// Uneven growth rings inside a collar of bark.
pub fn log_top() -> Canvas {
    let bark = ramp(hex(BARK), 13);
    let wood = ramp(hex(0xBC_9260), 13);
    Canvas::from_fn(|x, y| {
        // Distance on an octagon, in half pixels, from the edge for the bark and from a point a
        // little off the middle for the rings.
        let octagon = |dx: i32, dy: i32| dx.abs().max(dy.abs()).max((dx.abs() + dy.abs()) * 2 / 3);
        let edge = octagon(2 * x - 15, 2 * y - 15);
        let waver = noise::value(96, x, y, 4, 4) / 86 - 1;
        let heart = octagon(2 * x - 15, 2 * y - 15) + waver;
        let color = match (edge, heart) {
            (15.., _) => {
                bark[if hash(92, x, y).is_multiple_of(3) {
                    0
                } else {
                    1
                }]
            }
            (13..15, _) => bark[2 + usize::from(x + y < 15)],
            (_, ..=2) => wood[0],
            (_, 5..=6 | 9..=10) => wood[1],
            _ => {
                wood[if hash(93, x, y).is_multiple_of(7) {
                    2
                } else {
                    3
                }]
            }
        };
        opaque(color)
    })
}

/// Three boards of unequal width: one butted and pegged, one spliced on the slant, one with a
/// knot. The grain wanders from line to line.
pub fn planks() -> Canvas {
    /// The first row of each board, its rows without the gap below, and its tone.
    const BOARDS: [(i32, i32, usize); 3] = [(0, 4, 2), (5, 5, 1), (11, 4, 2)];
    /// Runs of grain: where each starts, its length, and whether it is darker or lighter.
    const GRAIN: [(i32, i32, i32, i32); 15] = [
        (1, 1, 5, -1),
        (6, 2, 4, -1),
        (13, 3, 6, -1),
        (3, 3, 3, 1),
        (7, 6, 7, -1),
        (14, 7, 4, -1),
        (6, 8, 5, -1),
        (11, 9, 3, -1),
        (9, 7, 3, 1),
        (0, 9, 3, 1),
        (6, 11, 6, -1),
        (13, 12, 3, -1),
        (0, 13, 6, -1),
        (7, 14, 5, -1),
        (2, 11, 3, 1),
    ];
    let shades = ramp(hex(0xB0_8350), 12);
    let gap = hex(0x66_4530);
    let mut canvas = Canvas::filled(opaque(gap));
    for (top, rows, tone) in BOARDS {
        for y in top..top + rows {
            for x in 0..16 {
                canvas.put(x, y, shades[tone]);
            }
        }
    }
    for (x, y, length, step) in GRAIN {
        for x in x..x + length {
            let [r, g, b, _] = canvas.get(x, y);
            canvas.put(x, y, shade([r, g, b], step, 12));
        }
    }

    // The butt joint of the top board, with a peg on either side.
    for y in 0..4 {
        canvas.put(12, y, gap);
        canvas.put(13, y, shades[3]);
    }
    for x in [10, 14] {
        canvas.put(x, 2, shades[0]);
        canvas.put(x, 1, shades[4]);
    }
    // The splice of the middle board.
    for (x, y) in [(2, 5), (3, 6), (3, 7), (4, 8), (5, 9)] {
        canvas.put(x, y, gap);
        canvas.put(x + 1, y, shades[3]);
    }
    // The knot of the lower board.
    for (x, y) in [(9, 12), (10, 12), (9, 13), (10, 13)] {
        canvas.put(x, y, shades[0]);
    }
    canvas.put(9, 12, gap);
    for (x, y) in [(8, 12), (8, 13), (11, 12), (11, 13)] {
        canvas.put(x, y, shades[1]);
    }
    canvas
}
