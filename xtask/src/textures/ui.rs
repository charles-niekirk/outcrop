//! The interface: letters, and the parts that panels, buttons and the rest are put together from.
//!
//! Where each part lies is decided by `outcrop_ui::art`, which also draws with them. Edges have to
//! look the same all along, because they are stretched.

use outcrop_ui::art::{self, File, Slice};

use super::canvas::{Rgba, opaque};
use super::palette::{Rgb, hex, mix};

/// An image of any size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    rgba: Vec<u8>,
}

impl Picture {
    fn new(file: File) -> Self {
        let (width, height) = (file.width.into(), file.height.into());
        Self {
            width,
            height,
            rgba: vec![0; (width * height * 4) as usize],
        }
    }

    fn set(&mut self, x: i32, y: i32, color: Rgba) {
        let inside = |v: i32, end: u32| (0..end as i32).contains(&v);
        assert!(inside(x, self.width) && inside(y, self.height), "{x}, {y}");
        let at = (y as usize * self.width as usize + x as usize) * 4;
        self.rgba[at..at + 4].copy_from_slice(&color);
    }

    /// The pixels row by row from the top, four bytes each.
    pub fn bytes(&self) -> &[u8] {
        &self.rgba
    }
}

/// The images with their names, in the order of [`art::FILES`].
pub fn paint_all() -> [(&'static str, Picture); 2] {
    [(art::FONT.name, font()), (art::WIDGETS.name, widgets())]
}

// Letters.

const LETTERS: &str = include_str!("ui_font.txt");
/// From the top of a capital to the lowest foot of a letter that goes below the line.
const ROWS: usize = 9;

/// Set pixels, row by row from the top of a capital.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Glyph {
    width: usize,
    rows: [Vec<bool>; ROWS],
}

/// Reads the glyphs of `ui_font.txt`.
fn letters() -> Vec<(char, Glyph)> {
    let mut found: Vec<(char, Glyph)> = Vec::new();
    // The first glyph of the band, and the next row.
    let (mut band, mut row) = (0, 0);
    let lines = LETTERS
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with(';'));
    for line in lines {
        if let Some(names) = line.strip_prefix("= ") {
            (band, row) = (found.len(), 0);
            for name in names.split(' ') {
                let mut chars = name.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else {
                    panic!("{name:?} is not one character");
                };
                let rows = Default::default();
                found.push((c, Glyph { width: 0, rows }));
            }
            continue;
        }
        let parts: Vec<&str> = line.split(' ').collect();
        assert_eq!(parts.len(), found.len() - band, "{line}");
        for ((c, glyph), part) in found[band..].iter_mut().zip(parts) {
            assert!(row == 0 || glyph.width == part.len(), "{c}: {part}");
            glyph.width = part.len();
            glyph.rows[row] = part.chars().map(|p| p == '#').collect();
        }
        row += 1;
    }
    found
}

#[derive(Clone, Copy, Debug)]
enum Accent {
    Grave,
    Acute,
    Circumflex,
    Tilde,
    Diaeresis,
    Ring,
    Cedilla,
}

/// Letters with their accents: what is written, the letter below it, and the accent.
const ACCENTED: &str = "\
    ÀA` ÁA´ ÂA^ ÃA~ ÄA¨ ÅA° ÇC¸ ÈE` ÉE´ ÊE^ ËE¨ ÌI` ÍI´ ÎI^ ÏI¨ ÑN~ ÒO` ÓO´ ÔO^ ÕO~ ÖO¨ ÙU` \
    ÚU´ ÛU^ ÜU¨ ÝY´ àa` áa´ âa^ ãa~ äa¨ åa° çc¸ èe` ée´ êe^ ëe¨ ìi` íi´ îi^ ïi¨ ñn~ òo` óo´ \
    ôo^ õo~ öo¨ ùu` úu´ ûu^ üu¨ ýy´ ÿy¨";

impl Accent {
    fn from_mark(mark: char) -> Self {
        match mark {
            '`' => Self::Grave,
            '´' => Self::Acute,
            '^' => Self::Circumflex,
            '~' => Self::Tilde,
            '¨' => Self::Diaeresis,
            '°' => Self::Ring,
            '¸' => Self::Cedilla,
            _ => panic!("unknown accent {mark}"),
        }
    }

