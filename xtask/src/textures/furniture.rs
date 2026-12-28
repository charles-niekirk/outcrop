//! What the player builds to work with: the crafting table, the kiln that is the furnace and the
//! strongbox that is the chest.

use super::canvas::{Canvas, opaque};
use super::noise::hash;
use super::palette::{Rgb, hex, ramp, shade};

/// Fills a rectangle, the ends included.
fn fill(canvas: &mut Canvas, [left, top, right, bottom]: [i32; 4], color: Rgb) {
    for y in top..=bottom {
        for x in left..=right {
            canvas.put(x, y, color);
        }
    }
}

fn oak() -> [Rgb; 5] {
    ramp(hex(0xA8_7A48), 13)
}

/// A frame of pale wood around a slate work mat with chalk marks on it.
pub fn crafting_table_top() -> Canvas {
    let wood = oak();
    let slate = ramp(hex(0x46_4A5A), 10);
    let chalk = hex(0xDC_D8CC);
    let mut canvas = Canvas::filled(opaque(wood[2]));
    fill(&mut canvas, [0, 0, 15, 0], wood[4]);
    fill(&mut canvas, [0, 0, 0, 15], wood[3]);
    fill(&mut canvas, [0, 15, 15, 15], wood[0]);
    fill(&mut canvas, [15, 1, 15, 15], wood[1]);
    fill(&mut canvas, [2, 2, 13, 13], wood[0]);
    fill(&mut canvas, [3, 3, 13, 13], slate[2]);
    fill(&mut canvas, [3, 13, 13, 13], slate[3]);
    // The pegs of the frame.
    for (x, y) in [(1, 1), (14, 1), (1, 14), (14, 14)] {
        canvas.put(x, y, wood[0]);
    }
    // A circle struck with a compass, a straight line and the ticks of a rule.
    for (x, y) in [
        (6, 4),
        (7, 4),
        (5, 5),
        (8, 5),
        (4, 6),
        (9, 6),
        (4, 7),
        (9, 7),
        (5, 8),
        (8, 8),
        (6, 9),
        (7, 9),
    ] {
        canvas.put(x, y, chalk);
    }
    for i in 0..6 {
        canvas.put(7 + i, 11 - i, shade(chalk, -1, 25));
    }
    for x in [4, 6, 8, 10, 12] {
        canvas.put(x, 12, chalk);
    }
    canvas
}

/// A workbench from the side: the thick top, two legs, a drawer between them and a shelf.
pub fn crafting_table_side() -> Canvas {
    let wood = oak();
    let dark = ramp(hex(0x5C_3E2C), 12);
    let brass = ramp(hex(0xC8_A048), 14);
    let mut canvas = Canvas::filled(opaque(dark[0]));
    // The top.
    fill(&mut canvas, [0, 0, 15, 0], wood[4]);
    fill(&mut canvas, [0, 1, 15, 2], wood[2]);
    fill(&mut canvas, [0, 3, 15, 3], wood[0]);
    // The legs, lit from the left.
    for left in [0, 13] {
        fill(&mut canvas, [left, 4, left, 15], wood[3]);
        fill(&mut canvas, [left + 1, 4, left + 1, 15], wood[2]);
        fill(&mut canvas, [left + 2, 4, left + 2, 15], wood[1]);
    }
    // The drawer and its knob.
    fill(&mut canvas, [4, 5, 11, 5], wood[3]);
    fill(&mut canvas, [4, 6, 11, 8], wood[1]);
    fill(&mut canvas, [4, 9, 11, 9], dark[1]);
    fill(&mut canvas, [7, 7, 8, 7], brass[3]);
    fill(&mut canvas, [7, 8, 8, 8], brass[0]);
    // The shelf, with a coil of cord and a block of wood on it.
    fill(&mut canvas, [3, 13, 12, 13], wood[3]);
    fill(&mut canvas, [3, 14, 12, 14], wood[0]);
    fill(&mut canvas, [4, 11, 6, 12], brass[1]);
    fill(&mut canvas, [4, 11, 6, 11], brass[2]);
    fill(&mut canvas, [8, 12, 11, 12], wood[1]);
    fill(&mut canvas, [8, 11, 10, 11], wood[2]);
    canvas
}

fn kiln_stone() -> [Rgb; 5] {
    ramp(hex(0x77_6C68), 12)
}

