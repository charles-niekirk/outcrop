//! The contact sheet, grouped by family: the blocks of each file in `data/blocks`, as cubes or in
//! their shapes, and under them every texture that they are the first to use, as painted and tiled
//! 3×3 as the game would tint it, at eight times its size. Animated textures show their frames.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use outcrop_content::{Content, Property, RenderLayer, Shape, StateProps, Tint};
use outcrop_types::{BlockState, Direction};
use ron::value::RawValue;

use super::Texture;
use super::canvas::{Canvas, Rgba, SIZE};
use super::font;
use super::palette::{Rgb, hex, mix};

const ZOOM: u32 = 8;
const FACE: u32 = SIZE as u32 * ZOOM;
const TILED: u32 = 3 * FACE;
const GAP: u32 = 16;
const MARGIN: u32 = 32;
const TEXT_SCALE: u32 = 2;
const LABEL: u32 = TEXT_SCALE * font::HEIGHT + 10;
const COLUMNS: u32 = 4;
const CELL_WIDTH: u32 = FACE + GAP + TILED;
const WIDTH: u32 = 2 * MARGIN + COLUMNS * CELL_WIDTH + (COLUMNS - 1) * MARGIN;
const CUBE: u32 = 128;
const CUBE_CELL: u32 = CUBE + 2 * MARGIN;
const CUBES_PER_ROW: u32 = (WIDTH - MARGIN) / CUBE_CELL;
/// A frame of an animation, at half the size of the other pictures.
const FRAME: u32 = FACE / 2;
const FRAMES_PER_ROW: u32 = (WIDTH - MARGIN) / (FRAME + GAP);

const BACKGROUND: Rgb = hex(0x26_2329);
const CHECKS: [Rgb; 2] = [hex(0x4A_4750), hex(0x67_646C)];
const TEXT: Rgb = hex(0xEA_E4D8);
const DIM_TEXT: Rgb = hex(0x9C_968E);

/// The blocks of one file of the pack.
pub struct Family {
    name: String,
    blocks: Vec<String>,
}

/// One family for each file in `data/blocks`, by the names of the files.
pub fn families(pack: &Path) -> Result<Vec<Family>> {
    let folder = pack.join("data/blocks");
    let mut families = Vec::new();
    for path in super::files(&folder)? {
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        // Only the names matter here; the content has read the rest.
        let entries: BTreeMap<String, Box<RawValue>> =
            ron::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        families.push(Family {
            name: path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            blocks: entries.into_keys().collect(),
        });
    }
    Ok(families)
}

/// A stand-in for the colours the renderer will tint with.
fn tint_color(tint: Tint) -> Option<Rgb> {
    match tint {
        Tint::None => None,
        Tint::Grass => Some(hex(0x8E_B557)),
        Tint::Foliage => Some(hex(0x6C_9C46)),
        Tint::Water => Some(hex(0x4A_7FC4)),
        Tint::Lava => Some(hex(0xFF_7A24)),
    }
}

/// How a texture is drawn on the block that uses it.
#[derive(Clone, Copy)]
struct Look {
    layer: RenderLayer,
    tint: Tint,
}

impl Look {
    /// The colour of a texel over `behind`, following the rules of the renderer.
    fn shade(self, [r, g, b, a]: Rgba, behind: Rgb) -> Rgb {
        let color = [r, g, b];
        let tinted = tint_color(self.tint).map(|tint| multiply(color, tint));
        match self.layer {
            // Alpha is the tint mask.
            RenderLayer::Opaque => tinted.map_or(color, |tinted| blend(color, tinted, a)),
            RenderLayer::Cutout if a < 128 => behind,
            RenderLayer::Cutout => tinted.unwrap_or(color),
            RenderLayer::Translucent => blend(behind, tinted.unwrap_or(color), a),
        }
    }
}

fn multiply(a: Rgb, b: Rgb) -> Rgb {
    std::array::from_fn(|i| ((u32::from(a[i]) * u32::from(b[i]) + 127) / 255) as u8)
}

fn blend(under: Rgb, over: Rgb, alpha: u8) -> Rgb {
    mix(under, over, (u32::from(alpha) * 100 + 127) / 255)
}