    /// Its rows. One over a letter of even width is of even width too, so that both have the
    /// same middle.
    fn rows(self, even: bool) -> &'static [&'static str] {
        match (self, even) {
            (Self::Grave, _) => &["#.", ".#"],
            (Self::Acute, _) => &[".#", "#."],
            (Self::Circumflex, false) => &[".#.", "#.#"],
            (Self::Circumflex, true) => &[".##.", "#..#"],
            (Self::Tilde, _) => &[".#.#", "#.#."],
            (Self::Diaeresis, false) => &["...", "#.#"],
            (Self::Diaeresis, true) => &["....", "#..#"],
            (Self::Ring, false) => &[".#.", "#.#", ".#."],
            (Self::Ring, true) => &[".##.", "#..#", ".##."],
            (Self::Cedilla, _) => &[".#", "#."],
        }
    }
}

fn font() -> Picture {
    let mut picture = Picture::new(art::FONT);
    let letters = letters();
    for (c, glyph) in &letters {
        draw(&mut picture, *c, glyph.width, &glyph.rows, 0);
    }
    // Looks like the hyphen.
    let hyphen = find(&letters, '-');
    draw(&mut picture, '\u{AD}', hyphen.width, &hyphen.rows, 0);

    for entry in ACCENTED.split_whitespace() {
        let parts: Vec<char> = entry.chars().collect();
        let &[c, base, mark] = parts.as_slice() else {
            panic!("{entry}");
        };
        let accent = Accent::from_mark(mark);
        let mut base_glyph = find(&letters, base).clone();
        if base == 'i' {
            // The accent takes the place of the dot.
            base_glyph.rows[0].fill(false);
        }
        let rows = accent.rows(base_glyph.width.is_multiple_of(2));
        let width = base_glyph.width.max(rows[0].len());
        draw(
            &mut picture,
            c,
            width,
            &base_glyph.rows,
            (width - base_glyph.width) / 2,
        );
        let small = base.is_ascii_lowercase();
        let top = match accent {
            Accent::Cedilla => i32::from(art::BASELINE),
            // One row between them. A ring is higher, and on a capital it touches.
            Accent::Ring if small => 1,
            _ if small => 2,
            _ => 0,
        };
        // An acute leans to the right of the middle, all others to the left.
        let spare = width - rows[0].len();
        let left = if matches!(accent, Accent::Acute) {
            spare.div_ceil(2)
        } else {
            spare / 2
        };
        let (x, y) = cell(c);
        for (dy, row) in rows.iter().enumerate() {
            for (dx, _) in row.chars().enumerate().filter(|(_, p)| *p == '#') {
                picture.set(x + (left + dx) as i32, y + top + dy as i32, INK);
            }
        }
    }

    // A box for all others.
    let (x, y) = cell_of(art::MISSING);
    for dy in 0..7 {
        for dx in 0..5 {
            if dy % 6 == 0 || dx % 4 == 0 {
                picture.set(x + dx, y + i32::from(art::CAP_TOP) + dy, INK);
            }
        }
    }
    picture
}

/// To be tinted.
const INK: Rgba = [255; 4];

fn find(letters: &[(char, Glyph)], c: char) -> &Glyph {
    let found = letters.iter().find(|(known, _)| *known == c);
    &found.unwrap_or_else(|| panic!("no glyph for {c}")).1
}

/// The corner of a character's cell.
fn cell(c: char) -> (i32, i32) {
    let place = art::glyph(c);
    assert_ne!(place, art::MISSING, "{c} has no place in the font");
    cell_of(place)
}

fn cell_of(place: u8) -> (i32, i32) {
    let (w, h) = art::CELL;
    let place = u16::from(place);
    (i32::from(place % 16 * w), i32::from(place / 16 * h))
}

