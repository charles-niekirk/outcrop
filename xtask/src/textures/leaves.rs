//! Foliage: a cutout in grey for the foliage tint.

use super::canvas::{Canvas, with_alpha};
use super::palette::grey;

/// Rows of one leaf: `l` lit, `m` middle, `d` shaded, `.` nothing.
const LEAVES: [&[&str]; 4] = [
    &[".lm.", "lmmd", ".dd."],
    &["ml.", "dmm", ".dl"],
    &[".l.", "lmm", "mmd", ".d."],
    &["..ml", "lmmd", "md.."],
];

/// Where each leaf starts, and which shape it has. Placed by hand, so that neither rows nor
/// diagonals show when the texture repeats.
type Layer = [(i32, i32, usize)];

const BEHIND: &Layer = &[
    (2, 1, 1),
    (8, 0, 0),
    (13, 4, 2),
    (5, 4, 3),
    (10, 5, 1),
    (0, 7, 0),
    (6, 7, 2),
    (10, 8, 1),
    (2, 10, 3),
    (6, 11, 2),
    (14, 10, 3),
    (2, 14, 0),
    (11, 13, 1),
    (6, 14, 0),
    (15, 1, 0),
    // Sprigs that close the larger gaps.
    (8, 9, 2),
    (4, 0, 2),
    (15, 3, 2),
    (3, 6, 2),
    (12, 7, 2),
];

const IN_FRONT: &Layer = &[
    (0, 0, 0),
    (6, 2, 2),
    (11, 2, 3),
    (2, 4, 1),
    (8, 6, 0),
    (14, 7, 1),
    (4, 9, 3),
    (11, 10, 2),
    (0, 12, 2),
    (8, 13, 0),
    (13, 15, 1),
];

/// Two layers of small leaves over holes. Holes have alpha 0 but keep a leaf grey, so that
/// filtering and mipmaps do not pull in a dark fringe.
pub fn leaves() -> Canvas {
    let mut canvas = Canvas::filled(with_alpha(grey(140), 0));
    // The layer behind is darker.
    paint(&mut canvas, BEHIND, [146, 126, 102]);
    paint(&mut canvas, IN_FRONT, [234, 196, 152]);
    canvas
}

fn paint(canvas: &mut Canvas, layer: &Layer, [lit, middle, shaded]: [u8; 3]) {
    for &(x, y, shape) in layer {
        for (cells, y) in LEAVES[shape].iter().zip(y..) {
            for (cell, x) in cells.bytes().zip(x..) {
                let value = match cell {
                    b'l' => lit,
                    b'm' => middle,
                    b'd' => shaded,
                    _ => continue,
                };
                canvas.put(x, y, grey(value));
            }
        }
    }
}
