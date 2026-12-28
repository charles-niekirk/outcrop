//! Gradient noise in two and three dimensions.
//!
//! Only `+ - *`, comparisons and integer arithmetic, so every machine gets the same bits. Points
//! are evaluated in batches of `N` along x, as plain loops over arrays that the compiler turns
//! into vector instructions.
//!
//! World positions stay `f64` until the cell is known. An `f32` would lose the fraction a million
//! blocks from the origin.

/// Odd constants that spread neighbouring cells over all 32 bits.
const PRIME_X: u32 = 0x9E37_79B1;
const PRIME_Y: u32 = 0x85EB_CA77;
const PRIME_Z: u32 = 0xC2B2_AE3D;

/// Derives independent seeds from the world's seed (SplitMix64).
#[derive(Clone, Debug)]
pub struct Seeds(u64);

impl Seeds {
    /// `stream` tells users of one world seed apart, so that adding noise to one part of the
    /// generator does not change the others.
    pub fn new(seed: u64, stream: u64) -> Self {
        let mut seeds = Self(seed);
        let start = seeds.next();
        Self(start ^ stream.wrapping_mul(0xD6E8_FEB8_6659_FD93))
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Cell number and the position within the cell, 0 to 1.
///
/// Not `f64::floor`: without SSE4.1, which plain x86-64 builds cannot assume, that is a function
/// call per point.
#[inline(always)]
fn split(p: f64) -> (i32, f32) {
    let truncated = p as i32;
    let cell = truncated.wrapping_sub(i32::from(f64::from(truncated) > p));
    (cell, (p - f64::from(cell)) as f32)
}

/// Quintic ease curve: first and second derivatives vanish at 0 and 1.
#[inline(always)]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline(always)]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Turns the sum of the cell's coordinates into random bits. The seed enters halfway: added at
/// the start, it would only shift the pattern.
#[inline(always)]
fn hash(cell: u32, seed: u32) -> u32 {
    let mut h = cell;
    h = (h ^ (h >> 15) ^ seed).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

/// The gradient's components are uniform in -1 to 1. Their varying length makes the result less
/// regular than gradients from a small table.
#[inline(always)]
fn dot2(h: u32, x: f32, z: f32) -> f32 {
    const SCALE: f32 = 1.0 / 32_768.0;
    let gx = ((h & 0xFFFF) as i32 - 0x8000) as f32 * SCALE;
    let gz = ((h >> 16) as i32 - 0x8000) as f32 * SCALE;
    gx * x + gz * z
}

#[inline(always)]
fn dot3(h: u32, x: f32, y: f32, z: f32) -> f32 {
    const SCALE: f32 = 1.0 / 512.0;
    let gx = ((h & 0x3FF) as i32 - 0x200) as f32 * SCALE;
    let gy = (((h >> 10) & 0x3FF) as i32 - 0x200) as f32 * SCALE;
    let gz = (((h >> 20) & 0x3FF) as i32 - 0x200) as f32 * SCALE;
    gx * x + gy * y + gz * z
}

/// One octave.
#[derive(Clone, Debug)]
struct Octave {
    seed: u32,
    /// Cells per block.
    frequency: f64,
    /// In cells. Without it every octave of every world would be zero at the origin.
    offset: [f64; 3],
}

/// Everything about one coordinate that does not depend on the other two.
#[derive(Clone, Copy)]
struct Axis<const N: usize> {
    low: [u32; N],
    t: [f32; N],
    fade: [f32; N],
}

impl<const N: usize> Axis<N> {
    #[inline(always)]
    fn new(at: &[f64; N], frequency: f64, offset: f64, prime: u32) -> Self {
        let mut axis = Self {
            low: [0; N],
            t: [0.0; N],
            fade: [0.0; N],
        };
        for i in 0..N {
            let (cell, t) = split(at[i] * frequency + offset);
            axis.low[i] = (cell as u32).wrapping_mul(prime);
            axis.t[i] = t;
            axis.fade[i] = fade(t);
        }
        axis
    }
}

impl Octave {
    fn new(seeds: &mut Seeds, frequency: f64) -> Self {
        let bits = seeds.next();
        // 0 to 1024 in steps of 1/64, exact in binary.
        let mut offset = || (seeds.next() >> 48) as f64 / 64.0;
        Self {
            seed: bits as u32,
            frequency,
            offset: [offset(), offset(), offset()],
        }
    }

    /// Adds `weight` times the noise at the points `(x[i], z[i])`. The noise is within -1 to 1.
    #[inline(always)]
    fn add2<const N: usize>(&self, x: &[f64; N], z: &[f64; N], weight: f32, out: &mut [f32; N]) {
        let x = Axis::new(x, self.frequency, self.offset[0], PRIME_X);
        let z = Axis::new(z, self.frequency, self.offset[2], PRIME_Z);
        for i in 0..N {
            let (tx, tz) = (x.t[i], z.t[i]);
            let cell = x.low[i].wrapping_add(z.low[i]);
            let corner = |dx: u32, dz: u32| {
                let cell = cell
                    .wrapping_add(dx.wrapping_mul(PRIME_X))
                    .wrapping_add(dz.wrapping_mul(PRIME_Z));
                dot2(hash(cell, self.seed), tx - dx as f32, tz - dz as f32)
            };
            let near = lerp(corner(0, 0), corner(1, 0), x.fade[i]);
            let far = lerp(corner(0, 1), corner(1, 1), x.fade[i]);
            out[i] += weight * lerp(near, far, z.fade[i]);
        }
    }

    /// Adds `weight` times the noise along a row in x. The noise is within -1.5 to 1.5.
    #[inline(always)]
    fn add3<const N: usize>(
        &self,
        x: &Axis<N>,
        y: &Axis<1>,
        z: &Axis<1>,
        weight: f32,
        out: &mut [f32; N],
    ) {
        let (ty, tz) = (y.t[0], z.t[0]);
        let row = y.low[0].wrapping_add(z.low[0]);
        for i in 0..N {
            let tx = x.t[i];
            let cell = x.low[i].wrapping_add(row);
            let edge = |dy: u32, dz: u32| {
                let cell = cell
                    .wrapping_add(dy.wrapping_mul(PRIME_Y))
                    .wrapping_add(dz.wrapping_mul(PRIME_Z));
                let (ty, tz) = (ty - dy as f32, tz - dz as f32);
                let west = dot3(hash(cell, self.seed), tx, ty, tz);
                let east = dot3(
                    hash(cell.wrapping_add(PRIME_X), self.seed),
                    tx - 1.0,
                    ty,
                    tz,
                );
                lerp(west, east, x.fade[i])
            };
            let near = lerp(edge(0, 0), edge(1, 0), y.fade[0]);
            let far = lerp(edge(0, 1), edge(1, 1), y.fade[0]);
            out[i] += weight * lerp(near, far, z.fade[0]);
        }
    }
}

/// `K` octaves, each at twice the frequency and half the strength of the one before.
///
/// Scaled so that the standard deviation is about a third, and limited to -1 to 1.
#[derive(Clone, Debug)]
pub struct Fractal<const K: usize> {
    octaves: [Octave; K],
    /// Strength of the first octave.
    weight: f32,
    /// How much shorter waves are along y.
    squash: f64,
}

/// Standard deviation of one octave, measured by `spread_is_about_a_third`.
const SPREAD_2D: f32 = 0.176;
const SPREAD_3D: f32 = 0.2;

impl<const K: usize> Fractal<K> {
    /// `wavelength` is the size of the largest features in blocks.
    pub fn flat(mut seeds: Seeds, wavelength: f64) -> Self {
        Self::new(&mut seeds, wavelength, 1.0, SPREAD_2D)
    }

    /// Noise in three dimensions. Features are `squash` times smaller along y.
    pub fn solid(mut seeds: Seeds, wavelength: f64, squash: f64) -> Self {
        Self::new(&mut seeds, wavelength, squash, SPREAD_3D)
    }

    fn new(seeds: &mut Seeds, wavelength: f64, squash: f64, spread: f32) -> Self {
        let mut frequency = 1.0 / wavelength;
        let mut weight = 1.0;
        let mut power = 0.0;
        let octaves = std::array::from_fn(|_| {
            let octave = Octave::new(seeds, frequency);
            power += weight * weight;
            frequency *= 2.0;
            weight *= 0.5;
            octave
        });
        Self {
            octaves,
            weight: 1.0 / (3.0 * spread * f32::sqrt(power)),
            squash,
        }
    }

    /// The noise at the points `(x[i], z[i])`.
    pub fn sample2<const N: usize>(&self, x: &[f64; N], z: &[f64; N]) -> [f32; N] {
        let mut out = [0.0; N];
        let mut weight = self.weight;
        for octave in &self.octaves {
            octave.add2(x, z, weight, &mut out);
            weight *= 0.5;
        }
        out.map(limit)
    }

    /// Fills a block of points spanned by three axes: `out[y][z][x]`.
    pub fn sample3<const N: usize>(
        &self,
        x: &[f64; N],
        y: impl Iterator<Item = f64> + Clone,
        z: &[f64; N],
        out: &mut [[[f32; N]; N]],
    ) {
        out.as_flattened_mut().fill([0.0; N]);
        let mut weight = self.weight;
        for octave in &self.octaves {
            let axis = |at, dimension: usize, prime| {
                Axis::new(&[at], octave.frequency, octave.offset[dimension], prime)
            };
            let x = Axis::new(x, octave.frequency, octave.offset[0], PRIME_X);
            let z: [Axis<1>; N] = std::array::from_fn(|i| axis(z[i], 2, PRIME_Z));
            for (y, layer) in y.clone().zip(out.iter_mut()) {
                let y = axis(y * self.squash, 1, PRIME_Y);
                for (z, row) in z.iter().zip(layer) {
                    octave.add3(&x, &y, z, weight, row);
                }
            }
            weight *= 0.5;
        }
        for value in out.as_flattened_mut().as_flattened_mut() {
            *value = limit(*value);
        }
    }
}

#[inline(always)]
fn limit(value: f32) -> f32 {
    value.clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xxhash_rust::xxh3::Xxh3;

    fn seeds() -> Seeds {
        Seeds::new(42, 7)
    }

    /// Points in several places, also beyond where `f32` positions would still work.
    const ORIGINS: [f64; 5] = [0.0, -1_000.0, 1_500_000.0, -20_000_000.0, 2_000_000_000.0];

    /// The bits themselves, which say more than blocks if a system computes differently.
    #[test]
    fn bits_are_the_same_everywhere() {
        let flat = Fractal::<4>::flat(seeds(), 333.0);
        let solid = Fractal::<3>::solid(seeds(), 97.0, 1.5);
        let mut hash = Xxh3::new();
        for origin in ORIGINS {
            let x: [f64; 9] = std::array::from_fn(|i| origin + i as f64 * 4.0);
            let z: [f64; 9] = std::array::from_fn(|i| i as f64 * 4.0 - origin);
            for value in flat.sample2(&x, &z) {
                hash.update(&value.to_bits().to_le_bytes());
            }
            let mut block = [[[0.0; 9]; 9]; 5];
            solid.sample3(&x, (-2..3).map(|y| f64::from(y * 4)), &z, &mut block);
            for value in block.as_flattened().as_flattened() {
                hash.update(&value.to_bits().to_le_bytes());
            }
        }
        assert_eq!(hash.digest(), 0x0732_D191_0322_E467);
    }

    #[test]
    fn batches_agree_with_single_points() {
        let flat = Fractal::<3>::flat(seeds(), 50.0);
        let solid = Fractal::<3>::solid(seeds(), 50.0, 2.0);
        let x: [f64; 9] = std::array::from_fn(|i| i as f64 * 7.0 - 1_234_567.0);
        let z: [f64; 9] = std::array::from_fn(|i| i as f64 * -13.0 + 99.0);
        let row = flat.sample2(&x, &z);
        let mut block = [[[0.0; 9]; 9]; 3];
        solid.sample3(&x, [3.0, -8.0, 70.0].into_iter(), &z, &mut block);
        for i in 0..9 {
            assert_eq!(flat.sample2(&[x[i]], &[z[i]]), [row[i]]);
            for (y, layer) in [3.0, -8.0, 70.0].into_iter().zip(&block) {
                for (k, values) in layer.iter().enumerate() {
                    let mut one = [[[0.0]]];
                    solid.sample3(&[x[i]], [y].into_iter(), &[z[k]], &mut one);
                    assert_eq!(one[0][0][0], values[i]);
                }
            }
        }
    }

    /// No jumps, across cells and across zero.
    #[test]
    fn is_smooth() {
        const STEP: f64 = 1.0 / 64.0;
        let flat = Fractal::<1>::flat(seeds(), 8.0);
        let solid = Fractal::<1>::solid(seeds(), 8.0, 1.0);
        let along = |i: i32| {
            let p = f64::from(i) * STEP;
            let mut one = [[[0.0]]];
            solid.sample3(&[p], [p].into_iter(), &[p], &mut one);
            (flat.sample2(&[p], &[-p])[0], one[0][0][0])
        };
        for i in -4096..4096 {
            let (a, b) = (along(i), along(i + 1));
            assert!((a.0 - b.0).abs() < 0.03, "2D at {i}: {a:?} {b:?}");
            assert!((a.1 - b.1).abs() < 0.03, "3D at {i}: {a:?} {b:?}");
        }
    }

    #[test]
    fn spread_is_about_a_third() {
        fn check(name: &str, values: &[f32]) {
            let n = values.len() as f64;
            let mean = values.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
            let power = values.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / n;
            let spread = (power - mean * mean).sqrt();
            assert!(mean.abs() < 0.02, "{name}: mean {mean}");
            assert!((spread - 1.0 / 3.0).abs() < 0.02, "{name}: spread {spread}");
        }
        // Steps that do not divide the wavelength, so all parts of a cell are seen.
        let x: [f64; 64] = std::array::from_fn(|i| i as f64 * 7.3);
        let z: [f64; 64] = std::array::from_fn(|i| i as f64 * 8.9);
        let flat = Fractal::<1>::flat(seeds(), 16.0);
        let values: Vec<f32> = (0..1024)
            .flat_map(|row| flat.sample2(&x, &[f64::from(row) * 6.1; 64]))
            .collect();
        check("2D", &values);
        let solid = Fractal::<1>::solid(seeds(), 16.0, 1.0);
        let mut block = vec![[[0.0; 64]; 64]; 32];
        solid.sample3(&x, (0..32).map(|y| f64::from(y) * 9.7), &z, &mut block);
        check("3D", block.as_flattened().as_flattened());
    }

    #[test]
    fn seeds_and_streams_differ() {
        let sample = |seed, stream| {
            let noise = Fractal::<1>::flat(Seeds::new(seed, stream), 16.0);
            noise.sample2(&[5.0, 105.0], &[3.0, 33.0])
        };
        assert_ne!(sample(1, 0), sample(2, 0));
        assert_ne!(sample(1, 0), sample(1, 1));
    }
}
