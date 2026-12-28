//! What each material sounds like. A material is two things: the sound of one blow on it, and of
//! one bit of it coming loose. Steps, breaking and placing are made of these.

use outcrop_content::Material;

use super::dsp::{Filter, Rng, Track, burst, ping, samples};

/// One blow. About a tenth of a second.
fn blow(material: Material, rng: &mut Rng) -> Vec<f64> {
    let mut sound = Track::default();
    match material {
        Material::None => {}
        Material::Stone => {
            let body = Filter::low(rng.about(650.0, 0.15), 0.8);
            sound.add(0.0, 1.0, burst(rng, body, 0.001, 0.016));
            let click = Filter::band(rng.about(2500.0, 0.2), 1.6);
            sound.add(0.0, 1.1, burst(rng, click, 0.001, 0.006));
        }
        Material::Dirt => {
            let body = Filter::low(rng.about(420.0, 0.15), 0.9);
            sound.add(0.0, 1.0, burst(rng, body, 0.005, 0.022));
            let grit = Filter::band(rng.about(950.0, 0.2), 0.8);
            sound.add(0.004, 0.45, burst(rng, grit, 0.006, 0.015));
        }
        Material::Grass => {
            let blades = Filter::band(rng.about(3300.0, 0.15), 0.7);
            sound.add(0.0, 0.8, burst(rng, blades, 0.014, 0.024));
            let soil = Filter::low(rng.about(500.0, 0.15), 0.8);
            sound.add(0.008, 0.7, burst(rng, soil, 0.004, 0.018));
        }
        Material::Sand => {
            let mut top = Filter::low(rng.about(6500.0, 0.1), 0.7);
            let under = Filter::high(rng.about(1900.0, 0.15), 0.7);
            let hiss = burst(rng, under, 0.022, 0.028);
            sound.add(0.0, 0.8, hiss.into_iter().map(|x| top.next(x)));
            let weight = Filter::low(rng.about(330.0, 0.15), 0.8);
            sound.add(0.006, 0.7, burst(rng, weight, 0.006, 0.016));
        }
        Material::Gravel => {
            for _ in 0..12 {
                let stone = Filter::band(rng.range(900.0, 3600.0), 2.2);
                let at = rng.range(0.0, 0.065);
                sound.add(at, rng.range(0.5, 1.6), burst(rng, stone, 0.001, 0.005));
            }
            let weight = Filter::low(rng.about(480.0, 0.15), 0.8);
            sound.add(0.0, 0.8, burst(rng, weight, 0.002, 0.018));
        }
        Material::Wood => {
            let note = rng.about(175.0, 0.12);
            sound.add(0.0, 0.8, ping(note, note * 0.96, 0.001, 0.022));
            sound.add(0.0, 0.45, ping(note * 2.76, note * 2.7, 0.001, 0.012));
            sound.add(0.0, 0.2, ping(note * 5.4, note * 5.3, 0.001, 0.006));
            let knock = Filter::band(rng.about(1300.0, 0.2), 1.0);
            sound.add(0.0, 0.8, burst(rng, knock, 0.001, 0.004));
        }
        Material::Leaves => {
            for _ in 0..18 {
                let leaf = Filter::band(rng.range(2800.0, 7000.0), 1.3);
                let at = rng.range(0.0, 0.085);
                sound.add(at, rng.range(0.2, 1.0), burst(rng, leaf, 0.004, 0.006));
            }
        }
        Material::Glass => {
            for (partial, gain, tau) in [(2150.0, 0.5, 0.024), (3420.0, 0.35, 0.018)] {
                let note = rng.about(partial, 0.07);
                sound.add(0.0, gain, ping(note, note, 0.001, tau));
            }
            let note = rng.about(5100.0, 0.07);
            sound.add(0.0, 0.2, ping(note, note, 0.001, 0.012));
            let tap = Filter::high(rng.about(3800.0, 0.15), 0.7);
            sound.add(0.0, 0.9, burst(rng, tap, 0.001, 0.003));
        }
        Material::Snow => {
            for _ in 0..30 {
                let crystal = Filter::band(rng.range(800.0, 2400.0), 1.4);
                let at = rng.range(0.0, 0.08);
                sound.add(at, rng.range(0.2, 0.8), burst(rng, crystal, 0.002, 0.004));
            }
            let weight = Filter::low(rng.about(300.0, 0.15), 0.8);
            sound.add(0.0, 0.9, burst(rng, weight, 0.012, 0.022));
        }
        Material::Water => {
            let slosh = Filter::low(rng.about(1600.0, 0.15), 0.8);
            sound.add(0.0, 0.7, burst(rng, slosh, 0.012, 0.028));
            for _ in 0..3 {
                let at = rng.range(0.01, 0.07);
                sound.add(at, rng.range(0.3, 0.6), bubble(rng));
            }
        }
    }
    sound.0
}

