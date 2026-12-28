//! Sounds that belong to no material: splashes, the water and caves that are heard all along,
//! and the click of the menus.

use super::dsp::{Filter, Rng, Track, burst, looped_noise, ping, samples, swell};
use super::matter::bubble;

/// Something falling into water: a slap, a spray that loses its brightness, and bubbles.
pub fn splash(rng: &mut Rng) -> Vec<f64> {
    let mut sound = Track::default();
    let slap = Filter::low(rng.about(900.0, 0.15), 0.8);
    sound.add(0.0, 0.9, burst(rng, slap, 0.002, 0.030));
    // The spray is bright at first and darker later: two sprays that die at their own speed.
    let bright = Filter::high(rng.about(2200.0, 0.2), 0.7);
    sound.add(0.004, 0.5, burst(rng, bright, 0.012, 0.055));
    let dull = Filter::band(rng.about(900.0, 0.2), 0.8);
    sound.add(0.02, 0.8, burst(rng, dull, 0.03, 0.095));
    for _ in 0..16 {
        let way = rng.unit();
        let at = 0.04 + 0.42 * way;
        sound.add(at, rng.range(0.15, 0.5) * (1.0 - 0.7 * way), bubble(rng));
    }
    sound.0.truncate(samples(0.65));
    sound.0
}

/// Water that moves: a soft rush and many small bubbles, without a seam.
pub fn water(rng: &mut Rng) -> Vec<f64> {
    let length = samples(3.0);
    let mut sound = Track(vec![0.0; length]);
    for (filter, waves, gain) in [
        (Filter::band(520.0, 0.8), 2, 0.55),
        (Filter::band(1900.0, 1.2), 5, 0.22),
    ] {
        let rush = looped_noise(rng, filter, length);
        let level = swell(length, waves, rng.unit(), 0.5);
        sound.wrap(0.0, gain, rush.into_iter().zip(level).map(|(x, l)| x * l));
    }
    for i in 0..70 {
        let at = (f64::from(i) + rng.unit()) * 3.0 / 70.0;
        sound.wrap(at, rng.range(0.05, 0.28), bubble(rng));
    }
    sound.0
}

/// The air of a cave: a low drone that breathes, and wind that moans above it, where small
/// speakers can still be heard.
pub fn cave(rng: &mut Rng) -> Vec<f64> {
    let length = samples(6.0);
    let mut sound = Track(vec![0.0; length]);
    for (filter, waves, low, gain) in [
        (Filter::low(130.0, 0.8), 1, 0.55, 0.36),
        (Filter::band(95.0, 2.0), 3, 0.3, 0.18),
        (Filter::band(330.0, 6.0), 2, 0.3, 0.62),
        (Filter::band(540.0, 8.0), 3, 0.0, 0.48),
        (Filter::band(820.0, 2.0), 1, 0.3, 0.09),
    ] {
        let air = looped_noise(rng, filter, length);
        let level = swell(length, waves, rng.unit(), low);
        sound.wrap(0.0, gain, air.into_iter().zip(level).map(|(x, l)| x * l));
    }
    sound.0
}

/// When a drop is heard, and how loud: at once, and then from walls at uneven distances, a short
/// way, a long one and a middling one.
pub fn echoes(rng: &mut Rng) -> [(f64, f64); 4] {
    let mut at = 0.0;
    [(0.0, 1.0), (0.07, 0.34), (0.17, 0.15), (0.11, 0.06)].map(|(way, gain)| {
        at += rng.about(way, 0.15);
        (at, rng.about(gain, 0.25).min(1.0))
    })
}

/// A drop into a puddle somewhere in the dark, and its echoes.
pub fn drip(rng: &mut Rng) -> Vec<f64> {
    let note = rng.range(850.0, 1400.0);
    let mut drop = Track::default();
    drop.add(0.0, 1.0, ping(note, note * 1.9, 0.002, 0.014));
    let tick = Filter::band(rng.range(2800.0, 4200.0), 2.0);
    drop.add(0.0, 0.25, burst(rng, tick, 0.001, 0.003));
    let mut sound = Track::default();
    // Each echo is fainter and duller than the last.
    for (i, (at, gain)) in echoes(rng).into_iter().enumerate() {
        let mut dull = Filter::low(5000.0 / (1.0 + i as f64), 0.7);
        sound.add(at, gain, drop.0.iter().map(|&x| dull.next(x)));
    }
    sound.0
}

/// A small dry tick.
pub fn click(rng: &mut Rng) -> Vec<f64> {
    let mut sound = Track::default();
    sound.add(0.0, 0.8, ping(1650.0, 1500.0, 0.001, 0.005));
    sound.add(0.0, 0.3, ping(3300.0, 3100.0, 0.001, 0.003));
    let tick = Filter::high(4000.0, 0.7);
    sound.add(0.0, 0.25, burst(rng, tick, 0.001, 0.0015));
    sound.0.truncate(samples(0.035));
    sound.0
}
