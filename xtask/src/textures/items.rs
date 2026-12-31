//! What is held but not placed: materials and tools. Each picture is a shape with holes around
//! it, which the renderer gives a thickness, so every pixel is either full or empty.
//!
//! A shape is drawn as rows of marks and shaded by itself: light falls from the upper left, as
//! on the blocks.

use super::Painter;
use super::canvas::{Canvas, SIZE};
use super::noise::hash;
use super::palette::{Rgb, hex, ramp};

/// Every item picture of the base pack, by name.
pub const PAINTERS: &[(&str, Painter)] = &[
    ("item/berries", berries),
    ("item/coal", coal),
    ("item/copper_ingot", copper_ingot),
    ("item/gold_ingot", gold_ingot),
    ("item/iron_axe", || axe(&IRON)),
    ("item/iron_ingot", iron_ingot),
    ("item/iron_pickaxe", || pickaxe(&IRON)),
    ("item/iron_shovel", || shovel(&IRON)),
    ("item/raw_copper", raw_copper),
    ("item/raw_gold", raw_gold),
    ("item/raw_iron", raw_iron),
    ("item/starstone", starstone),
    ("item/starstone_axe", || axe(&STARSTONE)),
    ("item/starstone_pickaxe", || pickaxe(&STARSTONE)),
    ("item/starstone_shovel", || shovel(&STARSTONE)),
    ("item/stick", stick),
    ("item/stone_axe", || axe(&STONE)),
    ("item/stone_pickaxe", || pickaxe(&STONE)),
    ("item/stone_shovel", || shovel(&STONE)),
    ("item/wood_axe", || axe(&WOOD)),
    ("item/wood_pickaxe", || pickaxe(&WOOD)),
    ("item/wood_shovel", || shovel(&WOOD)),
];

/// Rows of a shape: `#` belongs to it, `.` does not.
type Shape = &'static [&'static str];
/// Five shades from dark to light.
type Shades = [Rgb; 5];

fn holds(shape: Shape, x: i32, y: i32) -> bool {
    let row = usize::try_from(y).ok().and_then(|y| shape.get(y));
    let mark = row.and_then(|row| row.as_bytes().get(usize::try_from(x).ok()?));
    mark == Some(&b'#')
}

/// Which of five shades a pixel of the shape has: its upper left edge is lit, its lower right one
/// lies in shadow.
fn tone(shape: Shape, x: i32, y: i32) -> usize {
    let open = |dx: i32, dy: i32| !holds(shape, x + dx, y + dy);
    if open(1, 1) && (open(1, 0) || open(0, 1)) {
        0
    } else if open(-1, 0) && open(0, -1) {
        4
    } else if open(-1, 0) || open(0, -1) {
        3
    } else if open(1, 0) || open(0, 1) {
        1
    } else {
        2
    }
}

/// Draws a shape with its corner at `(left, top)`. `paint` gets the place in the shape and its
/// tone.
fn draw(
    canvas: &mut Canvas,
    (left, top): (i32, i32),
    shape: Shape,
    paint: impl Fn(i32, i32, usize) -> Rgb,
) {
    for y in 0..shape.len() as i32 {
        for x in 0..SIZE {
            if holds(shape, x, y) {
                canvas.put(left + x, top + y, paint(x, y, tone(shape, x, y)));
            }
        }
    }
}

fn empty() -> Canvas {
    Canvas::filled([0; 4])
}

fn wood() -> Shades {
    ramp(hex(0x8A_6440), 16)
}

// Materials.

/// A crooked twig with the stub of a branch.
fn stick() -> Canvas {
    const TWIG: Shape = &[
        "..........##",
        ".........###",
        "........###.",
        "..##....##..",
        "..###..###..",
        "....#####...",
        "....###.....",
        "...###......",
        "..###.......",
        "..##........",
        ".###........",
        "###.........",
        "##..........",
    ];
    let wood = wood();
    let mut canvas = empty();
    draw(&mut canvas, (2, 1), TWIG, |x, y, tone| {
        wood[tone.saturating_sub(usize::from(hash(301, x, y).is_multiple_of(5)))]
    });
    canvas
}

