//! Stone, cobble and bedrock.

use super::canvas::{Canvas, opaque};
use super::cells::Cells;
use super::noise::{self, hash};
use super::palette::{hex, ramp};

/// Bedded grey rock with a few chipped fissures. Quiet, because it covers whole cliffs. The ores
/// are set into it.
pub fn stone() -> Canvas {
    let shades = ramp(hex(0x85_7F7A), 11);
    let bands = noise::bands(
        11,
        |x, y| {
            3 * noise::value(12, x, y, 8, 4)
                + 2 * noise::value(13, x, y, 4, 2)
                + noise::value(14, x, y, 2, 2)
        },
        &[14, 36, 34, 16],
    );
    let mut canvas = Canvas::from_fn(|x, y| opaque(shades[bands.at(x, y)]));

    // Each fissure is a dark line with its lower lip catching the light.
    const FISSURES: [&[(i32, i32)]; 4] = [
        &[(1, 3), (2, 3), (3, 4), (4, 4), (5, 4)],
        &[(9, 6), (10, 6), (11, 5), (12, 5)],
        &[(4, 11), (5, 11), (6, 11), (7, 12), (8, 12)],
        &[(13, 13), (14, 14), (15, 14), (16, 14)],
    ];
    for fissure in FISSURES {
        for &(x, y) in fissure {
            canvas.put(x, y, shades[0]);
            canvas.put(x, y + 1, shades[4]);
        }
    }
    canvas
}

/// Rounded loose stones bedded in dark mortar, lit from the upper left.
pub fn cobble() -> Canvas {
    let cells = Cells::new(21, 3, 3, 26);
    let mortar = hex(0x4C_4543);
    let shades = ramp(hex(0x8C_847B), 13);
    Canvas::from_fn(|x, y| {
        if cells.seam(x, y) {
            return opaque(mortar);
        }
        let stone = cells.at(x, y) as i32;
        let tone = 2 + (hash(22, stone, 0) % 3) as i32 - 1;
        let lit = cells.seam(x - 1, y) || cells.seam(x, y - 1);
        let shaded = cells.seam(x + 1, y) || cells.seam(x, y + 1);
        let mut level = tone + i32::from(lit) - i32::from(shaded);
        if hash(23, x, y).is_multiple_of(9) {
            level -= 1;
        }
        opaque(shades[level.clamp(0, 4) as usize])
    })
}

/// Dark, hard-edged shards with much more contrast than any other rock.
pub fn bedrock() -> Canvas {
    let shards = Cells::new(35, 5, 5, 30);
    let shades = [
        hex(0x1F_1B22),
        hex(0x33_2D35),
        hex(0x4B_434A),
        hex(0x6A_6064),
        hex(0x8E_8383),
    ];
    Canvas::from_fn(|x, y| {
        let shard = shards.at(x, y) as i32;
        let tone = [0, 1, 1, 1, 2, 2, 3, 4][(hash(36, shard, 1) % 8) as usize];
        let edge = shards.at(x, y - 1) as i32 != shard;
        let pit = hash(33, x, y).is_multiple_of(11);
        let level = tone + i32::from(edge) - 2 * i32::from(pit);
        opaque(shades[level.clamp(0, 4) as usize])
    })
}
