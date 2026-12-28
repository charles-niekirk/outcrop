//! The pictures of the toolkit: which files there are, and where in them each picture lies.
//!
//! `cargo xtask textures` paints them, and takes the places from here.

use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

use outcrop_types::{Error, Result};

use crate::text::read_bytes;

/// The width and height of a letter's cell in [`FONT`].
pub const CELL: (u16, u16) = (8, 12);
/// In a cell, the first row of a capital letter. Accents are above it.
pub const CAP_TOP: u16 = 3;
/// In a cell, the row below the feet of the letters.
pub const BASELINE: u16 = 10;

/// An image of a pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct File {
    /// It is `textures/<name>.png`.
    pub name: &'static str,
    pub width: u16,
    pub height: u16,
    /// The row of the whole sheet at which it begins.
    pub top: u16,
}

/// The letters, white on nothing: 16 to a row, in the order of Windows-1252, which is Latin-1 with
/// some typography in the gap that Latin-1 has. They touch the left edges of their cells, and each
/// is as wide as what is drawn of it. The cell of [`MISSING`] stands for every other character.
pub const FONT: File = File {
    name: "ui/font",
    width: 16 * CELL.0,
    height: 16 * CELL.1,
    top: 0,
};

/// Everything else.
pub const WIDGETS: File = File {
    name: "ui/widgets",
    width: FONT.width,
    height: 64,
    top: FONT.height,
};

pub const FILES: [File; 2] = [FONT, WIDGETS];

/// Both files in one, on top of each other.
const SHEET: (u16, u16) = (FONT.width, FONT.height + WIDGETS.height);

/// A picture in the sheet. Its border keeps its size when it is stretched; without one, all of it
/// is stretched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slice {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub border: u16,
}

const fn slice(x: u16, y: u16, w: u16, h: u16, border: u16) -> Slice {
    let y = WIDGETS.top + y;
    Slice { x, y, w, h, border }
}

pub const PANEL: Slice = slice(0, 0, 16, 16, 6);
/// Drawn around the widget with the focus, [`FOCUS_REACH`] pixels larger on each side.
pub const FOCUS: Slice = slice(16, 0, 16, 16, 7);
/// How far the mark of the focus reaches beyond the widget.
pub const FOCUS_REACH: i32 = 2;
pub const TOOLTIP: Slice = slice(32, 0, 12, 12, 4);
/// White, to be tinted.
pub const FILL: Slice = slice(44, 0, 4, 4, 0);

pub const BUTTON: Slice = slice(0, 16, 12, 12, 4);
pub const BUTTON_FOCUSED: Slice = slice(12, 16, 12, 12, 4);
pub const BUTTON_HELD: Slice = slice(24, 16, 12, 12, 4);
pub const BUTTON_DISABLED: Slice = slice(36, 16, 12, 12, 4);

/// What text fields, lists and the tracks of sliders lie in.
pub const INSET: Slice = slice(0, 28, 12, 12, 4);
pub const INSET_ACTIVE: Slice = slice(12, 28, 12, 12, 4);
pub const SLOT: Slice = slice(24, 28, 12, 12, 4);
pub const SLOT_SELECTED: Slice = slice(36, 28, 12, 12, 4);

/// The handle of a slider.
pub const KNOB: Slice = slice(0, 40, 4, 16, 0);
pub const KNOB_FOCUSED: Slice = slice(4, 40, 4, 16, 0);
pub const SWITCH_OFF: Slice = slice(16, 40, 24, 12, 0);
pub const SWITCH_ON: Slice = slice(40, 40, 24, 12, 0);
/// The handle beside a list, and what it runs in.
pub const THUMB: Slice = slice(16, 52, 6, 8, 2);
pub const TRACK: Slice = slice(22, 52, 6, 8, 2);

/// Every picture in [`WIDGETS`].
pub const SLICES: [Slice; 18] = [
    PANEL,
    FOCUS,
    TOOLTIP,
    FILL,
    BUTTON,
    BUTTON_FOCUSED,
    BUTTON_HELD,
    BUTTON_DISABLED,
    INSET,
    INSET_ACTIVE,
    SLOT,
    SLOT_SELECTED,
    KNOB,
    KNOB_FOCUSED,
    SWITCH_OFF,
    SWITCH_ON,
    THUMB,
    TRACK,
];

/// The characters in the part of the font where Latin-1 has none, with their places.
pub const TYPOGRAPHY: [(char, u8); 9] = [
    ('€', 0x80),
    ('…', 0x85),
    ('‘', 0x91),
    ('’', 0x92),
    ('“', 0x93),
    ('”', 0x94),
    ('•', 0x95),
    ('–', 0x96),
    ('—', 0x97),
];

/// The place of the box that stands for a character without a glyph.
pub const MISSING: u8 = 0x7F;

/// The place of a character in the font.
pub fn glyph(c: char) -> u8 {
    match c {
        ' '..='~' | '\u{A0}'..='ÿ' => c as u32 as u8,
        _ => TYPOGRAPHY
            .iter()
            .find(|(known, _)| *known == c)
            .map_or(MISSING, |&(_, place)| place),
    }
}

/// The pictures as they were loaded: pixels for the renderer, and how wide each letter is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Art {
    rgba: Vec<u8>,
    widths: [u8; 256],
}

impl Art {
    /// Reads the images, each from the first pack that has it.
    pub fn load(packs: &[PathBuf]) -> Result<Self> {
        let mut rgba = Vec::new();
        for file in FILES {
            let name = format!("textures/{}.png", file.name);
            let path = packs.iter().map(|pack| pack.join(&name));
            let path = path.clone().find(|path| path.is_file());
            let path = path.ok_or_else(|| Error::Content {
                message: "not found in any pack".to_owned(),
                file: name,
            })?;
            rgba.extend(read(&path, file)?);
        }
        let widths = std::array::from_fn(|i| width(&rgba, i));
        Ok(Self { rgba, widths })
    }