fn draw(picture: &mut Picture, c: char, width: usize, rows: &[Vec<bool>; ROWS], right: usize) {
    // The last column of a cell stays empty.
    assert!(width < usize::from(art::CELL.0), "{c} is too wide");
    let (x, y) = cell(c);
    for (dy, row) in rows.iter().enumerate() {
        for (dx, _) in row.iter().enumerate().filter(|(_, set)| **set) {
            let y = y + i32::from(art::CAP_TOP) + dy as i32;
            picture.set(x + (right + dx) as i32, y, INK);
        }
    }
}

// Widgets. The panels are cut out of layered rock, and the buttons are slabs of slate.

const OUTLINE: Rgb = hex(0x1A_1220);
const SLATE: Rgb = hex(0x62_5569);
const PALE: Rgb = hex(0xD9_C6B0);
const DEEP: Rgb = hex(0x2E_2636);
const PIT: Rgb = hex(0x1F_1827);
const AMBER: Rgb = hex(0xFF_C462);
const MOSS: Rgb = hex(0x7C_9A4E);
const SANDSTONE: Rgb = hex(0xD0_AC78);
const RUST: Rgb = hex(0xA8_6340);
const MAUVE: Rgb = hex(0x70_4C5E);

/// One picture of the sheet, with its own corner as the origin.
struct Part<'a> {
    picture: &'a mut Picture,
    slice: Slice,
}

impl Part<'_> {
    fn size(&self) -> (i32, i32) {
        (self.slice.w.into(), self.slice.h.into())
    }

    fn set(&mut self, x: i32, y: i32, color: Rgba) {
        let (w, h) = self.size();
        assert!((0..w).contains(&x) && (0..h).contains(&y), "{x}, {y}");
        let top = self.slice.y - art::WIDGETS.top;
        self.picture
            .set(i32::from(self.slice.x) + x, i32::from(top) + y, color);
    }

    /// `w` by `h` pixels from (`x`, `y`).
    fn fill(&mut self, [x, y, w, h]: [i32; 4], color: Rgb) {
        for y in y..y + h {
            for x in x..x + w {
                self.set(x, y, opaque(color));
            }
        }
    }

    /// Fills everything, with a line around it whose corners are cut off.
    fn plate(&mut self, line: Rgb, face: Rgb) {
        let (w, h) = self.size();
        self.fill([0, 0, w, h], line);
        self.fill([1, 1, w - 2, h - 2], face);
        for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
            self.set(x, y, [0; 4]);
        }
    }

    /// A slab that light falls on from above: `lit` on its upper edge, and thick below.
    fn slab(&mut self, line: Rgb, lit: Rgb, face: Rgb, side: Rgb) {
        let (w, h) = self.size();
        self.plate(line, face);
        self.fill([1, 1, w - 2, 1], lit);
        self.fill([1, h - 3, w - 2, 2], side);
    }

    /// A hollow: its upper edge throws a shadow, and light falls on the lower one.
    fn hollow(&mut self, line: Rgb, face: Rgb) {
        let (w, h) = self.size();
        self.plate(line, face);
        self.fill([1, 1, w - 2, 1], mix(face, OUTLINE, 60));
        self.fill([1, h - 2, w - 2, 1], mix(face, SLATE, 45));
    }
}

