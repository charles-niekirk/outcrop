//! `cargo xtask sounds`: makes the sounds of the base pack from noise and simple notes.
//!
//! The output is mono 16-bit WAV at [`dsp::RATE`], and the same on every system: the samples come
//! from `+ - * /`, `sqrt`, `floor` and `libm` alone. Every sound is brought to the loudness of
//! its kind, and no sample goes above [`CEILING`].

mod dsp;
mod matter;
mod measure;
mod preview;
mod wav;
mod world;

#[cfg(test)]
mod tests;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use outcrop_content::Material;

use dsp::Rng;

/// The highest any sample may be, as a share of full scale: -4 dB. Leaves room for the mixer,
/// which makes one side up to 2 dB louder, and for resampling, which overshoots a little.
const CEILING: f64 = 0.63;

/// The materials that make a sound, and what they are called in file names.
const MATERIALS: [(Material, &str); 10] = [
    (Material::Stone, "stone"),
    (Material::Dirt, "dirt"),
    (Material::Grass, "grass"),
    (Material::Sand, "sand"),
    (Material::Gravel, "gravel"),
    (Material::Wood, "wood"),
    (Material::Leaves, "leaves"),
    (Material::Glass, "glass"),
    (Material::Snow, "snow"),
    (Material::Water, "water"),
];

/// How many of each, so that the same one is not heard twice in a row.
const VARIANTS: u32 = 3;

/// One file of the pack.
struct Sound {
    /// Without `.wav`.
    name: String,
    /// Played over and over.
    loops: bool,
    /// Between -1 and 1.
    samples: Vec<f64>,
}

/// How loud each kind of sound is made: see [`measure::loudness`], in decibels.
const STEP: f64 = -22.0;
const BREAK: f64 = -18.0;
const PLACE: f64 = -19.0;
const SPLASH: f64 = -19.0;
const WATER: f64 = -27.0;
const CAVE: f64 = -30.0;
const DRIP: f64 = -22.0;
const CLICK: f64 = -23.0;

/// Every sound of the base pack, made anew.
fn all() -> Vec<Sound> {
    let mut sounds = Vec::new();
    type Make = fn(Material, &mut Rng) -> Vec<f64>;
    let kinds: [(&str, Make, f64); 3] = [
        ("step", matter::step, STEP),
        ("break", matter::breaking, BREAK),
        ("place", matter::placing, PLACE),
    ];
    for (kind, make, level) in kinds {
        for (material, matter) in MATERIALS {
            for n in 1..=VARIANTS {
                let name = format!("{kind}_{matter}_{n}");
                sounds.push(shot(name, level, |rng| make(material, rng)));
            }
        }
    }
    for n in 1..=VARIANTS {
        sounds.push(shot(format!("splash_{n}"), SPLASH, world::splash));
        sounds.push(shot(format!("drip_{n}"), DRIP, world::drip));
    }
    sounds.push(shot("click".into(), CLICK, world::click));
    for (name, level, make) in [
        ("water", WATER, world::water as fn(&mut Rng) -> Vec<f64>),
        ("cave", CAVE, world::cave),
    ] {
        let mut samples = make(&mut Rng::new(seed(name)));
        measure::bring_to(&mut samples, level, CEILING);
        sounds.push(Sound {
            name: name.into(),
            loops: true,
            samples,
        });
    }
    sounds
}

/// A sound that is played once: it begins and ends at nothing, so that there is no click.
fn shot(name: String, level: f64, make: impl Fn(&mut Rng) -> Vec<f64>) -> Sound {
    let mut samples = make(&mut Rng::new(seed(&name)));
    measure::steady(&mut samples);
    measure::trim(&mut samples);
    measure::bring_to(&mut samples, level, CEILING);
    Sound {
        name,
        loops: false,
        samples,
    }
}

/// Each sound has noise of its own, which only goes by its name.
fn seed(name: &str) -> u64 {
    // FNV-1a.
    name.bytes().fold(0xCBF2_9CE4_8422_2325, |h, byte| {
        (h ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    })
}

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Write nothing; fail if the sounds on disk differ from what the code makes.
    #[arg(long)]
    check: bool,
    /// Also write all sounds in one file, a table of how loud they are, and a picture of them.
    #[arg(long, value_name = "DIR")]
    preview: Option<PathBuf>,
}

pub fn run(args: &Args) -> Result<()> {
    let folder = base_pack().join("sounds");
    let sounds = all();
    if args.check {
        check(&folder, &sounds)?;
        println!("{} sounds are up to date", sounds.len());
    } else {
        let written = write(&folder, &sounds)?;
        println!("{written} of {} sounds written", sounds.len());
    }
    if let Some(dir) = &args.preview {
        preview::write(dir, &sounds)?;
        println!("preview: {}", dir.display());
    }
    Ok(())
}

fn base_pack() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/base")
}

fn file(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.wav"))
}

/// Writes the files that differ and returns how many there were.
fn write(folder: &Path, sounds: &[Sound]) -> Result<usize> {
    let mut written = 0;
    for sound in sounds {
        let path = file(folder, &sound.name);
        let bytes = wav::encode(&sound.samples);
        if fs::read(&path).is_ok_and(|old| old == bytes) {
            continue;
        }
        save(&path, &bytes)?;
        written += 1;
    }
    Ok(written)
}

fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))
}

/// Fails, naming each file, if the folder does not hold exactly the sounds that the code makes.
fn check(folder: &Path, sounds: &[Sound]) -> Result<()> {
    let mut problems = Vec::new();
    let mut expected = Vec::new();
    for sound in sounds {
        let path = file(folder, &sound.name);
        match fs::read(&path) {
            Ok(bytes) if bytes == wav::encode(&sound.samples) => {}
            Ok(_) => problems.push(format!("differs: {}", path.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                problems.push(format!("missing: {}", path.display()));
            }
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", path.display()));
            }
        }
        expected.push(path);
    }
    let entries = match fs::read_dir(folder) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("listing {}", folder.display())),
    };
    for entry in entries.into_iter().flatten() {
        let path = entry?.path();
        let hidden = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with('.'));
        if !hidden && !expected.contains(&path) {
            problems.push(format!("not made by anything: {}", path.display()));
        }
    }
    if !problems.is_empty() {
        bail!(
            "sounds are out of date; run `cargo xtask sounds` and remove stray files\n{}",
            problems.join("\n")
        );
    }
    Ok(())
}
