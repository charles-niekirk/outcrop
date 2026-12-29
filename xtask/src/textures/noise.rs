//! Seeded noise that repeats every 16 pixels, in integers only, so that every system paints the
//! same bytes.

use super::canvas::{SIZE, points};

/// A well mixed number for a seed and a position.
pub fn hash(seed: u32, x: i32, y: i32) -> u32 {
    let mut h = seed
        ^ (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77).rotate_left(13);
    h = (h ^ (h >> 16)).wrapping_mul(0x7FEB_352D);
    h = (h ^ (h >> 15)).wrapping_mul(0x846C_A68B);
    h ^ (h >> 16)
}

/// Smooth noise from 0 to 255 with one random value per `cell_w` × `cell_h` pixels. Both have to
/// divide 16, which is what makes it tile.
pub fn value(seed: u32, x: i32, y: i32, cell_w: i32, cell_h: i32) -> i32 {
    debug_assert!(SIZE % cell_w == 0 && SIZE % cell_h == 0);
    let (x, y) = (x.rem_euclid(SIZE), y.rem_euclid(SIZE));
    let lattice = |i: i32, j: i32| {
        let i = i % (SIZE / cell_w);
        let j = j % (SIZE / cell_h);
        (hash(seed, i, j) & 255) as i32
    };
    let (i, j) = (x / cell_w, y / cell_h);
    let tx = smooth(x % cell_w * 256 / cell_w);
    let ty = smooth(y % cell_h * 256 / cell_h);
    let top = lattice(i, j) * (256 - tx) + lattice(i + 1, j) * tx;
    let bottom = lattice(i, j + 1) * (256 - tx) + lattice(i + 1, j + 1) * tx;
    (top * (256 - ty) + bottom * ty) >> 16
}

/// `3t² - 2t³` with `t` in 256ths.
fn smooth(t: i32) -> i32 {
    (t * t * (768 - 2 * t)) >> 16
}

/// A field less its mean within `reach` pixels around each pixel. That takes out broad light and
/// dark patches, which show as stripes and blots where a texture repeats over a large area. The
/// result is the difference times the number of pixels in the window.
pub fn evened(field: impl Fn(i32, i32) -> i32, reach: i32) -> impl Fn(i32, i32) -> i32 {
    let values: Vec<i32> = points().map(|(x, y)| field(x, y)).collect();
    let at =
        move |x: i32, y: i32| values[(y.rem_euclid(SIZE) * SIZE + x.rem_euclid(SIZE)) as usize];
    move |x, y| {
        let window = -reach..=reach;
        let sum: i32 = window
            .clone()
            .flat_map(|dy| window.clone().map(move |dx| (dx, dy)))
            .map(|(dx, dy)| at(x + dx, y + dy))
            .sum();
        at(x, y) * (2 * reach + 1) * (2 * reach + 1) - sum
    }
}

/// Sorts the pixels of a field into bands by rank: `shares` says how many parts of the whole each
/// band gets, lowest first. The result is the band of each pixel, however the noise is spread.
pub fn bands(seed: u32, field: impl Fn(i32, i32) -> i32, shares: &[u32]) -> Bands {
    let mut order: Vec<_> = points()
        .map(|(x, y)| (field(x, y), hash(seed, x, y), y * SIZE + x))
        .collect();
    order.sort_unstable();
    let total: u32 = shares.iter().sum();
    let mut bands = [0; (SIZE * SIZE) as usize];
    let (mut band, mut reached) = (0, 0);
    for (rank, &(_, _, at)) in order.iter().enumerate() {
        while band + 1 < shares.len()
            && rank as u32 * total >= (reached + shares[band]) * order.len() as u32
        {
            reached += shares[band];
            band += 1;
        }
        bands[at as usize] = band;
    }
    Bands(bands)
}

pub struct Bands([usize; (SIZE * SIZE) as usize]);

impl Bands {
    pub fn at(&self, x: i32, y: i32) -> usize {
        self.0[(y.rem_euclid(SIZE) * SIZE + x.rem_euclid(SIZE)) as usize]
    }
}

/// Ordered dithering: whether a share of `level` out of 16 covers this pixel.
pub fn dither(x: i32, y: i32, level: i32) -> bool {
    const BAYER: [[i32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    BAYER[y.rem_euclid(4) as usize][x.rem_euclid(4) as usize] < level
}