/// A bubble of air in water: a short note that rises.
pub fn bubble(rng: &mut Rng) -> Vec<f64> {
    let from = rng.range(280.0, 900.0);
    let to = from * rng.range(1.4, 2.4);
    ping(from, to, 0.004, rng.range(0.008, 0.018))
}

/// One bit coming loose.
fn crumb(material: Material, rng: &mut Rng) -> Vec<f64> {
    let noisy = |rng: &mut Rng, low: f64, high: f64, q: f64, tau: f64| {
        let filter = Filter::band(rng.range(low, high), q);
        burst(rng, filter, 0.001, tau)
    };
    match material {
        Material::None => Vec::new(),
        Material::Stone => noisy(rng, 1500.0, 4200.0, 3.0, 0.004),
        Material::Dirt => noisy(rng, 400.0, 1400.0, 1.2, 0.007),
        Material::Grass => noisy(rng, 1800.0, 5500.0, 1.2, 0.006),
        Material::Sand => noisy(rng, 3000.0, 7500.0, 0.8, 0.008),
        Material::Gravel => noisy(rng, 900.0, 3600.0, 2.5, 0.005),
        Material::Snow => noisy(rng, 900.0, 2600.0, 1.4, 0.006),
        Material::Leaves => noisy(rng, 2800.0, 7500.0, 1.4, 0.007),
        Material::Wood => {
            let note = rng.range(320.0, 950.0);
            let mut splinter = Track::default();
            splinter.add(0.0, 0.5, ping(note, note * 0.95, 0.001, 0.008));
            splinter.add(0.0, 0.8, noisy(rng, 1200.0, 3200.0, 2.0, 0.003));
            splinter.0
        }
        Material::Glass => {
            let note = rng.range(2600.0, 8200.0);
            ping(note, note, 0.001, rng.range(0.008, 0.028))
        }
        Material::Water => bubble(rng),
    }
}

/// A foot on the material: a heel, and a lighter toe a moment later.
pub fn step(material: Material, rng: &mut Rng) -> Vec<f64> {
    let mut sound = Track::default();
    sound.add(0.0, 1.0, blow(material, rng));
    let toe = rng.range(0.028, 0.045);
    sound.add(toe, rng.range(0.3, 0.5), blow(material, rng));
    cut(sound.0, 0.17)
}

/// A block coming apart: a hard blow, and its bits falling after it.
pub fn breaking(material: Material, rng: &mut Rng) -> Vec<f64> {
    let mut sound = Track::default();
    sound.add(0.0, 1.0, blow(material, rng));
    sound.add(rng.range(0.012, 0.022), 0.8, blow(material, rng));
    for i in 0..22 {
        // Fewer and fainter as time goes on.
        let way = (i as f64 + rng.unit()) / 22.0;
        let at = 0.015 + 0.26 * way * way;
        let gain = rng.range(0.25, 0.8) * (1.0 - 0.75 * way);
        sound.add(at, gain, crumb(material, rng));
    }
    cut(sound.0, 0.4)
}

/// A block set down: one firm blow with weight under it.
pub fn placing(material: Material, rng: &mut Rng) -> Vec<f64> {
    let mut sound = Track::default();
    sound.add(0.0, 1.0, blow(material, rng));
    let low = rng.about(105.0, 0.1);
    sound.add(0.0, 0.35, ping(low, low * 0.6, 0.002, 0.020));
    for _ in 0..3 {
        let at = rng.range(0.02, 0.06);
        sound.add(at, rng.range(0.12, 0.25), crumb(material, rng));
    }
    cut(sound.0, 0.19)
}

/// No longer than `seconds`, and no click where it ends.
fn cut(mut sound: Vec<f64>, seconds: f64) -> Vec<f64> {
    sound.truncate(samples(seconds));
    sound
}