/// How the content uses a texture. A tinted block wins over an untinted one, so that a shared
/// texture shows what its alpha does.
fn look_of(content: &Content, texture: usize) -> Look {
    let mut look = None;
    for state in 1..content.blocks.len() {
        // Fits: states are numbered in `u16`.
        let props = content.blocks.props(BlockState(state as u16));
        if props.textures.iter().any(|id| id.index() == texture)
            && look.is_none_or(|l: Look| l.tint == Tint::None)
        {
            look = Some(Look {
                layer: props.render,
                tint: props.tint,
            });
        }
    }
    look.unwrap_or(Look {
        layer: RenderLayer::Opaque,
        tint: Tint::None,
    })
}

/// The states of a block that the sheet shows: the default one, turned so that a front faces the
/// viewer, and then as it is when it burns.
fn shown(content: &Content, name: &str) -> Result<Vec<BlockState>> {
    let blocks = &content.blocks;
    let mut state = blocks
        .state(name)
        .with_context(|| format!("no block is called {name}"))?;
    if blocks.props(state).shape == Shape::Cube {
        state = blocks
            .with(state, Property::Facing, "south")
            .unwrap_or(state);
    }
    let lit = blocks.with(state, Property::Lit, "true");
    Ok([Some(state), lit].into_iter().flatten().collect())
}

/// What a section of the sheet shows.
struct Section<'a> {
    name: &'a str,
    states: Vec<BlockState>,
    /// The textures that no earlier family uses.
    textures: Vec<&'a Texture>,
}

impl Section<'_> {
    fn height(&self) -> u32 {
        let cube_rows = (self.states.len() as u32).div_ceil(CUBES_PER_ROW);
        let textures = (self.textures.len() as u32).div_ceil(COLUMNS);
        let frames: u32 = (self.textures.iter().filter(|t| t.frames.len() > 1))
            .map(|t| (t.frames.len() as u32).div_ceil(FRAMES_PER_ROW))
            .sum();
        LABEL * 2
            + cube_rows * (LABEL + CUBE + MARGIN)
            + textures * (LABEL + TILED + MARGIN)
            + frames * (FRAME + GAP)
            + MARGIN
    }
}

fn texture<'a>(textures: &'a [Texture], name: &str) -> Result<&'a Texture> {
    (textures.iter().find(|t| t.name == name)).with_context(|| format!("nothing paints {name}"))
}

fn sections<'a>(
    content: &Content,
    textures: &'a [Texture],
    families: &'a [Family],
) -> Result<Vec<Section<'a>>> {
    let mut seen = vec![false; content.textures().len()];
    let mut sections = Vec::new();
    for family in families {
        let mut states = Vec::new();
        let mut new = Vec::new();
        for name in &family.blocks {
            for state in shown(content, name)? {
                states.push(state);
                let props = content.blocks.props(state);
                if props.shape == Shape::None {
                    continue;
                }
                // Up and the sides, which is where a block is told by its texture.
                for face in [
                    Direction::Up,
                    Direction::North,
                    Direction::South,
                    Direction::East,
                    Direction::West,
                    Direction::Down,
                ] {
                    let id = props.textures[face.index()];
                    if !std::mem::replace(&mut seen[id.index()], true) {
                        new.push(texture(textures, &content.textures()[id.index()])?);
                    }
                }
            }
        }
        sections.push(Section {
            name: &family.name,
            states,
            textures: new,
        });
    }
    if let Some((name, _)) = content
        .textures()
        .iter()
        .zip(&seen)
        .find(|(_, seen)| !**seen)
    {
        bail!("no block shows {name}");
    }
    Ok(sections)
}

