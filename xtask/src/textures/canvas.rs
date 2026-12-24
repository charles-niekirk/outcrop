//! A 16×16 RGBA image whose coordinates wrap, so that whatever is drawn on it tiles.

use super::palette::Rgb;

/// The width and height of every texture.
pub const SIZE: i32 = 16;

pub type Rgba = [u8; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Canvas([[Rgba; SIZE as usize]; SIZE as usize]);

impl Canvas {
    pub fn filled(color: Rgba) -> Self {
        Self([[color; SIZE as usize]; SIZE as usize])
    }

    /// A canvas with every pixel chosen by `pixel(x, y)`, `y` growing downwards.
    pub fn from_fn(mut pixel: impl FnMut(i32, i32) -> Rgba) -> Self {
        let mut canvas = Self::filled([0; 4]);
        for (x, y) in points() {
            canvas.set(x, y, pixel(x, y));
        }
        canvas
    }

    pub fn get(&self, x: i32, y: i32) -> Rgba {
        self.0[wrap(y)][wrap(x)]
    }

    pub fn set(&mut self, x: i32, y: i32, color: Rgba) {
        self.0[wrap(y)][wrap(x)] = color;
    }

    /// Sets an opaque colour.
    pub fn put(&mut self, x: i32, y: i32, color: Rgb) {
        self.set(x, y, opaque(color));
    }

    /// The pixels row by row from the top, four bytes each.
    pub fn bytes(&self) -> &[u8] {
        self.0.as_flattened().as_flattened()
    }
}

/// Every pixel position, row by row.
pub fn points() -> impl Iterator<Item = (i32, i32)> {
    (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y)))
}

pub const fn opaque([r, g, b]: Rgb) -> Rgba {
    [r, g, b, 255]
}

pub const fn with_alpha([r, g, b]: Rgb, a: u8) -> Rgba {
    [r, g, b, a]
}

fn wrap(v: i32) -> usize {
    v.rem_euclid(SIZE) as usize
}
