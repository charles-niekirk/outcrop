//! Dirt, grass, gravel and clay.

use super::canvas::{Canvas, opaque, with_alpha};
use super::cells::Cells;
use super::noise::{self, hash};
use super::palette::{grey, hex, ramp, shade};

/// Clumped brown earth with small pale pebbles.
///
/// Alpha is 0 everywhere: this is also the underside and the lower sides of the grass block,
/// which is tinted, and there alpha is the tint mask.
pub fn dirt() -> Canvas {
    let shades = ramp(hex(0x7C_553A), 13);
    let bands = noise::bands(
        41,
        |x, y| {
            2 * noise::value(42, x, y, 4, 4)
                + 2 * noise::value(43, x, y, 2, 2)
                + noise::value(44, x, y, 1, 1)
        },
        &[10, 26, 42, 22],
    );
    let mut canvas = Canvas::from_fn(|x, y| with_alpha(shades[bands.at(x, y)], 0));
    const PEBBLES: [(i32, i32, i32); 6] = [
        (2, 2, 2),
        (11, 1, 1),
        (7, 6, 2),
        (14, 9, 1),
        (3, 11, 1),
        (10, 13, 2),
    ];
    let pebble = hex(0xAC_9078);
    for (x, y, width) in PEBBLES {
        for dx in 0..width {
            let color = shade(pebble, -i32::from(dx > 0), 14);
            canvas.set(x + dx, y, with_alpha(color, 0));
            canvas.set(x + dx, y + 1, with_alpha(shades[0], 0));
        }
    }
    canvas
}

/// Short blades seen from above, in grey for the grass tint. Alpha is 255: all of it is tinted.
pub fn grass_top() -> Canvas {
    let bands = noise::bands(
        51,
        |x, y| {
            2 * noise::value(52, x, y, 4, 4)
                + noise::value(53, x, y, 2, 2)
                + noise::value(54, x, y, 1, 1)
        },
        &[18, 34, 32, 16],
    );
    let tones = [174, 191, 206, 220];
    let mut canvas = Canvas::from_fn(|x, y| opaque(grey(tones[bands.at(x, y)])));
    // Blades on a loose grid, each a lit tip over its own shadow.
    for row in 0..4 {
        for column in 0..4 {
            let h = hash(55, column, row);
            let x = column * 4 + (h % 4) as i32;
            let y = row * 4 + (h / 4 % 3) as i32;
            canvas.put(x, y, grey(238));
            canvas.put(x, y + 1, grey(214));
            canvas.put(x, y + 2, grey(158));
        }
    }
    canvas
}

/// Dirt with grass hanging over its upper edge. The grass is grey with alpha 255, so it takes
/// the tint; the dirt has alpha 0 and stays as painted.
pub fn grass_side() -> Canvas {
    /// How far the grass reaches down in each column.
    const DEPTH: [i32; 16] = [4, 3, 3, 5, 4, 2, 3, 4, 6, 4, 3, 3, 4, 2, 5, 3];
    let mut canvas = dirt();
    let top = grass_top();
    for (depth, x) in DEPTH.into_iter().zip(0..) {
        for y in 0..depth {
            let [value, ..] = top.get(x, y + 5);
            let value = if y == depth - 1 {
                value - 34
            } else if y == 0 {
                value.saturating_add(14)
            } else {
                value
            };
            canvas.put(x, y, grey(value));
        }
        // The overhang throws a shadow on the dirt below.
        let [r, g, b, _] = canvas.get(x, depth);
        canvas.set(x, depth, with_alpha(shade([r, g, b], -1, 34), 0));
    }
    canvas
}

/// Many small rounded pebbles of mixed rock.
pub fn gravel() -> Canvas {
    let pebbles = Cells::new(65, 4, 4, 18);
    let kinds = [
        hex(0x8E_857C),
        hex(0xA0_8A72),
        hex(0x74_6F74),
        hex(0xAA_A298),
        hex(0x87_6F60),
    ];
    let gap = hex(0x56_4B47);
    Canvas::from_fn(|x, y| {
        let pebble = pebbles.at(x, y) as i32;
        let base = kinds[(hash(63, pebble, 2) % 5) as usize];
        if pebbles.seam(x, y) {
            // Some pebbles touch their neighbours and some leave a gap.
            return opaque(if hash(62, x, y).is_multiple_of(3) {
                gap
            } else {
                shade(base, -2, 15)
            });
        }
        let lit = pebbles.at(x, y - 1) as i32 != pebble || pebbles.at(x - 1, y) as i32 != pebble;
        let shaded = pebbles.seam(x + 1, y) || pebbles.seam(x, y + 1);
        opaque(shade(base, i32::from(lit) - i32::from(shaded), 15))
    })
}

/// Smooth, cool grey with a few shallow thumb marks.
pub fn clay() -> Canvas {
    let shades = ramp(hex(0x9C_9EAB), 9);
    // Fine noise on top of the broad, so that the tones meet raggedly and no patch has a
    // straight edge to line up with its neighbours in the next block.
    let bands = noise::bands(
        71,
        |x, y| {
            noise::value(72, x, y, 8, 4)
                + noise::value(73, x, y, 4, 2)
                + noise::value(74, x, y, 2, 2)
        },
        &[10, 76, 14],
    );
    // The darker tone is only half a step from the body.
    let tones = [shade(hex(0x9C_9EAB), -1, 5), shades[2], shades[3]];
    let mut canvas = Canvas::from_fn(|x, y| opaque(tones[bands.at(x, y)]));
    // Dimples of different lengths, each with a lit lip.
    for (x, y, length) in [(2, 3, 3), (11, 7, 2), (5, 12, 2)] {
        for dx in 0..length {
            canvas.put(x + dx, y, shades[0]);
            canvas.put(x + dx + 1, y + 1, shades[4]);
        }
    }
    canvas
}
