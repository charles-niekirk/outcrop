//! The torch: a peeled stick with a basket of embers. The mesher cuts its boxes out of this
//! texture, see `outcrop-mesh/src/models/plain.rs`: the sides show the pixels that they stand in
//! front of, and the ends lie where nothing stands.

use super::canvas::{Canvas, SIZE, with_alpha};
use super::noise::hash;
use super::palette::{hex, ramp};

pub fn torch() -> Canvas {
    let wood = ramp(hex(0x8A_6440), 15);
    let ember = ramp(hex(0xF0_8A2E), 22);
    let iron = ramp(hex(0x57_5262), 14);
    let mut canvas = Canvas::filled(with_alpha(wood[1], 0));
    // The stick: two pixels wide and seven high, lit from the left.
    for up in 0..7 {
        for x in 7..9 {
            let knot = usize::from(hash(181, x, up).is_multiple_of(4));
            canvas.put(x, SIZE - 1 - up, wood[3 - knot - (x as usize - 7)]);
        }
    }
    // The basket: a rim of iron below and above, with embers glowing between its bars.
    for up in 7..12 {
        for x in 6..10 {
            let color = match up {
                7 => iron[1],
                11 => iron[3],
                _ if x == 6 || x == 9 => iron[2],
                _ => ember[2 + (hash(182, x, up) % 3) as usize],
            };
            canvas.put(x, SIZE - 1 - up, color);
        }
    }
    // From above: embers inside the rim, in rows 0 to 3.
    for y in 0..4 {
        for x in 6..10 {
            let inside = (7..9).contains(&x) && (1..3).contains(&y);
            canvas.put(
                x,
                y,
                if inside {
                    ember[4]
                } else {
                    iron[3 - usize::from(y == 3)]
                },
            );
        }
    }
    // From below, in the corner.
    for y in 12..16 {
        for x in 12..16 {
            canvas.put(x, y, iron[usize::from(hash(183, x, y).is_multiple_of(3))]);
        }
    }
    canvas
}
