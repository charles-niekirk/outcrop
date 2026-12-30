//! Ores: nuggets set into stone. They differ in shape as well as colour.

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

/// Round, rough knobs of an orange metal, with green where the air got at it.
pub fn copper() -> Canvas {
    const KNOB: Stamp = &[".ml.", "dmml", "ddmm", ".dd."];
    const BUD: Stamp = &[".l.", "dml", ".d."];
    const PIP: Stamp = &["ml", "dm"];
    let mut canvas = set_into_stone(
        [hex(0x8A_4230), hex(0xC4_6A3C), hex(0xF0_A46C)],
        &[
            (1, 1, KNOB),
            (9, 2, BUD),
            (13, 7, PIP),
            (6, 7, KNOB),
            (2, 12, BUD),
            (11, 11, KNOB),
        ],
    );
    // Green patina, where it sits on the knobs and next to them.
    for (x, y) in [(2, 3), (3, 4), (10, 4), (7, 10), (8, 9), (12, 13), (3, 14)] {
        canvas.put(x, y, hex(0x46_9C82));
    }
    for (x, y) in [(3, 3), (8, 10), (13, 13)] {
        canvas.put(x, y, hex(0x7C_CCA8));
    }
    canvas
}

/// Small bright grains, strung out in two bands.
pub fn gold() -> Canvas {
    const GRAIN: Stamp = &["lm", "md"];
    const DROP: Stamp = &[".l", "lm", "md"];
    const SPECK: Stamp = &["l"];
    const BEAD: Stamp = &[".l.", "lmm", ".d."];
    set_into_stone(
        [hex(0xA8_6A14), hex(0xEC_B424), hex(0xFF_EC80)],
        &[
            (2, 5, BEAD),
            (6, 3, GRAIN),
            (10, 1, DROP),
            (13, 3, SPECK),
            (1, 9, SPECK),
            (4, 13, GRAIN),
            (8, 11, BEAD),
            (12, 9, DROP),
            (14, 13, SPECK),
            (9, 6, SPECK),
        ],
    )
}

/// Little four-pointed stars of a pale violet crystal.
pub fn starstone() -> Canvas {
    const STAR: Stamp = &["..m..", "..l..", "mllld", "..m..", "..d.."];
    const TWINKLE: Stamp = &[".m.", "mld", ".d."];
    const SPARK: Stamp = &["l"];
    set_into_stone(
        [hex(0x4C_3A9C), hex(0x8C_78E8), hex(0xEE_E6FF)],
        &[
            (1, 1, STAR),
            (10, 4, STAR),
            (4, 10, TWINKLE),
            (9, 12, TWINKLE),
            (8, 1, SPARK),
            (1, 8, SPARK),
            (14, 13, SPARK),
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
