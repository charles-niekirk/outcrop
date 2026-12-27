//! The block shown where a save holds one that no pack defines any more.

use super::canvas::{Canvas, opaque};
use super::palette::hex;

/// A question mark, three wide and five high, the highest bit of a row leftmost.
const MARK: [u8; 5] = [0b110, 0b001, 0b010, 0b000, 0b010];

/// A pale question mark on slate, framed in amber and dark stripes. It looks like nothing that
/// terrain is made of, so that a player notices.
pub fn unknown() -> Canvas {
    let slate = hex(0x2B_2A3A);
    let amber = hex(0xE8_A33D);
    let mark = hex(0xF4_EFE2);
    Canvas::from_fn(|x, y| {
        let frame = x.min(y).min(15 - x).min(15 - y);
        if frame < 2 {
            return opaque(if (x + y).rem_euclid(6) < 3 {
                amber
            } else {
                slate
            });
        }
        // Drawn twice as large in the middle.
        let (column, row) = ((x - 5).div_euclid(2), (y - 3).div_euclid(2));
        let inked = (0..3).contains(&column)
            && (0..5).contains(&row)
            && MARK[row as usize] & (0b100 >> column) != 0;
        opaque(if inked { mark } else { slate })
    })
}
