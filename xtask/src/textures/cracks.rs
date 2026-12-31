//! The cracks that show on a block while it is dug: ten pictures, each with the one before in it.
//!
//! They are not textures of the blocks. The renderer lays them over whatever shape is there, and
//! reads two things of a pixel: whether it is there, and whether it is the dark of a gap or the
//! light on the edge below one, see `outcrop-render/src/shaders/crack.wgsl`.

use super::Painter;
use super::canvas::{Canvas, SIZE, opaque, points};
use super::palette::hex;

/// From which stage on each pixel is part of the gap. It starts in the middle and branches.
const GAPS: [&str; SIZE as usize] = [
    ".....8.......6..",
    ".....7......5...",
    ".9....5.....4...",
    "..8...4....3....",
    "...7...3..2...9.",
    "....7..2.1...8..",
    ".....6..0...7...",
    "98.....00..6....",
    "..65421.015.....",
    "......2..23.....",
    ".....3...7.45...",
    "....4....8...66.",
    "...5......9....7",
    "..6........9...8",
    ".7..............",
    "8...............",
];

pub const PAINTERS: &[(&str, Painter)] = &[
    ("crack/stage_0", || stage(0)),
    ("crack/stage_1", || stage(1)),
    ("crack/stage_2", || stage(2)),
    ("crack/stage_3", || stage(3)),
    ("crack/stage_4", || stage(4)),
    ("crack/stage_5", || stage(5)),
    ("crack/stage_6", || stage(6)),
    ("crack/stage_7", || stage(7)),
    ("crack/stage_8", || stage(8)),
    ("crack/stage_9", || stage(9)),
];

/// Whether a pixel is part of the gap by this stage.
fn is_gap(x: i32, y: i32, stage: u8) -> bool {
    let row = GAPS.get(usize::try_from(y).unwrap_or(usize::MAX));
    let from = row.and_then(|row| row.as_bytes().get(usize::try_from(x).ok()?));
    from.is_some_and(|from| from.is_ascii_digit() && from - b'0' <= stage)
}

fn stage(stage: u8) -> Canvas {
    let (dark, light) = (opaque(hex(0x2B_1A36)), opaque(hex(0xFF_EDC4)));
    let mut canvas = Canvas::filled([0; 4]);
    for (x, y) in points() {
        if is_gap(x, y, stage) {
            canvas.set(x, y, dark);
        } else if is_gap(x, y - 1, stage) {
            canvas.set(x, y, light);
        }
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stage_has_the_gap_of_the_one_before_and_more() {
        assert!(GAPS.iter().all(|row| row.len() == SIZE as usize));
        let count = |to| points().filter(|&(x, y)| is_gap(x, y, to)).count();
        assert!(count(0) > 0);
        for to in 1..10 {
            assert!(count(to) > count(to - 1), "stage {to}");
        }
    }
}
