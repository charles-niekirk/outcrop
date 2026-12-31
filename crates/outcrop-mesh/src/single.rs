//! One thing by itself, as it is held or lies on the ground: a block, or a picture of something.

use std::ops::Range;
use std::sync::Arc;

use outcrop_content::{BlockRegistry, RenderLayer, Shape, TextureId};
use outcrop_types::{BlockState, Direction, LocalPos, SectionPos};
use outcrop_world::{Light, LightSection, Section};

use crate::layout::{AXES, CORNERS, TEXTURE_AXES};
use crate::{ModelCorner, ModelFields, ModelQuad, Neighbourhood, Scratch, SectionMesh};

/// Pixels along the side of a picture.
const SIZE: u16 = 16;
/// How thick something flat is, in pixels, and where that begins.
const THICK: u16 = 2;
const BACK: u16 = (SIZE - THICK) / 2;

/// All faces of a block with nothing around it, in full light, in the block's own space: from 0 to
/// 16 on each axis. Its tint is what it has where no biome is known.
///
/// A fluid is a whole cube here, and none of its quads is marked as one. Slow, for doing it once.
pub fn mesh_block(registry: &BlockRegistry, state: BlockState) -> Vec<ModelQuad> {
    let props = registry.props(state);
    match props.shape {
        Shape::None => Vec::new(),
        Shape::Cube | Shape::Fluid => (Direction::ALL.into_iter())
            .map(|side| {
                ModelQuad::new(&ModelFields {
                    corners: side_of_cube(side),
                    texture: props.textures[side.index()],
                    tint: props.tint as u8,
                    side: Some(side),
                    cutout: props.render == RenderLayer::Cutout,
                    double_sided: false,
                    fluid: false,
                })
            })
            .collect(),
        Shape::Slab | Shape::Stairs | Shape::Cross | Shape::Torch => {
            let air = Arc::new(Section::uniform(BlockState::AIR));
            let light = Arc::new(LightSection::uniform(Light::FULL_SKY));
            let mut alone = Section::uniform(BlockState::AIR);
            alone.set(LocalPos::new(0, 0, 0), state);
            let alone = Arc::new(alone);
            let middle = SectionPos::new(0, 0, 0);
            let around = Neighbourhood::gather(middle, |pos| {
                let section = if pos == middle { &alone } else { &air };
                Some((Arc::clone(section), Arc::clone(&light)))
            });
            let mut mesh = SectionMesh::default();
            crate::mesh_section(&around, registry, &mut Scratch::default(), &mut mesh);
            mesh.models.append(&mut mesh.blended);
            mesh.models
        }
    }
}

fn side_of_cube(side: Direction) -> [ModelCorner; 4] {
    let [u, v] = AXES[side.index()].map(|axis| axis as usize);
    CORNERS.map(|[du, dv]| {
        let mut at = [if side.is_positive() { 16 } else { 0 }; 3];
        at[u] = du as u16 * 16;
        at[v] = dv as u16 * 16;
        // What runs backwards through the texture begins at its other end.
        let uv = TEXTURE_AXES[side.index()].map(|axis| {
            let along: i32 = (0..3).map(|i| axis[i] * i32::from(at[i])).sum();
            let back = axis.iter().sum::<i32>() < 0;
            (along + if back { 16 } else { 0 }) as u16
        });
        ModelCorner {
            at,
            uv,
            ao: 3,
            light: Light::FULL_SKY,
        }
    })
}

/// Gives a texture of 16×16 pixels a thickness: its front and back, and a side wherever a pixel has none next to
/// it. Pixels in a row share one.
///
/// `outline` says which pixels there are, row by row from the top, a bit for each from the left. The
/// front looks to the south, and the picture is as thick as two of its pixels.
pub fn mesh_picture(outline: &[u16; 16], texture: TextureId, tint: u8) -> Vec<ModelQuad> {
    let mut quads = Vec::new();
    let has = |x: i32, row: i32| {
        let inside = (0..SIZE as i32).contains(&x) && (0..SIZE as i32).contains(&row);
        inside && outline[row as usize] >> x & 1 == 1
    };
    if outline.iter().all(|&row| row == 0) {
        return quads;
    }
    let mut side =
        |side: Direction, from: [u16; 3], to: [u16; 3], uv: &dyn Fn([u16; 3]) -> [u16; 2]| {
            let [u, v] = AXES[side.index()].map(|axis| axis as usize);
            let corners = CORNERS.map(|[du, dv]| {
                let mut at = if side.is_positive() { to } else { from };
                at[u] = if du == 0 { from[u] } else { to[u] };
                at[v] = if dv == 0 { from[v] } else { to[v] };
                ModelCorner {
                    at,
                    uv: uv(at),
                    ao: 3,
                    light: Light::FULL_SKY,
                }
            });
            quads.push(ModelQuad::new(&ModelFields {
                corners,
                texture,
                tint,
                side: Some(side),
                // The narrow sides have no holes, and must not get any where the texture shrinks.
                cutout: matches!(side, Direction::North | Direction::South),
                double_sided: false,
                fluid: false,
            }));
        };
    let front = BACK + THICK;
    for face in [Direction::North, Direction::South] {
        side(face, [0, 0, BACK], [SIZE, SIZE, front], &|[x, y, _]| {
            [x, SIZE - y]
        });
    }
    for line in 0..SIZE {
        for (face, step) in [(Direction::Up, -1), (Direction::Down, 1)] {
            let row = i32::from(line);
            let open = |x: u16| has(x.into(), row) && !has(x.into(), row + step);
            for run in runs(open) {
                let bottom = SIZE - line - 1;
                let (from, to) = ([run.start, bottom, BACK], [run.end, bottom + 1, front]);
                side(face, from, to, &|[x, _, z]| {
                    [x, line + u16::from(z == front)]
                });
            }
        }
        for (face, step) in [(Direction::West, -1), (Direction::East, 1)] {
            let x = i32::from(line);
            let open = |row: u16| has(x, row.into()) && !has(x + step, row.into());
            for run in runs(open) {
                let from = [line, SIZE - run.end, BACK];
                let to = [line + 1, SIZE - run.start, front];
                side(face, from, to, &|[_, y, z]| {
                    [line + u16::from(z == front), SIZE - y]
                });
            }
        }
    }
    quads
}