/// A lump that broke along flat faces.
fn coal() -> Canvas {
    const LUMP: Shape = &[
        "....#####...",
        "..#########.",
        ".###########",
        "############",
        "############",
        "############",
        ".###########",
        ".##########.",
        "..########..",
        "....####....",
    ];
    // Darker below these breaks.
    const BREAKS: Shape = &[
        "............",
        "......#.....",
        ".....#......",
        "....#...#...",
        "..##...#....",
        ".....##.....",
        "....#....#..",
        "...#....#...",
        ".......#....",
        "............",
    ];
    let shades = [
        hex(0x16_141A),
        hex(0x25_2229),
        hex(0x36_323C),
        hex(0x4E_4957),
        hex(0x7D_7788),
    ];
    let mut canvas = empty();
    draw(&mut canvas, (2, 3), LUMP, |x, y, tone| {
        if holds(BREAKS, x, y) {
            shades[0]
        } else if holds(BREAKS, x, y - 1) || holds(BREAKS, x - 1, y) {
            shades[3]
        } else {
            shades[tone]
        }
    });
    canvas
}

/// Slabs of rust, stacked askew.
fn raw_iron() -> Canvas {
    const LOW: Shape = &[
        ".##########.",
        "############",
        "############",
        ".##########.",
        "..########..",
    ];
    const HIGH: Shape = &[
        "..######.",
        ".########",
        "#########",
        "#######..",
        ".####....",
    ];
    let shades = ramp(hex(0xC2_8562), 20);
    let mut canvas = empty();
    for (at, shape, seed) in [((2, 8), LOW, 302), ((3, 3), HIGH, 303)] {
        draw(&mut canvas, at, shape, |x, y, tone| {
            shades[tone.saturating_sub(usize::from(hash(seed, x / 2, y).is_multiple_of(4)))]
        });
    }
    canvas
}

/// Three round knobs grown together, with green where the air got at them.
fn raw_copper() -> Canvas {
    const LARGE: Shape = &[
        "..####..", ".######.", "########", "########", "########", ".######.", "..####..",
    ];
    const SMALL: Shape = &[".####.", "######", "######", "######", ".####."];
    let shades = ramp(hex(0xC4_6A3C), 20);
    let green = ramp(hex(0x5A_A08C), 16);
    let mut canvas = empty();
    let knobs = [
        ((8, 2), SMALL, 304),
        ((2, 4), LARGE, 305),
        ((7, 8), SMALL, 306),
    ];
    for (at, shape, seed) in knobs {
        draw(&mut canvas, at, shape, |x, y, tone| {
            if hash(seed, x, y).is_multiple_of(6) {
                green[tone.max(1)]
            } else {
                shades[tone]
            }
        });
    }
    canvas
}

/// A flat nugget with a bent rim and two crumbs.
fn raw_gold() -> Canvas {
    const NUGGET: Shape = &[
        "......###..",
        "...#######.",
        ".##########",
        "###########",
        "##########.",
        ".########..",
        "..#####....",
    ];
    const CRUMB: Shape = &[".##", "###", "##."];
    let shades = gold_shades();
    let mut canvas = empty();
    draw(&mut canvas, (2, 3), NUGGET, |x, y, tone| {
        // Dents.
        match (x, y) {
            (4, 3) | (7, 2) | (5, 4) => shades[1],
            (5, 3) | (8, 2) => shades[4],
            _ => shades[tone],
        }
    });
    draw(&mut canvas, (9, 10), CRUMB, |_, _, tone| shades[tone]);
    draw(&mut canvas, (4, 11), &["##", "##"], |x, y, _| {
        shades[if x + y == 0 { 4 } else { 1 }]
    });
    canvas
}