fn widgets() -> Picture {
    let mut picture = Picture::new(art::WIDGETS);
    let mut part = |slice: Slice, paint: &dyn Fn(&mut Part<'_>)| {
        paint(&mut Part {
            picture: &mut picture,
            slice,
        });
    };

    part(art::PANEL, &panel);
    part(art::FOCUS, &focus);
    part(art::TOOLTIP, &|part| {
        part.plate(SANDSTONE, OUTLINE);
        let (w, h) = part.size();
        part.fill([2, h - 2, w - 4, 1], mix(OUTLINE, RUST, 60));
    });
    part(art::FILL, &|part| {
        let (w, h) = part.size();
        part.fill([0, 0, w, h], [255; 3]);
    });

    let dark = |t| mix(SLATE, OUTLINE, t);
    let light = |t| mix(SLATE, PALE, t);
    part(art::BUTTON, &|part| {
        part.slab(OUTLINE, light(35), SLATE, dark(40));
    });
    part(art::BUTTON_FOCUSED, &|part| {
        // No lighter than the others, or what is written on it could not be read.
        let lit = mix(MAUVE, PALE, 55);
        part.slab(OUTLINE, lit, MAUVE, mix(MAUVE, OUTLINE, 40));
    });
    part(art::BUTTON_HELD, &|part| {
        let (w, h) = part.size();
        part.plate(OUTLINE, dark(25));
        part.fill([1, 1, w - 2, 2], dark(55));
        part.fill([1, h - 2, w - 2, 1], light(10));
    });
    part(art::BUTTON_DISABLED, &|part| {
        part.slab(OUTLINE, dark(42), dark(52), dark(66));
    });

    part(art::INSET, &|part| part.hollow(OUTLINE, PIT));
    part(art::INSET_ACTIVE, &|part| {
        part.hollow(AMBER, mix(PIT, RUST, 18));
    });
    part(art::SLOT, &|part| part.hollow(OUTLINE, dark(58)));
    part(art::SLOT_SELECTED, &|part| {
        let (w, h) = part.size();
        part.plate(PALE, dark(35));
        part.fill([1, 1, w - 2, 1], PALE);
        part.fill([1, h - 2, w - 2, 1], PALE);
        part.fill([1, 1, 1, h - 2], PALE);
        part.fill([w - 2, 1, 1, h - 2], PALE);
    });

    part(art::KNOB, &|part| {
        part.slab(OUTLINE, PALE, light(55), light(10));
    });
    part(art::KNOB_FOCUSED, &|part| {
        part.slab(OUTLINE, mix(AMBER, PALE, 60), AMBER, RUST);
    });
    part(art::SWITCH_OFF, &|part| {
        part.hollow(OUTLINE, PIT);
        switch(part, 1, [light(45), light(10), dark(35)]);
    });
    part(art::SWITCH_ON, &|part| {
        part.hollow(OUTLINE, MOSS);
        // A stroke where there is nothing when it is off, so that colour is not all.
        part.fill([6, 4, 2, 4], mix(MOSS, PALE, 75));
        switch(part, 12, [PALE, light(75), light(20)]);
    });
    part(art::THUMB, &|part| {
        part.slab(OUTLINE, light(45), light(20), dark(20));
    });
    part(art::TRACK, &|part| part.plate(PIT, OUTLINE));
    picture
}

/// Rock with its layers showing at the top.
fn panel(part: &mut Part<'_>) {
    let (w, h) = part.size();
    part.plate(OUTLINE, DEEP);
    part.fill([1, 1, 1, h - 2], mix(DEEP, SLATE, 45));
    part.fill([w - 2, 1, 1, h - 2], mix(DEEP, SLATE, 45));
    for (y, layer) in [SANDSTONE, RUST, MAUVE].into_iter().enumerate() {
        part.fill([1, 1 + y as i32, w - 2, 1], layer);
    }
    part.fill([2, 4, w - 4, 1], mix(DEEP, OUTLINE, 50));
    part.fill([1, h - 2, w - 2, 1], mix(DEEP, OUTLINE, 60));
}

/// A bright line with a dark one inside it, so that it shows on everything, and thick corners.
fn focus(part: &mut Part<'_>) {
    let (w, h) = part.size();
    for y in 0..h {
        for x in 0..w {
            let edge = x.min(y).min(w - 1 - x).min(h - 1 - y);
            // How far from the nearest corner, along the longer way.
            let along = x.min(w - 1 - x).max(y.min(h - 1 - y));
            let color = match edge {
                0 if along == 0 => continue,
                0 => AMBER,
                1 if along < 6 => AMBER,
                1 => OUTLINE,
                _ => continue,
            };
            part.set(x, y, opaque(color));
        }
    }
}

/// The slab of a switch, eleven pixels wide, from `x` on.
fn switch(part: &mut Part<'_>, x: i32, [lit, face, side]: [Rgb; 3]) {
    let (_, h) = part.size();
    part.fill([x - 1, 0, 13, h], OUTLINE);
    part.fill([x, 1, 11, h - 2], face);
    part.fill([x, 1, 11, 1], lit);
    part.fill([x, h - 3, 11, 2], side);
    let corners = if x == 1 { 0 } else { 23 };
    for y in [0, h - 1] {
        part.set(corners, y, [0; 4]);
    }
}
