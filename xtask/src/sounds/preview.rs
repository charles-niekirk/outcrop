//! For whoever wants to judge the sounds: all of them in one file, a table of how loud they are,
//! and a picture with the wave and the spectrum of each.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::Result;

use super::dsp::{RATE, samples};
use super::measure::{decibels, loudness, lufs, peak};
use super::{Sound, save, wav};

/// Size of the picture of one sound.
const WIDTH: usize = 160;
const WAVE: usize = 48;
const SPECTRUM: usize = 64;
const GAP: usize = 6;
/// The longest sound whose picture is to scale. Longer ones are squeezed.
const LONGEST: f64 = 0.65;

pub fn write(folder: &Path, sounds: &[Sound]) -> Result<()> {
    let mut all = Vec::new();
    let mut table = String::from(
        "| Sound | Seconds | Peak dBFS | Loudest 50 ms, K-weighted, dB | Loudness LUFS |\n\
         | --- | --: | --: | --: | --: |\n",
    );
    for sound in sounds {
        all.extend_from_slice(&sound.samples);
        if sound.loops {
            // Twice, so that the seam is heard.
            all.extend_from_slice(&sound.samples);
        }
        all.resize(all.len() + samples(0.35), 0.0);
        writeln!(
            table,
            "| {} | {:.2} | {:.1} | {:.1} | {:.1} |",
            sound.name,
            sound.samples.len() as f64 / f64::from(RATE),
            decibels(peak(&sound.samples)),
            decibels(loudness(&sound.samples)),
            lufs(&sound.samples),
        )?;
    }
    save(&folder.join("all.wav"), &wav::encode(&all))?;
    save(&folder.join("loudness.md"), table.as_bytes())?;
    save(&folder.join("waves.png"), &picture(sounds)?)
}

/// Three to a row, in the order of the table: the variants of one sound lie side by side.
fn picture(sounds: &[Sound]) -> Result<Vec<u8>> {
    let columns = 3;
    let rows = sounds.len().div_ceil(columns);
    let (cell_w, cell_h) = (WIDTH + GAP, WAVE + SPECTRUM + GAP);
    let (width, height) = (columns * cell_w, rows * cell_h);
    let mut pixels = vec![40u8; width * height];
    for (i, sound) in sounds.iter().enumerate() {
        let (left, top) = (i % columns * cell_w, i / columns * cell_h);
        let span = if sound.loops {
            sound.samples.len()
        } else {
            samples(LONGEST)
        };
        for x in 0..WIDTH {
            let (from, to) = (x * span / WIDTH, (x + 1) * span / WIDTH);
            let part = sound.samples.get(from..to.min(sound.samples.len()));
            let mut put = |y: usize, grey: u8| pixels[(top + y) * width + left + x] = grey;
            (0..WAVE + SPECTRUM).for_each(|y| put(y, 0));
            let Some(part) = part.filter(|part| !part.is_empty()) else {
                continue;
            };
            let high = peak(part).min(1.0);
            let reach = (high * (WAVE / 2) as f64) as usize;
            (WAVE / 2 - reach..WAVE / 2 + reach.max(1)).for_each(|y| put(y, 255));
            // The spectrum, low at the bottom.
            for y in 0..SPECTRUM {
                let frequency = (SPECTRUM - y) as f64 / SPECTRUM as f64 * f64::from(RATE) / 2.0;
                let level = decibels(strength(&sound.samples, from, frequency));
                let grey = ((level + 70.0) / 50.0).clamp(0.0, 1.0) * 255.0;
                put(WAVE + y, grey as u8);
            }
        }
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width as u32, height as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    Ok(bytes)
}

/// How much of `frequency` there is around the sample `from`.
fn strength(sound: &[f64], from: usize, frequency: f64) -> f64 {
    const WINDOW: usize = 256;
    let step = std::f64::consts::TAU * frequency / f64::from(RATE);
    let (mut real, mut imaginary) = (0.0, 0.0);
    for i in 0..WINDOW {
        let x = sound.get(from + i).copied().unwrap_or(0.0);
        let turn = step * i as f64;
        let hann = 0.5 - 0.5 * libm::cos(std::f64::consts::TAU * i as f64 / WINDOW as f64);
        real += hann * x * libm::cos(turn);
        imaginary += hann * x * libm::sin(turn);
    }
    (real * real + imaginary * imaginary).sqrt() / (WINDOW / 4) as f64
}