fn gold_shades() -> Shades {
    [
        hex(0x8A_5424),
        hex(0xC2_8A28),
        hex(0xE6_B436),
        hex(0xF6_D258),
        hex(0xFF_F0AA),
    ]
}

/// A bar seen from the front and a little from above: its top narrows, and its front carries the
/// mark of the metal.
fn ingot(shades: &Shades, mark: Shape) -> Canvas {
    let mut canvas = empty();
    for y in 0..9 {
        // The top slopes away, the front is upright.
        let inset = (3 - y).max(0);
        for x in inset..14 - inset {
            let edge = (x == inset, x == 13 - inset);
            let color = match (y, edge) {
                (0, _) => shades[4],
                (1..=3, (true, _)) => shades[4],
                (1..=3, (_, true)) => shades[2],
                (1..=3, _) => shades[3],
                (4, _) => shades[4],
                (8, _) | (_, (_, true)) => shades[0],
                (_, (true, _)) => shades[3],
                _ if holds(mark, x - 1, y - 5) => shades[0],
                _ => shades[2 - usize::from(y == 7)],
            };
            canvas.put(1 + x, 4 + y, color);
        }
    }
    canvas
}

fn iron_ingot() -> Canvas {
    let shades = [
        hex(0x6E_6878),
        hex(0x98_96A0),
        hex(0xB8_B9BF),
        hex(0xD3_D4D6),
        hex(0xF2_F0EA),
    ];
    ingot(&shades, &["............", "..########..", "............"])
}

fn copper_ingot() -> Canvas {
    ingot(
        &ramp(hex(0xC2_7048), 20),
        &[".....##.....", "....####....", ".....##....."],
    )
}

fn gold_ingot() -> Canvas {
    ingot(
        &gold_shades(),
        &["...#....#...", "..##.##.##..", "...#....#..."],
    )
}

fn starstone_shades() -> Shades {
    [
        hex(0x3B_2C72),
        hex(0x55_43A0),
        hex(0x73_60C8),
        hex(0x93_83E4),
        hex(0xBF_B4F6),
    ]
}

/// A tall splinter and a short one, with a star inside.
fn starstone() -> Canvas {
    const TALL: Shape = &[
        "...#...", "..###..", "..###..", ".#####.", ".#####.", "#######", "#######", "#######",
        "#######", "#######", ".#####.", ".#####.", "..###..",
    ];
    const SHORT: Shape = &[
        "..#..", ".###.", ".###.", "#####", "#####", "#####", ".###.",
    ];
    let shades = starstone_shades();
    // Two faces that meet in an upright edge.
    let facets = |edge: i32| {
        move |x: i32, _: i32, tone: usize| match (x.cmp(&edge), tone) {
            (_, 0) => shades[0],
            (std::cmp::Ordering::Less, tone) => shades[tone.max(3)],
            (std::cmp::Ordering::Equal, _) => shades[4],
            (std::cmp::Ordering::Greater, _) => shades[1],
        }
    };
    let mut canvas = empty();
    draw(&mut canvas, (9, 7), SHORT, facets(2));
    draw(&mut canvas, (2, 1), TALL, facets(3));
    star(&mut canvas, 6, 7);
    canvas
}

/// A glint with four short rays.
fn star(canvas: &mut Canvas, x: i32, y: i32) {
    for (dx, dy) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
        canvas.put(x + dx, y + dy, starstone_shades()[4]);
    }
    canvas.put(x, y, hex(0xF9_F6FF));
}

