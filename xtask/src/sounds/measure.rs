//! How loud a sound is, and making it as loud as asked.

use std::f64::consts::PI;

use super::dsp::{RATE, samples};

pub fn peak(sound: &[f64]) -> f64 {
    sound.iter().fold(0.0, |peak, x| peak.max(x.abs()))
}

/// The root of the mean square of the loudest twentieth of a second.
pub fn loudest(sound: &[f64]) -> f64 {
    let window = samples(0.05);
    let hop = window / 4;
    let count = sound.len().saturating_sub(window) / hop + 1;
    (0..count)
        .map(|i| {
            let start = i * hop;
            let part = &sound[start..sound.len().min(start + window)];
            // Also by the whole window if the sound is shorter: it is quieter for it.
            let squares: f64 = part.iter().map(|x| x * x).sum();
            (squares / window as f64).sqrt()
        })
        .fold(0.0, f64::max)
}

/// How loud a short sound seems, whatever its tail does: its loudest moment, heard the way that
/// ears weigh the pitches.
pub fn loudness(sound: &[f64]) -> f64 {
    loudest(&k_weighted(sound))
}

/// Gives the sound a [`loudness`] of `level` decibels, unless its peak would then go over
/// `ceiling`.
pub fn bring_to(sound: &mut [f64], level: f64, ceiling: f64) {
    let (now, top) = (loudness(sound), peak(sound));
    if now > 0.0 {
        let gain = (libm::pow(10.0, level / 20.0) / now).min(ceiling / top);
        sound.iter_mut().for_each(|x| *x *= gain);
    }
}

/// Takes out what only shifts the whole wave up or down, and lets the ends fade, so that a
/// sound that is played once begins and ends without a click.
pub fn steady(sound: &mut [f64]) {
    let (mut before, mut after) = (0.0, 0.0);
    for x in sound.iter_mut() {
        after = *x - before + 0.995 * after;
        before = *x;
        *x = after;
    }
    let length = sound.len();
    for (ramp, at_end) in [(samples(0.0005), false), (samples(0.008), true)] {
        for i in 0..ramp.min(length) {
            let at = if at_end { length - 1 - i } else { i };
            sound[at] *= i as f64 / ramp as f64;
        }
    }
}

/// Cuts off the silence at the end: what is below a thousandth of the peak.
pub fn trim(sound: &mut Vec<f64>) {
    let quiet = peak(sound) / 1000.0;
    let end = sound
        .iter()
        .rposition(|x| x.abs() > quiet)
        .map_or(0, |i| i + 1);
    sound.truncate(end);
}

pub fn decibels(amplitude: f64) -> f64 {
    20.0 * libm::log10(amplitude.max(1.0e-9))
}

/// Loudness as broadcasting measures it (ITU-R BS.1770, in LUFS), over the whole sound and
/// without its gate, which makes no sense for one that lasts a moment.
pub fn lufs(sound: &[f64]) -> f64 {
    let filtered = k_weighted(sound);
    let squares: f64 = filtered.iter().map(|x| x * x).sum();
    let mean = squares / sound.len().max(1) as f64;
    -0.691 + 10.0 * libm::log10(mean.max(1.0e-12))
}

/// The two filters of BS.1770, for our sample rate: the constants are those of `libebur128`.
fn k_weighted(sound: &[f64]) -> Vec<f64> {
    let rate = f64::from(RATE);
    let shelf = {
        let (f, gain, q) = (
            1_681.974_450_955_533,
            3.999_843_853_973_347,
            0.707_175_236_955_419_6,
        );
        let k = libm::tan(PI * f / rate);
        let high = libm::pow(10.0, gain / 20.0);
        let band = libm::pow(high, 0.499_666_774_154_541_6);
        let a0 = 1.0 + k / q + k * k;
        (
            [
                (high + band * k / q + k * k) / a0,
                2.0 * (k * k - high) / a0,
                (high - band * k / q + k * k) / a0,
            ],
            [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
        )
    };
    let rumble = {
        let (f, q) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
        let k = libm::tan(PI * f / rate);
        let a0 = 1.0 + k / q + k * k;
        (
            [1.0, -2.0, 1.0],
            [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
        )
    };
    let mut out = sound.to_vec();
    for (b, a) in [shelf, rumble] {
        let mut z = [0.0; 2];
        for x in &mut out {
            let y = b[0] * *x + z[0];
            z[0] = b[1] * *x - a[0] * y + z[1];
            z[1] = b[2] * *x - a[1] * y;
            *x = y;
        }
    }
    out
}
