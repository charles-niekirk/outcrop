use std::collections::BTreeSet;

use outcrop_content::Content;
use outcrop_types::BlockState;

use super::dsp::{Filter, RATE, samples};
use super::measure::{peak, trim};
use super::*;

/// The acceptance check of the brief. On CI this also shows that other systems make the same
/// bytes.
#[test]
fn files_on_disk_are_what_the_code_makes_and_none_clips() {
    let sounds = all();
    check(&base_pack().join("sounds"), &sounds).expect("`cargo xtask sounds`");

    let names: BTreeSet<&str> = sounds.iter().map(|sound| sound.name.as_str()).collect();
    assert_eq!(names.len(), sounds.len(), "a name is used twice");

    for sound in &sounds {
        let name = &sound.name;
        let top = peak(&sound.samples);
        assert!(top <= CEILING + 1.0e-9, "{name} peaks at {top}");
        assert!(top > 0.02, "{name} can hardly be heard: {top}");
        let highest = sound
            .samples
            .iter()
            .map(|&x| wav::quantise(x).unsigned_abs())
            .max();
        assert!(highest.unwrap_or(0) < i16::MAX as u16, "{name} clips");
        let mean = sound.samples.iter().sum::<f64>() / sound.samples.len() as f64;
        assert!(mean.abs() < 0.005, "{name} is off centre by {mean}");
    }
}

/// What is played once begins and ends at nothing. What loops goes on from its last sample to its
/// first without a jump.
#[test]
fn no_sound_clicks_where_it_begins_or_ends() {
    for sound in all() {
        let name = &sound.name;
        let (first, last) = (sound.samples[0], sound.samples[sound.samples.len() - 1]);
        if sound.loops {
            let usual = sound.samples.windows(2).map(|w| (w[1] - w[0]).abs());
            let largest = usual.fold(0.0, f64::max);
            let seam = (first - last).abs();
            assert!(seam <= largest, "{name} jumps by {seam} at its seam");
        } else {
            assert!(first.abs() < 0.002, "{name} begins at {first}");
            assert!(last.abs() < 0.002, "{name} ends at {last}");
            let mut again = sound.samples.clone();
            trim(&mut again);
            let kept = again.len() as f64 / sound.samples.len() as f64;
            assert!(kept > 0.95, "{name} goes on in silence");
        }
    }
}

/// A block of a material without sounds would be silent, and nobody would be told.
#[test]
fn every_material_of_the_base_pack_has_its_sounds() {
    let content = Content::load(&[base_pack()]).expect("the base pack loads");
    let used: Vec<Material> = (0..content.blocks.len())
        .map(|state| content.blocks.props(BlockState(state as u16)).material)
        .filter(|material| *material != Material::None)
        .collect();
    assert!(!used.is_empty());
    for material in used {
        let known = MATERIALS.iter().any(|(other, _)| *other == material);
        assert!(known, "{material:?} has no sounds");
    }
}

/// The samples of the three variants of a sound, one after another.
fn variants(sounds: &[Sound], name: &str) -> Vec<f64> {
    let wanted = |sound: &&Sound| sound.name.starts_with(&format!("{name}_"));
    let found = sounds.iter().filter(wanted);
    found.flat_map(|sound| sound.samples.clone()).collect()
}

/// How often the wave crosses zero, as a pitch: a rough measure of how bright a noise is.
fn brightness(sound: &[f64]) -> f64 {
    let crossings = sound.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0));
    crossings.count() as f64 / 2.0 / (sound.len() as f64 / f64::from(RATE))
}

/// Grass and sand are both swishes, gravel and snow both crunches. Each pair is kept far apart.
#[test]
fn materials_that_are_alike_are_an_octave_apart() {
    let sounds = all();
    let of = |name| brightness(&variants(&sounds, name));
    for (bright, dark) in [("step_sand", "step_grass"), ("step_gravel", "step_snow")] {
        let (high, low) = (of(bright), of(dark));
        assert!(high > 2.0 * low, "{bright} {high} Hz, {dark} {low} Hz");
    }
}

/// Small speakers give next to nothing below 200 Hz.
#[test]
fn the_cave_is_heard_on_small_speakers() {
    let sounds = all();
    let cave = sounds.iter().find(|sound| sound.name == "cave").unwrap();
    let energy = |sound: &[f64]| sound.iter().map(|x| x * x).sum::<f64>();
    let mut low_cut = [Filter::high(200.0, 0.7), Filter::high(200.0, 0.7)];
    let above: Vec<f64> = (cave.samples.iter())
        .map(|&x| low_cut.iter_mut().fold(x, |x, filter| filter.next(x)))
        .collect();
    let share = energy(&above) / energy(&cave.samples);
    assert!(share > 0.5, "{share}");
}

#[test]
fn a_step_on_glass_rings() {
    for sound in all().iter().filter(|s| s.name.starts_with("step_glass")) {
        let windows: Vec<f64> = (sound.samples.chunks(samples(0.005))).map(peak).collect();
        let loudest = peak(&windows);
        let last = windows.iter().rposition(|&w| w > loudest / 10.0).unwrap();
        assert!(last * 5 >= 120, "{} rings for {} ms", sound.name, last * 5);
    }
}

#[test]
fn the_echoes_of_a_drip_do_not_come_evenly() {
    for seed in 0..100 {
        let echoes = world::echoes(&mut Rng::new(seed));
        let gaps = [1, 2, 3].map(|i| echoes[i].0 - echoes[i - 1].0);
        assert!(
            gaps[1] > 1.4 * gaps[0] && gaps[1] > 1.1 * gaps[2],
            "{gaps:?}"
        );
        assert!(gaps[2] > 1.1 * gaps[0], "{gaps:?}");
    }
}

#[test]
fn variants_of_a_sound_differ() {
    let sounds = all();
    for pair in sounds.iter().filter(|sound| sound.name.ends_with("_1")) {
        let second = pair.name.replace("_1", "_2");
        let other = sounds.iter().find(|sound| sound.name == second).unwrap();
        assert_ne!(wav::encode(&pair.samples), wav::encode(&other.samples));
    }
}

#[test]
fn check_names_what_is_missing_changed_or_left_over() {
    let dir = tempfile::tempdir().unwrap();
    let sounds = vec![
        shot("one".into(), CLICK, world::click),
        shot("two".into(), CLICK, world::click),
    ];
    assert_eq!(write(dir.path(), &sounds).unwrap(), 2);
    check(dir.path(), &sounds).unwrap();
    assert_eq!(write(dir.path(), &sounds).unwrap(), 0);

    fs::write(file(dir.path(), "one"), b"something else").unwrap();
    fs::remove_file(file(dir.path(), "two")).unwrap();
    fs::write(dir.path().join("three.wav"), b"stray").unwrap();
    let error = check(dir.path(), &sounds).unwrap_err().to_string();
    for part in ["differs: ", "one.wav", "missing: ", "two.wav", "three.wav"] {
        assert!(error.contains(part), "{part} not in {error}");
    }
}
