//! Blocks that hold a stock of what was dug up. Each is worked in its own way, so that no two
//! differ by colour alone.

use super::canvas::{Canvas, opaque};
use super::cells::Cells;
use super::noise::hash;
use super::palette::{hex, ramp};

/// Bars of pressed coal laid in a herringbone, two squares of four to a bar.
pub fn coal() -> Canvas {
    let shades = [
        hex(0x0F_0E12),
        hex(0x1F_1D23),
        hex(0x2D_2A33),
        hex(0x44_414C),
        hex(0x73_6F7E),
    ];
    Canvas::from_fn(|x, y| {
        // Which quarter of the weave this square is: the left or right end of a lying bar, or
        // the lower or upper end of a standing one.
        let part = (x / 4 - y / 4).rem_euclid(4);
        let (across, down) = (x % 4, y % 4);
        let left = across == 0 && part != 1;
        let right = across == 3 && part != 0;
        let top = down == 0 && part != 2;
        let bottom = down == 3 && part != 3;
        let level = if right || bottom {
            0
        } else if left || top {
            3
        } else if (part == 0 || part == 3) && (across, down) == (2, 1) {
            4
        } else {
            2 - usize::from(hash(231, x, y).is_multiple_of(4))
        };
        opaque(shades[level])
    })
}

/// Tread plate of pale iron: short raised bars, turned one way and the other, lit from above.
pub fn iron() -> Canvas {
    /// One bar in its square: `l` lit, `m` its flank. The squares beside it hold it mirrored.
    const BAR: [&[u8; 8]; 8] = [
        b"........",
        b"........",
        b"..ll....",
        b"..lml...",
        b"...lml..",
        b"....ll..",
        b"........",
        b"........",
    ];
    let shades = ramp(hex(0xB4_B6BC), 22);
    let bar = |x: i32, y: i32| {
        let (x, y) = (x.rem_euclid(16), y.rem_euclid(16));
        let mirrored = (x / 8 + y / 8) % 2 == 1;
        let across = if mirrored { 7 - x % 8 } else { x % 8 };
        BAR[(y % 8) as usize][across as usize]
    };
    Canvas::from_fn(|x, y| {
        let color = match bar(x, y) {
            b'l' => shades[4],
            b'm' => shades[3],
            _ if bar(x, y - 1) != b'.' => shades[0],
            // Long strokes of the brush.
            _ if hash(232, (x + 3 * y) / 5, y).is_multiple_of(5) => shades[1],
            _ => shades[2],
        };
        opaque(color)
    })
}

/// The ends of copper rods, bundled in two staggered rows, with verdigris between them.
pub fn copper() -> Canvas {
    /// One rod end: `l` lit rim, `d` shadowed rim, `h` the gleam, `m` the face.
    const ROD: [&[u8; 8]; 8] = [
        b"..llll..",
        b".lmmmmm.",
        b"lmhhmmmd",
        b"lmhmmmmd",
        b"lmmmmmmd",
        b"lmmmmmdd",
        b".mmmmdd.",
        b"..dddd..",
    ];
    let shades = ramp(hex(0xC2_7048), 14);
    let green = ramp(hex(0x5A_A08C), 14);
    Canvas::from_fn(|x, y| {
        let across = (x + 4 * (y / 8)).rem_euclid(8);
        let color = match ROD[(y % 8) as usize][across as usize] {
            b'l' => shades[3],
            b'h' => shades[4],
            b'd' => shades[0],
            b'm' => shades[2 - usize::from(hash(233, x, y).is_multiple_of(7))],
            _ => green[usize::from(!hash(236, x, y).is_multiple_of(3))],
        };
        opaque(color)
    })
}

/// Gold cast in overlapping scales, each bright on its upper left and rimmed below.
pub fn gold() -> Canvas {
    let shades = [
        hex(0x8A_5424),
        hex(0xC2_8A28),
        hex(0xE6_B436),
        hex(0xF6_D258),
        hex(0xFF_F0AA),
    ];
    // Scales are 8 wide and reach 8 down. A row of them lies over the upper half of the row
    // below it, which is 4 further down and 4 to the side.
    const SCALE: [&[u8; 8]; 8] = [
        b"44333222",
        b"43333222",
        b"33322221",
        b"33222221",
        b"12222210",
        b"01222100",
        b"..0110..",
        b"...00...",
    ];
    let scale = |x: i32, row: i32, down: i32| {
        let across = (x - 4 * row.rem_euclid(2)).rem_euclid(8);
        SCALE[down as usize][across as usize]
    };
    Canvas::from_fn(|x, y| {
        let (row, down) = (y / 4, y % 4);
        let above = scale(x, row - 1, down + 4);
        let cell = if above == b'.' {
            scale(x, row, down)
        } else {
            above
        };
        opaque(shades[usize::from(cell - b'0')])
    })
}

/// Cut violet crystal: facets that catch the light each in their own way, and a star in one.
pub fn starstone() -> Canvas {
    let shades = [
        hex(0x3B_2C72),
        hex(0x55_43A0),
        hex(0x73_60C8),
        hex(0x93_83E4),
        hex(0xBF_B4F6),
    ];
    let facets = Cells::new(234, 3, 3, 30);
    let mut canvas = Canvas::from_fn(|x, y| {
        let own = facets.at(x, y);
        let tone = 1 + (hash(235, own as i32, 0) % 3) as i32;
        let lit = facets.at(x - 1, y) != own || facets.at(x, y - 1) != own;
        let shaded = facets.at(x + 1, y) != own || facets.at(x, y + 1) != own;
        let level = tone + i32::from(lit) - i32::from(shaded);
        opaque(shades[level.clamp(0, 4) as usize])
    });
    let white = hex(0xF4_F0FF);
    for (dx, dy) in [(0, 0), (0, -1), (0, 1), (-1, 0), (1, 0)] {
        let color = if (dx, dy) == (0, 0) { white } else { shades[4] };
        canvas.put(5 + dx, 4 + dy, color);
    }
    canvas.put(11, 11, white);
    canvas
}
