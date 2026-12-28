use std::collections::BTreeSet;

use outcrop_content::Content;
use outcrop_types::BlockState;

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