    /// Width and height in pixels.
    pub fn size(&self) -> (u32, u32) {
        (SHEET.0.into(), SHEET.1.into())
    }

    /// sRGB with straight alpha, four bytes per pixel, row by row from the top.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    pub(crate) fn widths(&self) -> &[u8; 256] {
        &self.widths
    }
}

/// How many columns of a glyph have something in them. One without any, such as the space, is as
/// wide as a narrow letter.
fn width(rgba: &[u8], glyph: usize) -> u8 {
    let (w, h) = (usize::from(CELL.0), usize::from(CELL.1));
    let (left, top) = (glyph % 16 * w, glyph / 16 * h);
    let is_set = |x: usize, y: usize| {
        let at = (top + y) * usize::from(SHEET.0) + left + x;
        rgba[at * 4 + 3] > 0
    };
    let last = (0..w).rev().find(|&x| (0..h).any(|y| is_set(x, y)));
    last.map_or(2, |x| x as u8 + 1)
}

fn read(path: &Path, file: File) -> Result<Vec<u8>> {
    // Far more than an uncompressed image of that size takes.
    let bytes = read_bytes(path, 1 << 20)?;
    decode(&bytes, file).map_err(|message| Error::Content {
        file: path.display().to_string(),
        message,
    })
}

/// Believes nothing that the file says about its size.
fn decode(bytes: &[u8], file: File) -> Result<Vec<u8>, String> {
    let expected = (u32::from(file.width), u32::from(file.height));
    let check = |size: (u32, u32), colour, depth| {
        if size != expected {
            let ((w, h), (ew, eh)) = (size, expected);
            Err(format!("{w}×{h} pixels, expected {ew}×{eh}"))
        } else if (colour, depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
            Err("expected 8 bits per channel and RGBA".to_owned())
        } else {
            Ok(())
        }
    };
    let text = |e: png::DecodingError| e.to_string();
    let limits = png::Limits { bytes: 1 << 20 };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), limits);
    let info = decoder.read_header_info().map_err(text)?;
    check(info.size(), info.color_type, info.bit_depth)?;
    let mut rgba = vec![0; usize::from(file.width) * usize::from(file.height) * 4];
    let mut reader = decoder.read_info().map_err(text)?;
    let info = reader.next_frame(&mut rgba).map_err(text)?;
    // The first frame of an animation may be smaller than the image.
    check((info.width, info.height), info.color_type, info.bit_depth)?;
    Ok(rgba)
}

#[cfg(test)]
pub(crate) fn base_pack() -> [PathBuf; 1] {
    [Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base")]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_lie_in_the_sheet_and_do_not_overlap() {
        for (i, a) in SLICES.iter().enumerate() {
            assert!(a.x + a.w <= WIDGETS.width);
            assert!(a.y >= WIDGETS.top && a.y + a.h <= WIDGETS.top + WIDGETS.height);
            assert!(2 * a.border < a.w.min(a.h) || a.border == 0, "{a:?}");
            for b in &SLICES[i + 1..] {
                let apart =
                    a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(apart, "{a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn every_character_of_latin_1_has_its_own_glyph() {
        let art = Art::load(&base_pack()).unwrap();
        let shape = |place: u8| {
            let (w, h) = (usize::from(CELL.0), usize::from(CELL.1));
            let place = usize::from(place);
            let mut rows = Vec::new();
            for y in 0..h {
                let at = (place / 16 * h + y) * usize::from(FONT.width) + place % 16 * w;
                rows.extend_from_slice(&art.rgba[at * 4..(at + w) * 4]);
            }
            rows
        };
        let characters = (' '..='~').chain('\u{A0}'..='ÿ');
        let characters = characters.chain(TYPOGRAPHY.map(|(c, _)| c));
        let mut seen = std::collections::HashMap::new();
        for c in characters {
            // These look like the space and the hyphen, and should.
            if matches!(c, '\u{A0}' | '\u{AD}') {
                continue;
            }
            assert_ne!(glyph(c), MISSING, "{c}");
            assert_ne!(shape(glyph(c)), shape(MISSING), "{c}");
            if let Some(other) = seen.insert(shape(glyph(c)), c) {
                panic!("{c} looks like {other}");
            }
            let width = art.widths[usize::from(glyph(c))];
            assert!((1..CELL.0 as u8).contains(&width), "{c} is {width} wide");
        }
        for c in ['語', '\n', '\u{80}', '\u{301}'] {
            assert_eq!(glyph(c), MISSING);
        }
        // Numbers that change must not make what follows them jump.
        assert!(('0'..='9').all(|c| art.widths[c as usize] == art.widths[usize::from(b'0')]));
    }

    #[test]
    fn a_wrong_image_is_an_error() {
        let encode = |width: u32, height: u32| {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&vec![0; (width * height * 4) as usize])
                .unwrap();
            writer.finish().unwrap();
            bytes
        };
        let (width, height) = (FONT.width.into(), FONT.height.into());
        let right = encode(width, height);
        assert!(decode(&right, FONT).is_ok());
        let error = decode(&encode(width, height + 1), FONT).unwrap_err();
        assert!(error.contains("128×193"), "{error}");
        for end in 0..right.len() / 2 {
            assert!(decode(&right[..end], FONT).is_err());
        }
        // A header that claims a gigantic size.
        let mut huge = right.clone();
        huge[16..24].fill(0x7F);
        assert!(decode(&huge, FONT).is_err());

        let error = Art::load(&[PathBuf::from("nowhere")]).unwrap_err();
        assert!(error.to_string().contains("ui/font.png"), "{error}");
    }
}
