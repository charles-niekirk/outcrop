//! The contact sheet: every texture as painted and tiled 3×3 as the game would tint it, at eight
//! times its size, then every whole block as a cube.

use anyhow::{Context as _, Result};
use outcrop_content::{Content, RenderLayer, Shape, StateProps, Tint};
use outcrop_types::{BlockState, Direction};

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
const CUBE: u32 = 128;
const CUBES_PER_ROW: u32 = 12;

const BACKGROUND: Rgb = hex(0x26_2329);
const CHECKS: [Rgb; 2] = [hex(0x4A_4750), hex(0x67_646C)];
const TEXT: Rgb = hex(0xEA_E4D8);
const DIM_TEXT: Rgb = hex(0x9C_968E);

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

pub fn draw(content: &Content, textures: &[(&str, Canvas)]) -> Result<Image> {
    let blocks: Vec<&StateProps> = (1..content.blocks.len())
        .map(|state| BlockState(state as u16))
        .filter(|&state| content.blocks.default_state(content.blocks.block_of(state)) == state)
        .map(|state| content.blocks.props(state))
        // The other shapes show nothing here that the textures do not.
        .filter(|props| matches!(props.shape, Shape::Cube | Shape::Fluid))
        .collect();

    let width = 2 * MARGIN + COLUMNS * CELL_WIDTH + (COLUMNS - 1) * MARGIN;
    let rows = (textures.len() as u32).div_ceil(COLUMNS);
    let cube_rows = (blocks.len() as u32).div_ceil(CUBES_PER_ROW);
    let row_height = LABEL + TILED + MARGIN;
    let cube_height = LABEL + CUBE + MARGIN;
    let height = 2 * MARGIN + rows * row_height + LABEL + cube_rows * cube_height;
    let mut image = Image::new(width, height);

    for (i, (name, canvas)) in textures.iter().enumerate() {
        let x = MARGIN + i as u32 % COLUMNS * (CELL_WIDTH + MARGIN);
        let y = MARGIN + i as u32 / COLUMNS * row_height;
        let index = content
            .textures()
            .iter()
            .position(|t| t == name)
            .with_context(|| format!("no block uses the painted texture {name}"))?;
        let look = look_of(content, index);
        image.text(x, y, name, TEXT);
        let note = match look.layer {
            RenderLayer::Opaque if look.tint == Tint::None => "opaque",
            RenderLayer::Opaque => "tint mask",
            RenderLayer::Cutout => "cutout",
            RenderLayer::Translucent => "translucent",
        };
        image.text(x + Image::text_width(name) + GAP, y, note, DIM_TEXT);

        // As painted. An opaque texture's alpha says nothing about what is seen, so it is not
        // shown as transparency here.
        image.face(x, y + LABEL, |u, v, behind| {
            let [r, g, b, a] = canvas.get(u, v);
            match look.layer {
                RenderLayer::Opaque => [r, g, b],
                _ => blend(behind, [r, g, b], a),
            }
        });
        for tile in 0..9 {
            let (tx, ty) = (tile % 3 * FACE, tile / 3 * FACE);
            image.face(x + FACE + GAP + tx, y + LABEL + ty, |u, v, behind| {
                look.shade(canvas.get(u, v), behind)
            });
        }
    }

    let top = MARGIN + rows * row_height;
    image.text(MARGIN, top, "blocks", TEXT);
    for (i, props) in blocks.iter().enumerate() {
        let x = MARGIN + i as u32 % CUBES_PER_ROW * (CUBE + MARGIN);
        let y = top + LABEL + i as u32 / CUBES_PER_ROW * cube_height;
        let name = content
            .blocks
            .name(content.blocks.default_state(props.block));
        let name = name.split('[').next().unwrap_or_default();
        image.text(x, y, name, DIM_TEXT);
        image.cube(x, y + LABEL, props, textures, content);
    }
    Ok(image)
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
        for y in 0..FACE {
            for x in 0..FACE {
                let behind = CHECKS[((x / 16 + y / 16) % 2) as usize];
                let color = color((x / ZOOM) as i32, (y / ZOOM) as i32, behind);
                self.set(left + x, top + y, color);
            }
        }
    }

    /// A block seen from above and to the south-east: its top, south and east faces.
    fn cube(
        &mut self,
        left: u32,
        top: u32,
        props: &StateProps,
        textures: &[(&str, Canvas)],
        content: &Content,
    ) {
        let look = Look {
            layer: props.render,
            tint: props.tint,
        };
        let face = |direction: Direction| {
            let name = &content.textures()[props.textures[direction.index()].index()];
            textures.iter().find(|(n, _)| n == name).map(|(_, c)| c)
        };
        // Up, south and east, with the light each gets in hundredths.
        let faces = [
            (face(Direction::Up), 100),
            (face(Direction::South), 82),
            (face(Direction::East), 64),
        ];
        for y in 0..CUBE as i32 {
            for x in 0..CUBE as i32 {
                // Twice the position of the pixel's centre, to stay in integers.
                let (px, py) = (2 * x + 1, 2 * y + 1);
                let candidates = [
                    (2 * py + px - 128, 2 * py - px + 128),
                    (2 * px, 2 * py - px - 128),
                    (2 * (px - 128), 2 * py + px - 384),
                ];
                for ((u, v), (canvas, light)) in candidates.into_iter().zip(faces) {
                    let (u, v) = (u.div_euclid(16), v.div_euclid(16));
                    let Some(canvas) = canvas else { continue };
                    if (0..SIZE).contains(&u) && (0..SIZE).contains(&v) {
                        let (x, y) = (left + x as u32, top + y as u32);
                        let texel = canvas.get(u, v);
                        let color = look.shade(texel, BACKGROUND);
                        self.set(x, y, mix(hex(0), color, light));
                        break;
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