/// Three berries on a stem with two leaves.
fn berries() -> Canvas {
    const BERRY: Shape = &[".###.", "#####", "#####", "#####", ".###."];
    const LEAF: Shape = &[".####", "#####", "###.."];
    const OTHER: Shape = &["###..", "#####", "..###"];
    let red = ramp(hex(0xC4_3440), 20);
    let green = ramp(hex(0x5C_8A3C), 18);
    let mut canvas = empty();
    for (x, y) in [
        (7, 1),
        (7, 2),
        (7, 3),
        (6, 4),
        (8, 4),
        (5, 5),
        (9, 5),
        (7, 5),
    ] {
        canvas.put(x, y, wood()[1 + usize::from(y < 3)]);
    }
    draw(&mut canvas, (2, 1), LEAF, |_, _, tone| green[tone]);
    draw(&mut canvas, (8, 1), OTHER, |_, _, tone| green[tone]);
    for at in [(2, 6), (9, 6), (5, 10)] {
        draw(&mut canvas, at, BERRY, |x, y, tone| {
            if (x, y) == (1, 1) {
                hex(0xFF_D8C8)
            } else {
                red[tone.min(3)]
            }
        });
    }
    canvas
}

// Tools.

/// What the head of a tool is made of.
struct Material {
    shades: fn() -> Shades,
    /// Changes the tone of a pixel, for what one sees of the material itself.
    grain: fn(i32, i32, usize) -> usize,
    glints: bool,
}

const WOOD: Material = Material {
    shades: || ramp(hex(0xB4_8A58), 16),
    // Growth rings, along the head.
    grain: |x, y, tone| tone.saturating_sub(usize::from((x + y) % 3 == 0)),
    glints: false,
};
const STONE: Material = Material {
    shades: || ramp(hex(0x86_8290), 18),
    // Chipped.
    grain: |x, y, tone| match hash(307, x, y) % 5 {
        0 => tone.saturating_sub(1),
        1 => (tone + 1).min(4),
        _ => tone,
    },
    glints: false,
};
const IRON: Material = Material {
    shades: || {
        [
            hex(0x6E_6878),
            hex(0x9C_9AA4),
            hex(0xC2_C3C8),
            hex(0xDE_DEDE),
            hex(0xFA_F7F0),
        ]
    },
    grain: |_, _, tone| tone,
    glints: false,
};
const STARSTONE: Material = Material {
    shades: starstone_shades,
    grain: |_, _, tone| tone,
    glints: true,
};

/// The handle goes down to the right from `start`, two pixels wide, with a band of cord below the
/// head and a dark knob at its end.
fn tool(material: &Material, start: i32, head: Shape, glint: (i32, i32)) -> Canvas {
    let wood = wood();
    let mut canvas = empty();
    for i in start..15 {
        let (lit, dark) = match i - start {
            _ if i >= 13 => (1, 0),
            5 => (4, 3),
            _ => (3, 1),
        };
        canvas.put(i, i - 1, wood[lit]);
        canvas.put(i, i, wood[lit.max(2) - usize::from(i >= 13)]);
        canvas.put(i - 1, i, wood[dark]);
    }
    let shades = (material.shades)();
    draw(&mut canvas, (0, 0), head, |x, y, tone| {
        shades[(material.grain)(x, y, tone)]
    });
    if material.glints {
        star(&mut canvas, glint.0, glint.1);
    }
    canvas
}

fn pickaxe(material: &Material) -> Canvas {
    const HEAD: Shape = &[
        "................",
        "......#####.....",
        "....#########...",
        "...#####..####..",
        "..######........",
        "..#####.........",
        ".#####..........",
        ".####...........",
        ".###............",
        ".##.............",
        ".###............",
        "..##............",
        "..##............",
        "...#............",
    ];
    tool(material, 6, HEAD, (4, 4))
}

fn axe(material: &Material) -> Canvas {
    const HEAD: Shape = &[
        "................",
        ".....##.........",
        "....#####.......",
        "...########.....",
        "..########......",
        ".########.......",
        ".#######........",
        ".######.........",
        ".######.........",
        ".#####..........",
        "..###...........",
        "...#............",
    ];
    tool(material, 6, HEAD, (3, 7))
}

fn shovel(material: &Material) -> Canvas {
    const HEAD: Shape = &[
        "................",
        "..#####.........",
        ".#######........",
        ".########.......",
        ".########.......",
        ".########.......",
        ".########.......",
        "..#######.......",
        "...#####........",
    ];
    tool(material, 8, HEAD, (4, 4))
}
