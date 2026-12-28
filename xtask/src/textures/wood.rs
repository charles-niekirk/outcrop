//! Logs and planks of two woods.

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

const PINE_BARK: u32 = 0x6A_3F38;

/// Long plates of reddish bark between upright furrows, broken at different heights. Unlike the
/// ridges of the other wood, the furrows are deep and straight.
pub fn pine_log_side() -> Canvas {
    /// How far the furrows have wandered in each row.
    const WANDER: [i32; 16] = [0, 0, 1, 1, 1, 0, 0, 0, 0, -1, -1, 0, 0, 0, 0, 0];
    /// Each strip: the column of the furrow on its left, its width with it, and the rows where
    /// it breaks.
    const STRIPS: [(i32, i32, [i32; 2]); 3] = [(0, 5, [3, 11]), (5, 6, [7, 14]), (11, 5, [1, 9])];
    let shades = ramp(hex(PINE_BARK), 13);
    Canvas::from_fn(|x, y| {
        let at = (x - WANDER[y as usize]).rem_euclid(16);
        let (left, width, breaks) = STRIPS
            .into_iter()
            .find(|&(left, width, _)| (left..left + width).contains(&at))
            .expect("the strips cover the width");
        // The edge of a strip, or a break, which the plate above overhangs.
        let level = if at == left || breaks.contains(&y) {
            0
        } else if breaks.contains(&(y - 1)) || at == left + 1 {
            3
        } else if at == left + width - 1
            || breaks.contains(&(y + 1))
            || hash(94, at, y / 2).is_multiple_of(5)
        {
            1
        } else {
            2
        };
        opaque(shades[level])
    })
}

/// Pale wood with round rings, closer together than in the other wood, a dark pith and one
/// crack, inside a collar of reddish bark.
pub fn pine_log_top() -> Canvas {
    let bark = ramp(hex(PINE_BARK), 13);
    let wood = ramp(hex(0xD6_AC70), 13);
    let mut canvas = Canvas::from_fn(|x, y| {
        let (dx, dy) = (2 * x - 15, 2 * y - 15);
        let edge = dx.abs().max(dy.abs());
        let round = (dx * dx + dy * dy).isqrt();
        let color = if edge >= 15 {
            bark[usize::from(!hash(95, x, y).is_multiple_of(3))]
        } else if edge >= 13 {
            bark[2 + usize::from(x + y < 15)]
        } else if round <= 2 {
            wood[0]
        } else if round % 5 == 3 || round % 5 == 4 && hash(96, x, y).is_multiple_of(2) {
            wood[1]
        } else {
            wood[3]
        };
        opaque(color)
    });
    // A crack from the pith to the bark, down and to the right.
    for (x, y) in [(9, 9), (10, 10), (11, 10), (12, 11)] {
        canvas.put(x, y, wood[0]);
    }
    canvas
}

/// Four narrow boards of dark, warm wood with butt joints and round knots. Darker and more
/// finely divided than the other planks.
pub fn pine_planks() -> Canvas {
    /// The column of each board's butt joint, and its tone.
    const BOARDS: [(i32, usize); 4] = [(11, 2), (3, 1), (14, 2), (7, 3)];
    /// Runs of grain: where each starts, its length, and whether it is darker or lighter.
    const GRAIN: [(i32, i32, i32, i32); 10] = [
        (1, 0, 6, -1),
        (13, 1, 4, -1),
        (6, 2, 3, 1),
        (8, 4, 7, -1),
        (0, 6, 4, 1),
        (5, 8, 6, -1),
        (2, 10, 3, -1),
        (10, 9, 3, 1),
        (9, 12, 6, -1),
        (0, 14, 5, -1),
    ];
    let shades = ramp(hex(0x8C_5634), 12);
    let gap = hex(0x4A_2C22);
    let mut canvas = Canvas::from_fn(|_, y| {
        let (_, tone) = BOARDS[(y / 4) as usize];
        opaque(if y % 4 == 3 { gap } else { shades[tone] })
    });
    for (x, y, length, step) in GRAIN {
        for x in x..x + length {
            let [r, g, b, _] = canvas.get(x, y);
            canvas.put(x, y, shade([r, g, b], step, 12));
        }
    }
    for (board, &(joint, tone)) in (0..).zip(&BOARDS) {
        for y in 4 * board..4 * board + 3 {
            canvas.put(joint, y, gap);
            canvas.put(joint + 1, y, shades[tone + 1]);
        }
    }
    // Knots, each lit on the lower side of the hollow.
    for (x, y) in [(6, 4), (11, 12)] {
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            canvas.put(x + dx, y + dy, shades[0]);
        }
        canvas.put(x, y, gap);
        for (dx, dy) in [(2, 1), (1, 2), (0, 2)] {
            canvas.put(x + dx, y + dy, shades[3]);
        }
    }
    canvas
}
