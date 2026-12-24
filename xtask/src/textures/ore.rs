//! Ores: nuggets set into stone. The two differ in shape as well as colour.

use super::canvas::Canvas;
use super::palette::{Rgb, hex, shade};
use super::rock::stone;

/// Rows of a nugget: `d` dark, `m` middle, `l` glint, `.` stone.
type Stamp = &'static [&'static str];

/// Angular, glossy black chunks in loose clusters.
pub fn coal() -> Canvas {
    const SLAB: Stamp = &[".mm..", "dlmmm", "ddddm", "..dd."];
    const WEDGE: Stamp = &["ml..", "dmm.", ".ddd"];
    const CHIP: Stamp = &["md", ".d"];
    set_into_stone(
        [hex(0x1C_1A1E), hex(0x34_3036), hex(0x66_616E)],
        &[
            (1, 2, SLAB),
            (6, 1, CHIP),
            (9, 7, WEDGE),
            (13, 6, CHIP),
            (3, 11, WEDGE),
            (7, 13, CHIP),
            (11, 0, CHIP),
        ],
    )
}

/// Slanting veins of a rusty, pale metal.
pub fn iron() -> Canvas {
    const VEIN: Stamp = &["..lm", ".lmd", "lmd.", "md.."];
    const FORK: Stamp = &["..lm.", ".lmd.", "lmmlm", "md.md"];
    const FLAKE: Stamp = &[".lm", "lmd", "md."];
    const FLECK: Stamp = &["lm", "md"];
    set_into_stone(
        [hex(0x8C_553F), hex(0xC9_8D66), hex(0xF2_CDA4)],
        &[
            (2, 1, VEIN),
            (7, 3, FLECK),
            (8, 8, FORK),
            (1, 10, FLAKE),
            (13, 2, FLECK),
            (5, 14, FLECK),
        ],
    )
}

fn set_into_stone([dark, middle, glint]: [Rgb; 3], nuggets: &[(i32, i32, Stamp)]) -> Canvas {
    let mut canvas = stone();
    let cells = |x: i32, y: i32, stamp: Stamp| {
        stamp.iter().zip(y..).flat_map(move |(row, y)| {
            row.bytes()
                .zip(x..)
                .filter(|&(cell, _)| cell != b'.')
                .map(move |(cell, x)| (x, y, cell))
        })
    };
    // A shadow below each nugget first, so that no nugget's shadow covers another.
    for &(x, y, stamp) in nuggets {
        for (x, y, _) in cells(x, y, stamp) {
            let [r, g, b, _] = canvas.get(x, y + 1);
            canvas.put(x, y + 1, shade([r, g, b], -1, 30));
        }
    }
    for &(x, y, stamp) in nuggets {
        for (x, y, cell) in cells(x, y, stamp) {
            let color = match cell {
                b'd' => dark,
                b'm' => middle,
                _ => glint,
            };
            canvas.put(x, y, color);
        }
    }
    canvas
}
