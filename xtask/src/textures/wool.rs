//! Wool in a few colours: soft, felted tufts that curl either way.

use super::canvas::{Canvas, opaque};
use super::noise::{self, hash};
use super::palette::{hex, ramp};

pub fn white() -> Canvas {
    felt(0xDA_D3C6)
}

pub fn red() -> Canvas {
    felt(0xA8_3C3A)
}

pub fn yellow() -> Canvas {
    felt(0xD8_A636)
}

pub fn green() -> Canvas {
    felt(0x5A_7E3C)
}

pub fn blue() -> Canvas {
    felt(0x3E_589C)
}

pub fn black() -> Canvas {
    felt(0x38_333E)
}

/// The same weave for every colour, low in contrast, so that large walls stay calm.
fn felt(base: u32) -> Canvas {
    let shades = ramp(hex(base), 9);
    let bands = noise::bands(
        261,
        |x, y| noise::value(262, x, y, 4, 4) + noise::value(263, x, y, 2, 2),
        &[18, 64, 18],
    );
    let mut canvas = Canvas::from_fn(|x, y| opaque(shades[1 + bands.at(x, y)]));
    // A tuft in each cell of a jittered grid: a lit arc over its own shadow.
    for row in 0..4 {
        for column in 0..4 {
            let h = hash(264, column, row);
            let x = column * 4 + 2 * (row % 2) + (h % 3) as i32 - 1;
            let y = row * 4 + (h / 3 % 3) as i32;
            // Mirrored tufts for half of them.
            let way = if (h / 9).is_multiple_of(2) { 1 } else { -1 };
            canvas.put(x, y, shades[3]);
            canvas.put(x + way, y, shades[4]);
            canvas.put(x - way, y + 1, shades[3]);
            canvas.put(x, y + 1, shades[1]);
            canvas.put(x + way, y + 1, shades[1]);
            canvas.put(x + 2 * way, y + 1, shades[0]);
        }
    }
    canvas
}