/// Large fired stones bound with an iron band at the head, the joint the background of all the
/// kiln's faces.
pub fn furnace_side() -> Canvas {
    let stone = kiln_stone();
    let iron = ramp(hex(0x4E_4856), 14);
    let joint = hex(0x3E_3638);
    let mut canvas = Canvas::filled(opaque(joint));
    for (left, top, right, bottom) in [
        (0, 3, 6, 8),
        (8, 3, 15, 8),
        (0, 10, 3, 15),
        (5, 10, 11, 15),
        (13, 10, 15, 15),
    ] {
        fill(&mut canvas, [left, top, right, bottom], stone[2]);
        fill(&mut canvas, [left, top, right, top], stone[3]);
        fill(&mut canvas, [left, top, left, bottom], stone[3]);
        fill(&mut canvas, [left + 1, bottom, right, bottom], stone[1]);
        fill(&mut canvas, [right, top + 1, right, bottom], stone[1]);
    }
    for y in 4..15 {
        for x in 0..16 {
            if hash(241, x, y).is_multiple_of(11) && canvas.get(x, y) == opaque(stone[2]) {
                canvas.put(x, y, stone[1]);
            }
        }
    }
    fill(&mut canvas, [0, 0, 15, 0], iron[3]);
    fill(&mut canvas, [0, 1, 15, 1], iron[2]);
    fill(&mut canvas, [0, 2, 15, 2], joint);
    for x in [2, 7, 12] {
        canvas.put(x, 0, iron[4]);
        canvas.put(x, 1, iron[0]);
    }
    canvas
}

/// The top of the kiln: a slab of stone with a round flue in its middle.
pub fn furnace_top() -> Canvas {
    let stone = kiln_stone();
    let soot = hex(0x1E_191C);
    Canvas::from_fn(|x, y| {
        let (dx, dy) = (2 * x - 15, 2 * y - 15);
        let round = (dx * dx + dy * dy).isqrt();
        let color = if x == 0 || y == 0 {
            stone[3]
        } else if x == 15 || y == 15 {
            stone[1]
        } else if round <= 6 {
            soot
        } else if round <= 9 {
            // The rim of the flue: lit where it faces the upper left from across the hole.
            stone[if dx + dy > 0 { 4 } else { 0 }]
        } else {
            stone[2 - usize::from(hash(242, x, y).is_multiple_of(8))]
        };
        opaque(color)
    })
}

/// Columns that the arch of the fire mouth covers, and the first row of each.
const MOUTH: [(i32, i32); 10] = [
    (3, 8),
    (4, 7),
    (5, 6),
    (6, 5),
    (7, 5),
    (8, 5),
    (9, 5),
    (10, 6),
    (11, 7),
    (12, 8),
];
/// The row under the mouth.
const SILL: i32 = 13;

/// The front of the kiln with its arched mouth, dark but for the ash on its floor.
pub fn furnace_front() -> Canvas {
    let mut canvas = mouth(hex(0x19_1416));
    for (x, _) in MOUTH {
        canvas.put(
            x,
            SILL - 1,
            hex(if x % 3 == 0 { 0x6E_6666 } else { 0x4E_4648 }),
        );
    }
    grate(&mut canvas);
    canvas
}

/// The frames of the fire.
pub const FIRE_FRAMES: u32 = 4;

/// The same with a fire in it, which flickers.
pub fn furnace_front_lit(frame: u32) -> Canvas {
    let fire = [
        hex(0xA8_2E1C),
        hex(0xE0_5A22),
        hex(0xF9_9430),
        hex(0xFF_D258),
        hex(0xFF_F2B4),
    ];
    let mut canvas = mouth(hex(0x4A_1C18));
    for (x, top) in MOUTH {
        // A tongue of flame in each column, up to the arch at most.
        let height = 2 + (hash(243 + frame, x, 0) % 5) as i32;
        for up in 0..height.min(SILL - top) {
            let heat = (4 * (height - up) / height) as usize;
            canvas.put(x, SILL - 1 - up, fire[heat]);
        }
        canvas.put(
            x,
            SILL - 1,
            fire[3 + (hash(247 + frame, x, 1) % 2) as usize],
        );
    }
    grate(&mut canvas);
    // The glow on the sill and through the vents above.
    for (x, _) in MOUTH {
        canvas.put(x, SILL, fire[1]);
    }
    for x in [6, 9] {
        canvas.put(x, 3, fire[2]);
    }
    canvas
}

