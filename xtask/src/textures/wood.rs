//! Logs and planks.

use super::canvas::{Canvas, opaque};
use super::noise::{self, hash};
use super::palette::{hex, ramp};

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

/// Four boards with staggered butt joints and nail heads.
pub fn planks() -> Canvas {
    /// Where each board ends, from the top one down.
    const JOINT: [i32; 4] = [11, 3, 14, 7];
    let shades = ramp(hex(0xB0_8350), 12);
    let seam = hex(0x66_4530);
    let mut canvas = Canvas::from_fn(|x, y| {
        if y % 4 == 3 {
            return opaque(seam);
        }
        let board = y / 4;
        let mut level: i32 = if board % 2 == 0 { 2 } else { 1 };
        if y % 4 == 0 {
            level += 1;
        }
        // Grain: short runs along the board.
        match hash(94, (x + 3 * board) / 4, y) % 5 {
            0 => level -= 1,
            1 if hash(95, x, y).is_multiple_of(2) => level += 1,
            _ => {}
        }
        opaque(shades[level.clamp(0, 4) as usize])
    });
    for (joint, board) in JOINT.into_iter().zip(0..) {
        let top = board * 4;
        for y in top..top + 3 {
            canvas.put(joint, y, seam);
            canvas.put(joint + 1, y, shades[3]);
        }
        canvas.put(joint - 2, top + 1, shades[0]);
        canvas.put(joint + 3, top + 1, shades[0]);
    }
    canvas
}
