//! Small plants, which stand on two crossed planes: cutouts whose lowest row touches the ground.

use super::canvas::{Canvas, SIZE, opaque, with_alpha};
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

/// Paints a plant drawn as rows of characters, from the top, with the colour of each character.
/// Holes keep `behind`, so that filtering pulls in no dark fringe.
fn drawn(rows: &[&str; 16], behind: Rgb, color: impl Fn(u8) -> Rgb) -> Canvas {
    let mut canvas = Canvas::filled(with_alpha(behind, 0));
    for (cells, y) in rows.iter().zip(0..) {
        for (cell, x) in cells.bytes().zip(0..) {
            if cell != b'.' {
                canvas.put(x, y, color(cell));
            }
        }
    }
    canvas
}

/// Arching fronds with leaflets on both sides, in grey for the grass tint.
pub fn fern() -> Canvas {
    const ROWS: [&str; 16] = [
        "................",
        ".......l........",
        "......lml.......",
        ".......m.l......",
        "..ll..lml...ll..",
        ".l.ml..m...lm.l.",
        "l..lml.ml.lml..l",
        "..l.mll.mllm.l..",
        ".l.l.ml.m.lm.l.l",
        "d....lm.mml....d",
        "......ml.m......",
        "....llmm.mll....",
        ".......mmm......",
        ".....ddmdmdd....",
        ".......dm.......",
        "........d.......",
    ];
    drawn(&ROWS, grey(140), |cell| {
        grey(match cell {
            b'l' => 214,
            b'm' => 170,
            _ => 122,
        })
    })
}

/// Three small blue flowers on thin stems.
pub fn skyflax() -> Canvas {
    const ROWS: [&str; 16] = [
        "................",
        "................",
        "......ab........",
        ".....abyb.......",
        "......bc....ab..",
        "......s....abyb.",
        "..ab..s.....bc..",
        ".abyb.s.....s...",
        "..bc..s....s....",
        "...s..s....s....",
        "...s..sl..s.....",
        "...sl.s..ls.....",
        "....s.s..s......",
        "....ls.s.s......",
        ".....sss.s......",
        "......ss.s......",
    ];
    let stem = ramp(hex(0x5C_8A46), 14);
    let petal = ramp(hex(0x4E_7ED8), 16);
    drawn(&ROWS, stem[2], |cell| match cell {
        b'a' => petal[4],
        b'b' => petal[2],
        b'c' => petal[0],
        b'y' => hex(0xF6_E27A),
        b'l' => stem[3],
        _ => stem[1],
    })
}

/// One wide white flower, of six pointed petals about a golden middle.
pub fn moonpetal() -> Canvas {
    const ROWS: [&str; 16] = [
        "................",
        ".......a........",
        "......aab.......",
        "..a...abb...a...",
        "..aab.abb.abb...",
        "...aabbycabbc...",
        "....bbyyyccc....",
        "...abbcycbbbc...",
        "..abc.abc..bcc..",
        "..c...abc....c..",
        ".......c........",
        ".......s........",
        "....ll.s........",
        ".....lls..ll....",
        ".......s.ll.....",
        ".......sll......",
    ];
    let stem = ramp(hex(0x5E_8456), 14);
    let petal = [hex(0xFB_F8EE), hex(0xDC_DAE4), hex(0xAC_A8C4)];
    drawn(&ROWS, petal[1], |cell| match cell {
        b'a' => petal[0],
        b'b' => petal[1],
        b'c' => petal[2],
        b'y' => hex(0xEE_B43C),
        b'l' => stem[3],
        _ => stem[1],
    })
}

/// A dry, forked shrub without a leaf.
pub fn dead_bush() -> Canvas {
    const ROWS: [&str; 16] = [
        "................",
        "................",
        "..l.......l.....",
        "..m..l....m..l..",
        "l..m.m...m...m..",
        "m...mm..lm..m...",
        ".m...m..mm.m..l.",
        "..mm.m...mmm.mm.",
        "....mmm..md.mm..",
        "..l...dm.mm.d...",
        "..mm...mmmdm....",
        "....mm..mmd.....",
        "......mdmd......",
        ".......mmd......",
        ".......md.......",
        ".......md.......",
    ];
    let wood = ramp(hex(0x8E_6840), 14);
    drawn(&ROWS, wood[2], |cell| match cell {
        b'l' => wood[4],
        b'm' => wood[2],
        _ => wood[0],
    })
}

/// A low round bush with clusters of red berries.
pub fn berry_bush() -> Canvas {
    const ROWS: [&str; 16] = [
        "................",
        "................",
        "................",
        "................",
        "................",
        ".....ll..ll.....",
        "...llmmllmmll...",
        "..lmmrRmmmmmml..",
        ".lmmmrrmdlmrRml.",
        ".mmdlmmmmmmrrmd.",
        "lmrRmmdlmmmmmmml",
        "mmrrmmmmmrRmdmmd",
        "dmmmdmmmmrrmmmd.",
        ".dmmmmdmmmmmdd..",
        "..ddmm.ddmmd....",
        ".....d...d......",
    ];
    let leaf = ramp(hex(0x3E_6A3A), 15);
    drawn(&ROWS, leaf[1], |cell| match cell {
        b'l' => leaf[4],
        b'm' => leaf[2],
        b'd' => leaf[0],
        b'R' => hex(0xF2_6A6E),
        _ => hex(0xB8_2448),
    })
}

fn cactus_green() -> [Rgb; 5] {
    ramp(hex(0x52_8A4C), 14)
}

/// The side of a cactus: upright ribs with tufts of pale spines down their crests.
pub fn cactus_side() -> Canvas {
    let green = cactus_green();
    let spine = hex(0xF0_E8C4);
    let mut canvas = Canvas::from_fn(|x, y| {
        let level = match x % 4 {
            0 => 0,
            1 => 3,
            2 => 2,
            _ => 1,
        };
        let fleck = usize::from(level == 2 && hash(291, x, y).is_multiple_of(6));
        opaque(green[level - fleck])
    });
    // Each rib starts its tufts at a height of its own, so that they do not line up aslant.
    for (rib, first) in (0..).zip([1, 5, 2, 6]) {
        for tuft in 0..2 {
            let (x, y) = (4 * rib + 1, 8 * tuft + first);
            canvas.put(x, y, spine);
            canvas.put(x, y + 1, green[0]);
        }
    }
    canvas
}

/// The cut top: ribs running out from a pale heart to a ring of spines.
pub fn cactus_top() -> Canvas {
    let green = cactus_green();
    let spine = hex(0xF0_E8C4);
    let mut canvas = Canvas::from_fn(|x, y| {
        let (dx, dy) = (2 * x - 15, 2 * y - 15);
        let edge = dx.abs().max(dy.abs());
        let round = (dx * dx + dy * dy).isqrt();
        let spoke = dx.abs() <= 1 || dy.abs() <= 1 || (dx.abs() - dy.abs()).abs() <= 1;
        let level = if edge >= 15 {
            0
        } else if round <= 4 {
            4
        } else if edge >= 13 {
            1 + usize::from(x + y < 15)
        } else if spoke {
            1
        } else {
            3
        };
        opaque(green[level])
    });
    for (x, y) in [
        (2, 2),
        (7, 2),
        (12, 2),
        (2, 7),
        (13, 8),
        (3, 12),
        (8, 13),
        (13, 13),
    ] {
        canvas.put(x, y, spine);
    }
    canvas
}
