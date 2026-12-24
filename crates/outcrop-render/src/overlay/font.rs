//! A small bitmap font for the overlay, so that no font file has to be shipped with it.
//!
//! `font.txt` holds the printable ASCII characters in order, 16 to a band and 8 lines to a band.
//! The eighth line is below the baseline. The last glyph, a solid block, stands for every
//! character that is missing.

use egui::{
    Color32, ColorImage, GlyphBitmap, GlyphRasterizer, GlyphRasterizerRequest, RasterizedGlyph,
    Vec2,
};

const SHEET: &[u8] = include_bytes!("font.txt");
const WIDTH: usize = 5;
/// Height of a glyph in font pixels. Text looks right at whole multiples of this size.
pub(super) const HEIGHT: usize = 8;
const BASELINE: usize = 7;
const PER_BAND: usize = 16;
/// Glyphs in a band are separated by a space, and lines end with a newline.
const LINE: usize = PER_BAND * (WIDTH + 1);
const FIRST: u32 = ' ' as u32;
const MISSING: usize = 95;

pub(super) fn rasterizer() -> GlyphRasterizer {
    GlyphRasterizer::new(
        "outcrop::overlay",
        |request: &GlyphRasterizerRequest<'_>| {
            Some(rasterize(request.cluster, request.font_size_px))
        },
    )
}

fn is_set(glyph: usize, x: usize, y: usize) -> bool {
    let line = glyph / PER_BAND * HEIGHT + y;
    SHEET[line * LINE + glyph % PER_BAND * (WIDTH + 1) + x] == b'#'
}

fn rasterize(cluster: &str, size_px: f32) -> RasterizedGlyph {
    let mut chars = cluster.chars();
    let glyph = match (chars.next(), chars.next()) {
        (Some(c), None) => (c as u32)
            .checked_sub(FIRST)
            .map_or(MISSING, |i| (i as usize).min(MISSING)),
        _ => MISSING,
    };
    // Bounded, because the size comes from the window's scale factor.
    let scale = ((size_px / HEIGHT as f32).round() as usize).clamp(1, 16);
    let mut image = ColorImage::filled([WIDTH * scale, HEIGHT * scale], Color32::TRANSPARENT);
    for (i, pixel) in image.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i % (WIDTH * scale), i / (WIDTH * scale));
        if is_set(glyph, x / scale, y / scale) {
            *pixel = Color32::WHITE;
        }
    }
    RasterizedGlyph {
        bitmap: GlyphBitmap {
            image,
            offset_px: Vec2::new(0.0, -((BASELINE * scale) as f32)),
            is_color: false,
        },
        advance_px: ((WIDTH + 1) * scale) as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_has_the_expected_shape() {
        assert_eq!(SHEET.len(), 6 * HEIGHT * LINE);
        for line in SHEET.as_chunks::<LINE>().0 {
            for (i, byte) in line.iter().enumerate() {
                let expected: &[u8] = match i {
                    i if i == LINE - 1 => b"\n",
                    i if i % (WIDTH + 1) == WIDTH => b" ",
                    _ => b"#.",
                };
                assert!(expected.contains(byte), "column {i}");
            }
        }
    }

    #[test]
    fn every_printable_character_has_its_own_glyph() {
        let shapes: std::collections::HashSet<_> = (' '..='~')
            .map(|c| {
                rasterize(c.encode_utf8(&mut [0; 4]), 8.0)
                    .bitmap
                    .image
                    .pixels()
                    .to_vec()
            })
            .collect();
        assert_eq!(shapes.len(), 95);
    }

    #[test]
    fn unknown_characters_become_blocks() {
        let block = rasterize("\u{7f}", 8.0).bitmap.image;
        for cluster in ["é", "語", "\n", "", "e\u{301}"] {
            assert_eq!(rasterize(cluster, 8.0).bitmap.image, block);
        }
    }
}
