//! Mono 16-bit WAV: a header of 44 bytes and the samples.

use super::dsp::RATE;

/// `samples` run from -1 to 1. Every file of the pack is written this way.
pub fn encode(samples: &[f64]) -> Vec<u8> {
    let data = 2 * samples.len() as u32;
    let mut bytes = Vec::with_capacity(44 + data as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    // PCM, one channel.
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(2 * RATE).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for &sample in samples {
        bytes.extend_from_slice(&quantise(sample).to_le_bytes());
    }
    bytes
}

pub fn quantise(sample: f64) -> i16 {
    // Rounds to the nearest; `as` keeps what is out of range at the ends.
    (sample * 32767.0 + 0.5).floor() as i16
}