/// The stretches of a line in which all are so.
fn runs(is: impl Fn(u16) -> bool) -> impl Iterator<Item = Range<u16>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let start = (at..SIZE).find(|&i| is(i))?;
        at = (start..SIZE).find(|&i| !is(i)).unwrap_or(SIZE);
        Some(start..at)
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use outcrop_content::Content;

    use super::*;

    /// The signed volume of what the quads enclose, in blocks. Wrong as soon as one of them is
    /// missing or faces inwards.
    fn volume(quads: &[ModelQuad]) -> f64 {
        let triangles = quads.iter().flat_map(|quad| {
            let at = (quad.fields().corners).map(|corner| corner.at.map(|c| f64::from(c) / 16.0));
            [[at[0], at[1], at[2]], [at[0], at[2], at[3]]]
        });
        let six = triangles.map(|[a, b, c]| {
            a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
        });
        six.sum::<f64>() / 6.0
    }

    #[test]
    fn a_block_alone_is_closed_and_shows_its_whole_textures() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let blocks = &content.blocks;
        let mesh = |name| mesh_block(blocks, blocks.state(name).unwrap());
        for (name, expected) in [
            ("stone", 1.0),
            ("grass_block", 1.0),
            ("glass", 1.0),
            ("water", 1.0),
            ("cobble_slab", 0.5),
            ("cobble_stairs", 0.75),
        ] {
            let quads = mesh(name);
            assert!((volume(&quads) - expected).abs() < 1e-9, "{name}");
            for quad in &quads {
                assert!(quad.fields().corners.iter().all(|c| c.ao == 3), "{name}");
            }
        }
        for quad in mesh("stone") {
            let mut pixels = quad.fields().corners.map(|corner| corner.uv);
            pixels.sort_unstable();
            assert_eq!(pixels, [[0, 0], [0, 16], [16, 0], [16, 16]]);
        }
        assert!(mesh("air").is_empty() && !mesh("torch").is_empty());
    }

    #[test]
    fn a_picture_with_a_hole_becomes_a_closed_body() {
        // A ring of three by three pixels, and one alone in the lower right corner.
        let mut outline = [0; 16];
        (outline[4], outline[5], outline[6]) = (0b111 << 3, 0b101 << 3, 0b111 << 3);
        outline[15] = 1 << 15;
        let quads = mesh_picture(&outline, TextureId(7), 2);
        // Front and back, four sides each of the ring, of its hole and of the pixel.
        assert_eq!(quads.len(), 2 + 4 * 3);
        // Each narrow side takes its colour from the pixels that it is a side of.
        for quad in quads
            .iter()
            .map(|quad| quad.fields())
            .filter(|quad| !quad.cutout)
        {
            let ends = |i: usize| {
                let uv = quad.corners.map(|corner| corner.uv[i]);
                *uv.iter().min().unwrap()..*uv.iter().max().unwrap()
            };
            for (x, row) in ends(0).flat_map(|x| ends(1).map(move |row| (x, row))) {
                assert!(outline[usize::from(row)] >> x & 1 == 1, "{quad:?}");
            }
        }
        // Every side has another that faces the opposite way.
        let mut facing = [0_i32; 6];
        for quad in &quads {
            let corners = quad.fields().corners;
            let size = |i: usize| {
                let along = corners.map(|corner| i32::from(corner.at[i]));
                (along.iter().max().unwrap() - along.iter().min().unwrap()).max(1)
            };
            facing[quad.fields().side.unwrap().index()] += size(0) * size(1) * size(2);
        }
        for pair in facing.as_chunks::<2>().0 {
            assert!(pair[0] > 0 && pair[0] == pair[1], "{facing:?}");
        }
    }

    #[test]
    fn nothing_makes_nothing() {
        assert!(mesh_picture(&[0; 16], TextureId(0), 0).is_empty());
    }
}