/// The front without its fire: the stones of the sides, vents, and the arch in `inside`.
fn mouth(inside: Rgb) -> Canvas {
    let stone = kiln_stone();
    let mut canvas = furnace_side();
    // One large lintel where the courses of the sides would cross the mouth.
    fill(&mut canvas, [1, 3, 14, 14], stone[2]);
    fill(&mut canvas, [1, 3, 14, 3], stone[3]);
    for x in [6, 9] {
        canvas.put(x, 3, hex(0x19_1416));
        canvas.put(x, 4, stone[4]);
    }
    for (x, top) in MOUTH {
        canvas.put(x, top - 1, stone[0]);
        fill(&mut canvas, [x, top, x, SILL - 1], inside);
        canvas.put(x, SILL, stone[4]);
        canvas.put(x, SILL + 1, stone[1]);
    }
    for (x, y) in [(2, 8), (2, 9), (2, 10), (2, 11), (2, 12)] {
        canvas.put(x, y, stone[0]);
        canvas.put(15 - x, y, stone[4]);
    }
    canvas
}

/// Iron bars across the lower half of the mouth.
fn grate(canvas: &mut Canvas) {
    let iron = ramp(hex(0x4E_4856), 14);
    for x in [5, 8, 11] {
        fill(canvas, [x, 9, x, SILL - 1], iron[1]);
    }
    for (x, _) in MOUTH {
        canvas.put(x, 9, iron[2 + usize::from(x < 8)]);
    }
}

fn chest_wood() -> [Rgb; 5] {
    ramp(hex(0x85_5232), 12)
}

/// Upright staves of red-brown wood, on which the fittings go.
fn staves() -> Canvas {
    let wood = chest_wood();
    Canvas::from_fn(|x, y| {
        let level = match x % 4 {
            0 => 0,
            1 => 3,
            _ if hash(251, x, y / 3).is_multiple_of(4) => 1,
            _ => 2,
        };
        opaque(wood[level])
    })
}

fn iron_fittings() -> [Rgb; 5] {
    ramp(hex(0x5A_5664), 15)
}

/// A side of the chest: iron bands along the head and the foot, and the seam of the lid.
fn chest_wall() -> Canvas {
    let iron = iron_fittings();
    let wood = chest_wood();
    let mut canvas = staves();
    for top in [0, 13] {
        fill(&mut canvas, [0, top, 15, top], iron[3]);
        fill(&mut canvas, [0, top + 1, 15, top + 1], iron[2]);
        fill(&mut canvas, [0, top + 2, 15, top + 2], iron[0]);
        for x in [1, 7, 14] {
            canvas.put(x, top + 1, iron[4]);
        }
    }
    fill(&mut canvas, [0, 5, 15, 5], hex(0x33_1C18));
    fill(&mut canvas, [0, 6, 15, 6], wood[4]);
    canvas
}

/// The side with the brass lock.
pub fn chest_front() -> Canvas {
    let brass = ramp(hex(0xD2_A846), 16);
    let mut canvas = chest_wall();
    fill(&mut canvas, [6, 4, 9, 9], brass[2]);
    fill(&mut canvas, [6, 4, 9, 4], brass[4]);
    fill(&mut canvas, [6, 4, 6, 9], brass[3]);
    fill(&mut canvas, [7, 9, 9, 9], brass[0]);
    fill(&mut canvas, [9, 5, 9, 9], brass[1]);
    let hole = hex(0x2A_1A18);
    fill(&mut canvas, [7, 6, 8, 6], hole);
    canvas.put(7, 7, hole);
    canvas
}

/// The other sides, with a ring to carry it by.
pub fn chest_side() -> Canvas {
    let iron = iron_fittings();
    let mut canvas = chest_wall();
    fill(&mut canvas, [6, 7, 9, 7], iron[3]);
    for (x, y) in [(5, 8), (5, 9), (6, 10), (9, 10), (10, 9), (10, 8)] {
        canvas.put(x, y, iron[2]);
    }
    fill(&mut canvas, [7, 11, 8, 11], iron[1]);
    canvas
}

/// The lid: two straps of iron over the staves.
pub fn chest_top() -> Canvas {
    let iron = iron_fittings();
    let wood = chest_wood();
    let mut canvas = staves();
    fill(&mut canvas, [0, 0, 15, 0], wood[4]);
    fill(&mut canvas, [0, 15, 15, 15], wood[0]);
    for left in [2, 11] {
        fill(&mut canvas, [left, 0, left, 15], iron[3]);
        fill(&mut canvas, [left + 1, 0, left + 1, 15], iron[2]);
        fill(&mut canvas, [left + 2, 0, left + 2, 15], iron[0]);
        for y in [2, 13] {
            canvas.put(left + 1, y, iron[4]);
        }
    }
    canvas
}
