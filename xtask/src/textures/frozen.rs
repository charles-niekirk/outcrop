//! Snow and ice.

use super::canvas::{Canvas, opaque, with_alpha};
use super::noise::{self, dither};
use super::palette::{hex, mix};

/// Soft white drifts with faint blue hollows and a few glints.
pub fn snow() -> Canvas {
    let shades = [
        hex(0xD9_E1EE),
        hex(0xE4_E9F1),
        hex(0xED_F0F3),
        hex(0xF6_F5F2),
    ];
    let bands = noise::bands(
        121,
        |x, y| 2 * noise::value(122, x, y, 8, 4) + noise::value(123, x, y, 4, 4),
        &[9, 23, 40, 28],
    );
    let mut canvas = Canvas::from_fn(|x, y| {
        let band = bands.at(x, y);
        // Dithering softens the step into the next drift.
        let up = band < 3 && bands.at(x, y + 1) > band && dither(x, y, 8);
        opaque(shades[band + usize::from(up)])
    });
    const GLINTS: [(i32, i32); 4] = [(3, 2), (12, 5), (7, 10), (14, 13)];
    for (x, y) in GLINTS {
        canvas.put(x, y, hex(0xFF_FFFF));
        canvas.put(x, y + 1, hex(0xCA_D5E6));
    }
    canvas
}

/// Pale blue, mostly opaque, with slanting reflections and two cracks. Alpha is opacity.
pub fn ice() -> Canvas {
    let body = hex(0x97_C1E0);
    let shine = hex(0xEA_F7FD);
    let mut canvas = Canvas::from_fn(|x, y| {
        let depth = noise::value(131, x, y, 8, 8);
        let color = mix(body, hex(0xB4_D8EC), (depth * 100 / 255) as u32);
        // Two bands of reflected light across the diagonal.
        match ((x + y).rem_euclid(16), x) {
            (6 | 7, 1..6) => with_alpha(mix(color, shine, 50), 210),
            (9, 2..6) => with_alpha(mix(color, shine, 28), 200),
            (5 | 6, 9..14) => with_alpha(mix(color, shine, 40), 204),
            _ => with_alpha(color, 188),
        }
    });
    const CRACKS: [&[(i32, i32)]; 2] = [
        &[(2, 9), (3, 9), (4, 10), (5, 11), (5, 12), (6, 13)],
        &[(9, 1), (10, 2), (11, 2), (12, 3)],
    ];
    for crack in CRACKS {
        for &(x, y) in crack {
            canvas.set(x, y, with_alpha(shine, 228));
            canvas.set(x, y + 1, with_alpha(hex(0x74_A0C8), 204));
        }
    }
    canvas
}
