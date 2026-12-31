//! The bars over the hotbar: health as cut stones, food as berries, and breath as bubbles while
//! any of it is gone.
//!
//! Their pictures are drawn here, pixel by pixel, as they are this small and nothing else uses
//! them.

use outcrop_protocol::{MAX_AIR, Vitals};

use crate::{Rect, Ui};

/// The side of one mark, in virtual pixels.
const MARK: i32 = 9;
/// Marks in a bar, each worth two points.
const MARKS: u8 = 10;
/// Between two marks.
const APART: i32 = 1;
/// The width of a bar.
const BAR: i32 = MARKS as i32 * (MARK + APART) - APART;
/// The bars stand at the outer ends of what is as wide as the hotbar.
const WIDTH: i32 = 212;
/// From the lower edge of the screen to that of the lower row, just over the hotbar. The row of
/// bubbles ends 45 above it, so that the name of what is held has room over both.
const ABOVE: i32 = 26;
/// Between the two rows.
const BETWEEN: i32 = 1;
/// From the lower edge of the screen to the top of the upper row, which is as high as they reach.
pub(super) const TOP: i32 = ABOVE + MARK + BETWEEN + MARK;
/// How wide the bar of a meal is, and how high.
const MEAL: (i32, i32) = (48, 3);
/// How far under the middle of the screen it is, where the eyes are.
const UNDER_AIM: i32 = 12;

type Colour = [u8; 4];

/// `#` is the edge, `l` the lit side, `f` the face, `d` the shaded side and `.` nothing.
type Picture = [&'static str; MARK as usize];

/// A cut stone, flat on top and pointed below.
const STONE: Picture = [
    ".........",
    ".#######.",
    "#lllffff#",
    "#llffffd#",
    ".#ffffd#.",
    "..#fffd#.",
    "..#ffd#..",
    "...#d#...",
    "....#....",
];

/// A round berry on its stalk. `s` is the stalk.
const BERRY: Picture = [
    ".....ss..",
    "....s....",
    "..##s##..",
    ".#llfff#.",
    "#llfffff#",
    "#lfffffd#",
    "#ffffffd#",
    ".#ffddd#.",
    "..#####..",
];

const BUBBLE: Picture = [
    ".........",
    "..#####..",
    ".#llfff#.",
    ".#lffff#.",
    ".#fffff#.",
    ".#ffffd#.",
    ".#fffdd#.",
    "..#####..",
    ".........",
];

/// The colours of a mark: lit, face and shaded.
type Shades = [Colour; 3];

const EDGE: Colour = [0x17, 0x10, 0x1C, 0xFF];
const STALK: Colour = [0x6E, 0x9B, 0x4A, 0xFF];
const HEALTH: Shades = [
    [0xF2, 0x8C, 0x8F, 0xFF],
    [0xC9, 0x3D, 0x55, 0xFF],
    [0x86, 0x24, 0x45, 0xFF],
];
/// Of one who is on fire.
const BURNING: Shades = [
    [0xFF, 0xE0, 0x82, 0xFF],
    [0xF2, 0x8B, 0x30, 0xFF],
    [0xB4, 0x4A, 0x20, 0xFF],
];
const FOOD: Shades = [
    [0xC7, 0x9B, 0xF0, 0xFF],
    [0x7B, 0x55, 0xC4, 0xFF],
    [0x4C, 0x35, 0x8A, 0xFF],
];
const AIR: Shades = [
    [0xF0, 0xFB, 0xFF, 0xFF],
    [0x8F, 0xCB, 0xE8, 0xFF],
    [0x52, 0x8A, 0xB8, 0xFF],
];
/// What is left of a mark that is gone.
const GONE: Colour = [0x3A, 0x30, 0x42, 0xC0];
const MEAL_BACK: Colour = [0x17, 0x10, 0x1C, 0xC0];
const MEAL_DONE: Colour = [0xE8, 0xD5, 0xA9, 0xFF];

/// Draws them over the hotbar, and under the crosshair how far a meal is, which `eating` says.
pub(super) fn draw(ui: &mut Ui, vitals: Vitals, eating: Option<f32>) {
    let screen = ui.screen();
    if let Some(share) = eating {
        let (x, y) = ((screen.w - MEAL.0) / 2, screen.h / 2 + UNDER_AIM);
        fill(ui, Rect::new(x, y, MEAL.0, MEAL.1), MEAL_BACK);
        // Fits: a share of a small number.
        let done = (share.clamp(0.0, 1.0) * (MEAL.0 - 2) as f32) as i32;
        fill(ui, Rect::new(x + 1, y + 1, done, MEAL.1 - 2), MEAL_DONE);
    }
    let left = (screen.w - WIDTH) / 2;
    let right = left + WIDTH - BAR;
    let row = screen.bottom() - ABOVE - MARK;
    let shades = if vitals.burning { BURNING } else { HEALTH };
    bar(ui, (left, row), &STONE, shades, vitals.health);
    bar(ui, (right, row), &BERRY, FOOD, vitals.food);
    if vitals.air < MAX_AIR {
        let over = row - BETWEEN - MARK;
        bar(ui, (right, over), &BUBBLE, AIR, vitals.air);
    }
}

/// Ten marks, of which `points` halves are full, from the left.
fn bar(ui: &mut Ui, (x, y): (i32, i32), picture: &Picture, shades: Shades, points: u8) {
    for mark in 0..MARKS {
        let halves = points.saturating_sub(mark * 2).min(2);
        let at = x + i32::from(mark) * (MARK + APART);
        draw_mark(ui, (at, y), picture, shades, halves);
    }
}

fn draw_mark(ui: &mut Ui, (x, y): (i32, i32), picture: &Picture, shades: Shades, halves: u8) {
    // Full columns from the left: none, five or all.
    let full = match halves {
        0 => 0,
        1 => MARK / 2 + 1,
        _ => MARK,
    };
    let colour = |column: i32, pixel: u8| {
        let shade = |i: usize| if column < full { shades[i] } else { GONE };
        match pixel {
            b'#' => Some(EDGE),
            b's' => Some(STALK),
            b'l' => Some(shade(0)),
            b'f' => Some(shade(1)),
            b'd' => Some(shade(2)),
            _ => None,
        }
    };
    for (row, line) in (0..).zip(picture) {
        // One rectangle for each run of a colour.
        let mut run: Option<(i32, Colour)> = None;
        for column in 0..=MARK {
            let here =
                (line.as_bytes().get(column as usize)).and_then(|&pixel| colour(column, pixel));
            if run.map(|(_, colour)| colour) == here {
                continue;
            }
            if let Some((from, colour)) = run {
                fill(ui, Rect::new(x + from, y + row, column - from, 1), colour);
            }
            run = here.map(|colour| (column, colour));
        }
    }
}

fn fill(ui: &mut Ui, rect: Rect, colour: Colour) {
    ui.list.fill(rect, colour, Rect::EVERYTHING);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_square() {
        for picture in [STONE, BERRY, BUBBLE] {
            for line in picture {
                assert_eq!(line.len(), MARK as usize, "{line}");
            }
        }
    }
}
