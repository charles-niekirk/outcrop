//! Small plants, which stand on two crossed planes: cutouts whose lowest row touches the ground.

use super::canvas::{Canvas, SIZE, with_alpha};
use super::noise::hash;
use super::palette::{Rgb, grey, hex, ramp};

/// One blade: where it stands, how tall it is, and how far its tip bends.
const BLADES: &[(i32, i32, i32)] = &[
    (1, 6, -1),
    (3, 11, -2),
    (4, 7, 2),
    (6, 13, 1),
    (7, 9, -3),
    (9, 14, 3),
    (10, 8, -1),
    (11, 11, 3),
    (13, 7, 1),
    (14, 5, 1),
];

/// A loose tuft of bent blades, in grey for the grass tint. The holes keep a grey of the blades,
/// so that filtering pulls in no dark fringe.
pub fn grass_tuft() -> Canvas {
    let mut canvas = Canvas::filled(with_alpha(grey(150), 0));
    for (i, &(foot, height, bend)) in BLADES.iter().enumerate() {
        for up in 0..height {
            // The bend grows with the square of the height.
            let x = foot + bend * up * up / (height * height);
            // Dark at the foot, where the others shade it, and every other blade a little darker.
            let value = 118 + 104 * up / height - 22 * (i as i32 % 2);
            // Fits: from 96 to 221.
            put(&mut canvas, x, up, grey(value as u8));
            // Two pixels wide near the ground.
            if up * 3 < height {
                put(&mut canvas, x + 1, up, grey(value as u8 - 16));
            }
        }
    }
    canvas
}

/// The nodding head of an emberbell, from the top: `d` dark, `m` middle, `l` light petals, `g`
/// its glowing throat.
const BELL: [&str; 6] = [".dm..", "dmml.", "dmmll", "dmmll", "ddmll", "g.g.g"];

/// A dark stem that bends under two bells in the colours of embers, with a pair of leaves.
pub fn emberbell() -> Canvas {
    let stem = ramp(hex(0x4F_7A3A), 14);
    let petal = ramp(hex(0xD8_5A2C), 16);
    let mut canvas = Canvas::filled(with_alpha(stem[1], 0));
    // Up from the ground, then over to either side.
    for up in 0..12 {
        put(
            &mut canvas,
            7 + i32::from(up > 7),
            up,
            stem[1 + usize::from(up % 3 == 0)],
        );
    }
    for (x, up) in [(9, 12), (10, 13), (11, 13), (12, 12)] {
        put(&mut canvas, x, up, stem[2]);
    }
    for (x, up) in [(6, 7), (5, 8), (4, 8), (3, 7)] {
        put(&mut canvas, x, up, stem[2]);
    }
    // Leaves at the foot, lit on their upper edge.
    for (x, up, level) in [
        (6, 1, 1),
        (5, 2, 2),
        (4, 3, 3),
        (3, 4, 4),
        (5, 1, 1),
        (4, 2, 2),
        (3, 3, 2),
        (8, 1, 1),
        (9, 2, 2),
        (10, 3, 3),
        (11, 3, 4),
        (9, 1, 1),
        (10, 2, 2),
    ] {
        put(&mut canvas, x, up, stem[level]);
    }
    for (left, top) in [(10, 11), (1, 6)] {
        for (cells, down) in BELL.iter().zip(0..) {
            for (cell, x) in cells.bytes().zip(left..) {
                let color = match cell {
                    b'd' => petal[0],
                    b'm' => petal[1 + usize::from(hash(171, x, down).is_multiple_of(3))],
                    b'l' => petal[3],
                    b'g' => hex(0xFF_D27A),
                    _ => continue,
                };
                put(&mut canvas, x, top - down, color);
            }
        }
    }
    canvas
}

/// Sets a pixel, `up` counted from the ground.
fn put(canvas: &mut Canvas, x: i32, up: i32, color: Rgb) {
    canvas.put(x, SIZE - 1 - up, color);
}