pub fn draw(content: &Content, textures: &[Texture], families: &[Family]) -> Result<Image> {
    let listed: usize = families.iter().map(|family| family.blocks.len()).sum();
    // Every block but air.
    let defined = (1..content.blocks.len())
        .map(|state| BlockState(state as u16))
        .filter(|&state| content.blocks.default_state(content.blocks.block_of(state)) == state)
        .count();
    if listed != defined {
        bail!("the families hold {listed} blocks, the content {defined}");
    }
    let sections = sections(content, textures, families)?;
    let height = MARGIN + sections.iter().map(Section::height).sum::<u32>();
    let mut image = Image::new(WIDTH, height);
    let mut top = MARGIN;
    for section in &sections {
        image.text(MARGIN, top, section.name, TEXT);
        for x in MARGIN..WIDTH - MARGIN {
            image.set(x, top + LABEL, CHECKS[0]);
        }
        let mut y = top + LABEL * 2;
        for (i, &state) in (0..).zip(&section.states) {
            let x = MARGIN + i % CUBES_PER_ROW * CUBE_CELL;
            let y = y + i / CUBES_PER_ROW * (LABEL + CUBE + MARGIN);
            let name = content.blocks.name(state);
            let lit = if name.contains("lit=true") {
                " lit"
            } else {
                ""
            };
            let name = name.split('[').next().unwrap_or_default();
            image.text(x, y, &format!("{name}{lit}"), DIM_TEXT);
            image.block(x, y + LABEL, content.blocks.props(state), textures, content);
        }
        y += (section.states.len() as u32).div_ceil(CUBES_PER_ROW) * (LABEL + CUBE + MARGIN);
        for (i, texture) in (0..).zip(&section.textures) {
            let x = MARGIN + i % COLUMNS * (CELL_WIDTH + MARGIN);
            let y = y + i / COLUMNS * (LABEL + TILED + MARGIN);
            image.texture(x, y, content, texture)?;
        }
        y += (section.textures.len() as u32).div_ceil(COLUMNS) * (LABEL + TILED + MARGIN);
        for texture in section.textures.iter().filter(|t| t.frames.len() > 1) {
            let look = look_of(content, texture_index(content, texture.name)?);
            for (i, frame) in (0..).zip(&texture.frames) {
                let x = MARGIN + i % FRAMES_PER_ROW * (FRAME + GAP);
                let y = y + i / FRAMES_PER_ROW * (FRAME + GAP);
                image.zoomed(x, y, ZOOM / 2, |u, v, behind| {
                    look.shade(frame.get(u, v), behind)
                });
            }
            y += (texture.frames.len() as u32).div_ceil(FRAMES_PER_ROW) * (FRAME + GAP);
        }
        top += section.height();
    }
    Ok(image)
}

fn texture_index(content: &Content, name: &str) -> Result<usize> {
    (content.textures().iter())
        .position(|t| t == name)
        .with_context(|| format!("no block uses the painted texture {name}"))
}

pub struct Image {
    width: u32,
    height: u32,
    pixels: Vec<Rgb>,
}

