//! Foliage and needles: cutouts in grey for the foliage tint.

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

/// One sprig of needles, hanging: `l` lit, `m` middle, `d` shaded.
const SPRIG: [&str; 5] = ["..l..", "l.l.m", ".lmm.", "m.m.d", ".mdd."];

/// Where each sprig starts. Behind and in front, as for the leaves.
const NEEDLES_BEHIND: [(i32, i32); 17] = [
    (1, 0),
    (7, 1),
    (12, 0),
    (4, 3),
    (10, 4),
    (15, 3),
    (0, 6),
    (6, 6),
    (12, 7),
    (3, 9),
    (9, 9),
    (14, 10),
    (1, 12),
    (6, 12),
    (11, 13),
    (15, 14),
    (4, 15),
];
const NEEDLES_IN_FRONT: [(i32, i32); 9] = [
    (3, 0),
    (9, 2),
    (14, 5),
    (5, 6),
    (0, 9),
    (10, 8),
    (7, 11),
    (13, 12),
    (2, 14),
];

/// Sprigs of needles over holes, darker than leaves and in herringbones rather than rounds.
pub fn needles() -> Canvas {
    let mut canvas = Canvas::filled(with_alpha(grey(96), 0));
    for (places, tones) in [
        (&NEEDLES_BEHIND[..], [112, 92, 74]),
        (&NEEDLES_IN_FRONT[..], [192, 146, 108]),
    ] {
        let [lit, middle, shaded] = tones;
        for &(x, y) in places {
            for (cells, y) in SPRIG.iter().zip(y..) {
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
    canvas
}
