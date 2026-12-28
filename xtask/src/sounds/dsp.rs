//! The few building blocks that all sounds are made of. Only `+ - * /`, `sqrt`, `floor` and
//! `libm`, so that every system makes the same samples.

use std::f64::consts::TAU;

/// Samples per second. Enough for what is mostly noise, and half the bytes of the usual.
pub const RATE: u32 = 22_050;

pub fn samples(seconds: f64) -> usize {
    (seconds * f64::from(RATE) + 0.5).floor() as usize
}

/// Splitmix64: small, and the same everywhere.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// From 0 up to 1.
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn range(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.unit()
    }

    /// From -1 up to 1: a sample of white noise.
    pub fn noise(&mut self) -> f64 {
        self.range(-1.0, 1.0)
    }

    /// About `value`, off by at most `by` of it.
    pub fn about(&mut self, value: f64, by: f64) -> f64 {
        value * (1.0 + by * self.noise())
    }
}

/// A second order filter, after the Audio EQ Cookbook of Robert Bristow-Johnson.
#[derive(Clone, Copy)]
pub struct Filter {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Filter {
    pub fn low(cutoff: f64, q: f64) -> Self {
        Self::new(cutoff, q, |cos, _| {
            let b = 1.0 - cos;
            [b / 2.0, b, b / 2.0]
        })
    }

    pub fn high(cutoff: f64, q: f64) -> Self {
        Self::new(cutoff, q, |cos, _| {
            let b = 1.0 + cos;
            [b / 2.0, -b, b / 2.0]
        })
    }

    /// Peaks at 1 at the centre.
    pub fn band(centre: f64, q: f64) -> Self {
        Self::new(centre, q, |_, alpha| [alpha, 0.0, -alpha])
    }

    fn new(frequency: f64, q: f64, b: impl Fn(f64, f64) -> [f64; 3]) -> Self {
        let w = TAU * frequency.min(0.45 * f64::from(RATE)) / f64::from(RATE);
        let (sin, cos) = (libm::sin(w), libm::cos(w));
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b: b(cos, alpha).map(|b| b / a0),
            a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            z: [0.0; 2],
        }
    }

    pub fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// How loud each sample of a short sound is: up in a straight line over `attack` seconds, then
/// falling to `1/e` every `tau` seconds.
pub fn envelope(length: usize, attack: f64, tau: f64) -> impl Iterator<Item = f64> {
    let rise = samples(attack).max(1);
    let fall = libm::exp(-1.0 / (tau * f64::from(RATE)));
    let mut level = 1.0;
    (0..length).map(move |i| {
        if i < rise {
            (i + 1) as f64 / rise as f64
        } else {
            level *= fall;
            level
        }
    })
}

/// A sound that grows as things are added to it.
#[derive(Default)]
pub struct Track(pub Vec<f64>);

impl Track {
    /// Adds `sound`, `gain` as loud, `at` seconds after the start.
    pub fn add(&mut self, at: f64, gain: f64, sound: impl IntoIterator<Item = f64>) {
        let at = samples(at);
        for (i, sample) in sound.into_iter().enumerate() {
            if self.0.len() <= at + i {
                self.0.resize(at + i + 1, 0.0);
            }
            self.0[at + i] += gain * sample;
        }
    }

    /// Adds to a sound that is played over and over: what goes past its end comes back at its
    /// start, so there is no seam to hear.
    pub fn wrap(&mut self, at: f64, gain: f64, sound: impl IntoIterator<Item = f64>) {
        let (at, length) = (samples(at), self.0.len());
        for (i, sample) in sound.into_iter().enumerate() {
            self.0[(at + i) % length] += gain * sample;
        }
    }
}

/// Noise through `filter`, shaped by an [`envelope`] that lasts until it has all but died away.
pub fn burst(rng: &mut Rng, mut filter: Filter, attack: f64, tau: f64) -> Vec<f64> {
    let length = samples(attack + 6.0 * tau);
    envelope(length, attack, tau)
        .map(|level| level * filter.next(rng.noise()))
        .collect()
}

/// A note that rings and dies away, gliding from `from` to `to` Hz.
pub fn ping(from: f64, to: f64, attack: f64, tau: f64) -> Vec<f64> {
    let length = samples(attack + 6.0 * tau);
    let mut phase = 0.0;
    envelope(length, attack, tau)
        .enumerate()
        .map(|(i, level)| {
            let way = i as f64 / length as f64;
            phase += (from + (to - from) * way) / f64::from(RATE);
            level * libm::sin(TAU * (phase - phase.floor()))
        })
        .collect()
}

/// Noise that repeats after `length` samples, through `filter`: the filter runs over it twice,
/// and only the second time round counts, when it has forgotten how it began.
pub fn looped_noise(rng: &mut Rng, mut filter: Filter, length: usize) -> Vec<f64> {
    let noise: Vec<f64> = (0..length).map(|_| rng.noise()).collect();
    for &sample in &noise {
        filter.next(sample);
    }
    noise.iter().map(|&sample| filter.next(sample)).collect()
}

/// A slow swell from `low` to 1 and back, `waves` times over a loop of `length` samples, so
/// that it has no seam either.
pub fn swell(length: usize, waves: u32, phase: f64, low: f64) -> impl Iterator<Item = f64> {
    (0..length).map(move |i| {
        let turn = f64::from(waves) * i as f64 / length as f64 + phase;
        let wave = 0.5 + 0.5 * libm::sin(TAU * (turn - turn.floor()));
        low + (1.0 - low) * wave
    })
}
