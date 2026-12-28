//! Reads the WAV files of packs: 16-bit PCM, mono or stereo. Files are not to be trusted, so
//! nothing here panics, and a sound takes at most four times the memory of its file: each
//! sample of a mono file is played to both ears as `f32`.

use std::sync::Arc;

use kira::Frame;

/// The longest file that is read: a minute and a half of what the base pack has, far more than
/// any sound effect.
pub const MAX_BYTES: u64 = 4 << 20;
const RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum WavError {
    #[error("not a WAV file")]
    NotWav,
    #[error("it ends in the middle of a part")]
    CutShort,
    #[error("only 16-bit PCM, mono or stereo, at 8 to 192 kHz is read")]
    Format,
    #[error("it has no sound in it")]
    Empty,
}

/// The sample rate and the sound.
pub fn decode(bytes: &[u8]) -> Result<(u32, Arc<[Frame]>), WavError> {
    let riff = bytes.get(..12).ok_or(WavError::NotWav)?;
    if &riff[..4] != b"RIFF" || &riff[8..] != b"WAVE" {
        return Err(WavError::NotWav);
    }
    let mut rest = &bytes[12..];
    let mut format = None;
    while let Some((head, after)) = rest.split_first_chunk::<8>() {
        let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let part = after.get(..length).ok_or(WavError::CutShort)?;
        match &head[..4] {
            b"fmt " => format = Some(read_format(part)?),
            b"data" => {
                let (rate, channels) = format.ok_or(WavError::Format)?;
                let frames: Arc<[Frame]> = part
                    .chunks_exact(2 * channels)
                    .map(|frame| {
                        let at = |i: usize| {
                            let sample = i16::from_le_bytes([frame[2 * i], frame[2 * i + 1]]);
                            f32::from(sample) / 32768.0
                        };
                        Frame::new(at(0), at(channels - 1))
                    })
                    .collect();
                return if frames.is_empty() {
                    Err(WavError::Empty)
                } else {
                    Ok((rate, frames))
                };
            }
            _ => {}
        }
        // Parts begin at even places.
        rest = after.get(length + length % 2..).unwrap_or_default();
    }
    Err(WavError::Empty)
}

/// The sample rate and the number of channels.
fn read_format(part: &[u8]) -> Result<(u32, usize), WavError> {
    let part = part.get(..16).ok_or(WavError::CutShort)?;
    let short = |at: usize| u16::from_le_bytes([part[at], part[at + 1]]);
    let rate = u32::from_le_bytes([part[4], part[5], part[6], part[7]]);
    let (kind, channels, bits) = (short(0), short(2), short(14));
    let is_read = kind == 1 && matches!(channels, 1 | 2) && bits == 16 && RATES.contains(&rate);
    is_read
        .then_some((rate, usize::from(channels)))
        .ok_or(WavError::Format)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn file(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec();
        bytes.extend(channels.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * 2 * u32::from(channels)).to_le_bytes());
        bytes.extend((2 * channels).to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        // A part that says nothing to us, of odd length.
        bytes.extend(b"LIST\x03\0\0\0abc\0");
        bytes.extend(b"data");
        bytes.extend((2 * samples.len() as u32).to_le_bytes());
        bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        bytes
    }

    #[test]
    fn reads_mono_and_stereo() {
        let (rate, mono) = decode(&file(22_050, 1, &[0, 16384, -32768])).unwrap();
        assert_eq!(rate, 22_050);
        assert_eq!(&mono[..], [0.0, 0.5, -1.0].map(Frame::from_mono));
        let (_, stereo) = decode(&file(48_000, 2, &[16384, -16384])).unwrap();
        assert_eq!(&stereo[..], [Frame::new(0.5, -0.5)]);
    }

    #[test]
    fn says_what_is_wrong() {
        let good = file(22_050, 1, &[1, 2]);
        assert_eq!(decode(b"not sound at all").unwrap_err(), WavError::NotWav);
        assert_eq!(
            decode(&good[..good.len() - 1]).unwrap_err(),
            WavError::CutShort
        );
        assert_eq!(decode(&good[..12]).unwrap_err(), WavError::Empty);
        assert_eq!(decode(&file(22_050, 1, &[])).unwrap_err(), WavError::Empty);
        assert_eq!(decode(&file(1, 1, &[1])).unwrap_err(), WavError::Format);
        assert_eq!(
            decode(&file(22_050, 3, &[1])).unwrap_err(),
            WavError::Format
        );
        // A length far beyond the file asks for no memory.
        let mut huge = good.clone();
        let at = huge.len() - 8;
        huge[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode(&huge).unwrap_err(), WavError::CutShort);
    }

    proptest! {
        #[test]
        fn never_panics(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
            let _ = decode(&bytes);
        }

        #[test]
        fn never_panics_on_a_damaged_file(
            at in 0usize..64, byte in any::<u8>(), length in 0usize..70,
        ) {
            let mut bytes = file(22_050, 2, &[1, 2, 3, 4]);
            if let Some(there) = bytes.get_mut(at) {
                *there = byte;
            }
            bytes.truncate(length);
            let _ = decode(&bytes);
        }
    }
}