impl Image {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![BACKGROUND; (width * height) as usize],
        }
    }

    fn set(&mut self, x: u32, y: u32, color: Rgb) {
        if x < self.width && y < self.height {
            self.pixels[(y * self.width + x) as usize] = color;
        }
    }

    /// One texture's worth of pixels at eight times the size, over a checkerboard.
    fn face(&mut self, left: u32, top: u32, color: impl Fn(i32, i32, Rgb) -> Rgb) {
        self.zoomed(left, top, ZOOM, color);
    }

    fn zoomed(&mut self, left: u32, top: u32, zoom: u32, color: impl Fn(i32, i32, Rgb) -> Rgb) {
        let size = SIZE as u32 * zoom;
        for y in 0..size {
            for x in 0..size {
                let behind = CHECKS[((x / 16 + y / 16) % 2) as usize];
                let color = color((x / zoom) as i32, (y / zoom) as i32, behind);
                self.set(left + x, top + y, color);
            }
        }
    }

    /// The painted texture and, beside it, 3×3 of it.
    fn texture(&mut self, x: u32, y: u32, content: &Content, texture: &Texture) -> Result<()> {
        let look = look_of(content, texture_index(content, texture.name)?);
        let note = match look.layer {
            RenderLayer::Opaque if look.tint == Tint::None => "opaque",
            RenderLayer::Opaque => "tint mask",
            RenderLayer::Cutout => "cutout",
            RenderLayer::Translucent => "translucent",
        };
        let note = match texture.frames.len() {
            1 => note.to_owned(),
            frames => format!("{note}, {frames} frames"),
        };
        self.text(x, y, texture.name, TEXT);
        self.text(
            x + Image::text_width(texture.name) + GAP,
            y,
            &note,
            DIM_TEXT,
        );
        let canvas = &texture.frames[0];
        // As painted. An opaque texture's alpha says nothing about what is seen, so it is not
        // shown as transparency here.
        self.face(x, y + LABEL, |u, v, behind| {
            let [r, g, b, a] = canvas.get(u, v);
            match look.layer {
                RenderLayer::Opaque => [r, g, b],
                _ => blend(behind, [r, g, b], a),
            }
        });
        for tile in 0..9 {
            let (tx, ty) = (tile % 3 * FACE, tile / 3 * FACE);
            self.face(x + FACE + GAP + tx, y + LABEL + ty, |u, v, behind| {
                look.shade(canvas.get(u, v), behind)
            });
        }
        Ok(())
    }

    /// A block seen from above and to the south-east, in the parts that it is made of. What is not
    /// made of eighths is shown as its texture.
    fn block(
        &mut self,
        left: u32,
        top: u32,
        props: &StateProps,
        textures: &[Texture],
        content: &Content,
    ) {
        let look = Look {
            layer: props.render,
            tint: props.tint,
        };
        let canvas = |direction: Direction| -> Option<&Canvas> {
            let name = &content.textures()[props.textures[direction.index()].index()];
            let texture = textures.iter().find(|t| t.name == name)?;
            texture.frames.first()
        };
        let octants = match props.shape {
            Shape::Fluid => u8::MAX,
            _ => props.octants(),
        };
        if octants == 0 {
            if let Some(canvas) = canvas(Direction::North) {
                self.face(left, top, |u, v, behind| {
                    look.shade(canvas.get(u, v), behind)
                });
            }
            return;
        }
        // Back to front: what is further towards the viewer covers the rest.
        let mut parts: Vec<[i32; 3]> = (0..8)
            .filter(|i| octants >> i & 1 == 1)
            .map(|i| [i & 1, i >> 2 & 1, i >> 1 & 1])
            .collect();
        parts.sort_by_key(|[x, y, z]| x + y + z);
        // Up, south and east, with the light each gets in hundredths.
        let faces = [
            (canvas(Direction::Up), 100),
            (canvas(Direction::South), 82),
            (canvas(Direction::East), 64),
        ];
        let half = |v: i32, from: i32| (from..from + SIZE / 2).contains(&v);
        for [ox, oy, oz] in parts {
            for y in 0..CUBE as i32 {
                for x in 0..CUBE as i32 {
                    // Twice the position of the pixel's centre, `px` counted from the middle, to
                    // stay in integers.
                    let (px, py) = (2 * x + 1 - CUBE as i32, 2 * y + 1);
                    // The planes of the three faces, in halves of a block.
                    let (h, d, e) = (oy + 1, oz + 1, ox + 1);
                    let above = (
                        (2 * py - 256 + 128 * h + px).div_euclid(16),
                        (2 * py - 256 + 128 * h - px).div_euclid(16),
                    );
                    let south = (
                        (px + 64 * d).div_euclid(8),
                        (2 * py - px - 128 * d).div_euclid(16),
                    );
                    let east = (
                        (px + 128 - 64 * e).div_euclid(8),
                        (2 * py + px - 128 * e).div_euclid(16),
                    );
                    let covered = [
                        half(above.0, 8 * ox) && half(above.1, 8 * oz),
                        half(south.0, 8 * ox) && half(south.1, 8 * (1 - oy)),
                        half(east.0, 8 * (1 - oz)) && half(east.1, 8 * (1 - oy)),
                    ];
                    let hit = [above, south, east]
                        .into_iter()
                        .zip(covered)
                        .zip(faces)
                        .find(|&((_, covered), _)| covered);
                    if let Some((((u, v), _), (Some(canvas), light))) = hit {
                        let color = look.shade(canvas.get(u, v), BACKGROUND);
                        self.set(left + x as u32, top + y as u32, mix(hex(0), color, light));
                    }
                }
            }
        }
    }

    fn text_width(text: &str) -> u32 {
        (font::WIDTH + 1) * TEXT_SCALE * text.chars().count() as u32
    }

    fn text(&mut self, left: u32, top: u32, text: &str, color: Rgb) {
        for (c, i) in text.chars().zip(0..) {
            let glyph = font::glyph(c);
            for y in 0..font::HEIGHT * TEXT_SCALE {
                for x in 0..font::WIDTH * TEXT_SCALE {
                    if glyph[(y / TEXT_SCALE) as usize] >> (font::WIDTH - 1 - x / TEXT_SCALE) & 1
                        == 1
                    {
                        let advance = (font::WIDTH + 1) * TEXT_SCALE * i;
                        self.set(left + advance + x, top + y, color);
                    }
                }
            }
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(self.pixels.as_flattened())?;
        writer.finish()?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both sides of the tint mask, with the colours worked out by hand.
    #[test]
    fn the_tint_mask_tints_where_alpha_is_full_and_nowhere_else() {
        let grass = Look {
            layer: RenderLayer::Opaque,
            tint: Tint::Grass,
        };
        // Grey 200 times (142, 181, 87) / 255.
        let tinted = grass.shade([200, 200, 200, 255], BACKGROUND);
        assert_eq!(tinted, [111, 142, 68]);
        let untinted = grass.shade([124, 85, 58, 0], BACKGROUND);
        assert_eq!(untinted, [124, 85, 58]);
    }
}
