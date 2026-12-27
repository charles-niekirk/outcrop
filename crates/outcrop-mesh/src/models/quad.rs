use outcrop_content::TextureId;
use outcrop_types::Direction;
use outcrop_world::Light;

use crate::{Quad, layout};

/// The bits of a [`ModelQuad`](super::ModelQuad), which the shader `model.wgsl` mirrors.
///
/// Words `2 * k` and `2 * k + 1` describe corner `k`, and word 8 the whole quad:
///
/// | Word | Bits | Field |
/// | --- | --- | --- |
/// | even | 0..10, 10..20, 20..30 | `x`, `y`, `z` in the section, in sixteenths of a block, 0 to 512 |
/// | even | 30..32 | ambient occlusion: 0 darkest, 3 open |
/// | odd | 0..10, 10..20 | texture coordinates in pixels, 0 to 512. Of a fluid: its depth, then zero |
/// | odd | 20..28 | light: block in bits 0..4, sky in 4..8 |
/// | odd | 28..32 | zero |
/// | 8 | 0..12 | texture layer |
/// | 8 | 12..20 | tint, as in a [`Quad`](crate::Quad) |
/// | 8 | 20..23 | the side it is shaded as, numbered as `Direction`, or [`NO_SIDE`] |
/// | 8 | 23 | cutout: alpha says where there is something, and otherwise what takes the tint |
/// | 8 | 24 | seen from both sides |
/// | 8 | 25 | fluid |
/// | 8 | 26..32 | zero |
///
/// Corners run counter-clockwise when seen from outside, and the triangles are those of
/// [`INDICES`](crate::layout::INDICES), without a flip: where the other diagonal looks better,
/// the corners start at another one.
///
/// **Fluids** take their texture coordinates from their position, as cubes do. In place of `u`
/// they have how deep the fluid is below that corner, in sixteenths of a block, at most
/// [`DEEPEST`].
///
/// **Stride.** Three times that of a [`Quad`](crate::Quad), so that both fit in one buffer.
pub mod model_layout {
    pub const WORDS: usize = 9;
    /// How many [`Quad`](crate::Quad)s take the same space.
    pub const QUADS: usize = WORDS * 4 / crate::layout::STRIDE;

    /// Of `x`, `y`, `z`, `u` and `v`.
    pub const PLACE_BITS: u32 = 10;
    pub const MODEL_AO_SHIFT: u32 = 30;
    pub const MODEL_LIGHT_SHIFT: u32 = 20;
    pub const MODEL_SIDE_SHIFT: u32 = 20;
    pub const MODEL_TINT_SHIFT: u32 = 12;
    pub const CUTOUT_SHIFT: u32 = 23;
    pub const DOUBLE_SHIFT: u32 = 24;
    pub const FLUID_SHIFT: u32 = 25;

    /// The side of what is shaded the same from everywhere.
    pub const NO_SIDE: u32 = 6;
    /// The most depth a corner of a fluid can have: 15 blocks.
    pub const DEEPEST: u16 = 15 * 16;
}

use model_layout::*;

const _: () = assert!(QUADS * layout::STRIDE == WORDS * 4);

/// Four corners anywhere on the grid of sixteenths of a block, in 36 bytes. For all that is not
/// made of whole block faces, and for all that is blended. [`model_layout`] describes the bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(transparent)]
pub struct ModelQuad(pub [u32; WORDS]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelCorner {
    /// In sixteenths of a block from the corner of the section, 0 to 512.
    pub at: [u16; 3],
    /// In pixels of the texture, 0 to 512. Of a fluid: depth and zero.
    pub uv: [u16; 2],
    /// From 0 (darkest) to 3 (open).
    pub ao: u8,
    pub light: Light,
}

/// The contents of a [`ModelQuad`], unpacked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelFields {
    pub corners: [ModelCorner; 4],
    pub texture: TextureId,
    pub tint: u8,
    pub side: Option<Direction>,
    pub cutout: bool,
    pub double_sided: bool,
    pub fluid: bool,
}

const fn field(word: u32, shift: u32, bits: u32) -> u32 {
    (word >> shift) & ((1 << bits) - 1)
}

impl ModelQuad {
    /// Values too large for their field lose their upper bits. The corners are turned so that the
    /// diagonal joins the brighter pair, for the same reason as in [`Quad`].
    pub fn new(fields: &ModelFields) -> Self {
        let corners = &fields.corners;
        let brightness = |k: usize| {
            let ModelCorner { ao, light, .. } = corners[k];
            (u32::from(ao), u32::from(light.sky() + light.block()))
        };
        let pair = |a, b| {
            let (a, b) = (brightness(a), brightness(b));
            (a.0 + b.0, a.1 + b.1)
        };
        let turn = usize::from(pair(0, 2) < pair(1, 3));

        let mut words = [0; WORDS];
        let place = |value: u16, i: u32| field(value.into(), 0, PLACE_BITS) << (i * PLACE_BITS);
        for k in 0..4 {
            let ModelCorner { at, uv, ao, light } = corners[(k + turn) & 3];
            words[2 * k] = place(at[0], 0)
                | place(at[1], 1)
                | place(at[2], 2)
                | u32::from(ao) << MODEL_AO_SHIFT;
            words[2 * k + 1] =
                place(uv[0], 0) | place(uv[1], 1) | u32::from(light.0) << MODEL_LIGHT_SHIFT;
        }
        words[8] = field(fields.texture.0.into(), 0, layout::TEXTURE_BITS)
            | u32::from(fields.tint) << MODEL_TINT_SHIFT
            | fields.side.map_or(NO_SIDE, |side| side as u32) << MODEL_SIDE_SHIFT
            | u32::from(fields.cutout) << CUTOUT_SHIFT
            | u32::from(fields.double_sided) << DOUBLE_SHIFT
            | u32::from(fields.fluid) << FLUID_SHIFT;
        Self(words)
    }

    /// The corners come in the order they are stored in, which need not be that given to
    /// [`Self::new`].
    pub fn fields(self) -> ModelFields {
        let word = self.0[8];
        let flag = |shift| field(word, shift, 1) == 1;
        ModelFields {
            corners: std::array::from_fn(|k| {
                let (place, rest) = (self.0[2 * k], self.0[2 * k + 1]);
                let part = |word, i| field(word, i * PLACE_BITS, PLACE_BITS) as u16;
                ModelCorner {
                    at: [part(place, 0), part(place, 1), part(place, 2)],
                    uv: [part(rest, 0), part(rest, 1)],
                    ao: field(place, MODEL_AO_SHIFT, 2) as u8,
                    light: Light(field(rest, MODEL_LIGHT_SHIFT, 8) as u8),
                }
            }),
            texture: TextureId(field(word, 0, layout::TEXTURE_BITS) as u16),
            tint: field(word, MODEL_TINT_SHIFT, layout::TINT_BITS) as u8,
            side: Direction::from_index(field(word, MODEL_SIDE_SHIFT, 3) as usize),
            cutout: flag(CUTOUT_SHIFT),
            double_sided: flag(DOUBLE_SHIFT),
            fluid: flag(FLUID_SHIFT),
        }
    }

    /// The lowest and the highest coordinates, in sixteenths of a block.
    pub fn bounds(&self) -> [[u16; 3]; 2] {
        let mut bounds = [[u16::MAX; 3], [0; 3]];
        for k in 0..4 {
            for axis in 0..3 {
                let at = field(self.0[2 * k], axis as u32 * PLACE_BITS, PLACE_BITS) as u16;
                bounds[0][axis] = bounds[0][axis].min(at);
                bounds[1][axis] = bounds[1][axis].max(at);
            }
        }
        bounds
    }

    /// The same rectangle in this format, for passes that take no other. `None` for bits that are
    /// no [`Quad`] of ours.
    pub fn from_quad(quad: Quad) -> Option<Self> {
        let fields = quad.fields()?;
        let [u, v] = layout::AXES[fields.face.index()].map(|axis| axis as usize);
        let first = fields.block.map(|c| 16 * c as u16);
        let corners = std::array::from_fn(|k| {
            let [du, dv] = layout::CORNERS[k];
            let mut at = first;
            at[u] += (16 * du * fields.width) as u16;
            at[v] += (16 * dv * fields.height) as u16;
            if fields.face.is_positive() {
                at[fields.face.axis() as usize] += 16;
            }
            ModelCorner {
                at,
                uv: upright(fields.face, at),
                ao: fields.ao[k],
                light: fields.light[k],
            }
        });
        Some(Self::new(&ModelFields {
            corners,
            texture: fields.texture,
            tint: fields.tint,
            side: Some(fields.face),
            cutout: false,
            double_sided: false,
            fluid: false,
        }))
    }
}

/// The texture coordinates of a point on a side, which are those of the whole blocks around it:
/// see [`layout::TEXTURE_AXES`]. Where they would be negative they start at the far end of the
/// section, which is the same as textures repeat.
pub(super) fn upright(side: Direction, at: [u16; 3]) -> [u16; 2] {
    layout::TEXTURE_AXES[side.index()].map(|axis| {
        let along: i32 = (axis.iter().zip(at)).map(|(a, p)| a * i32::from(p)).sum();
        let negative = axis.iter().sum::<i32>() < 0;
        // Fits: from 0 to 512 either way.
        (along + if negative { 512 } else { 0 }) as u16
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QuadFields;
    use proptest::prelude::*;

    fn corner() -> impl Strategy<Value = ModelCorner> {
        let at = prop::array::uniform3(0_u16..=512);
        let uv = prop::array::uniform2(0_u16..=512);
        (at, uv, 0_u8..4, any::<u8>()).prop_map(|(at, uv, ao, light)| ModelCorner {
            at,
            uv,
            ao,
            light: Light(light),
        })
    }

    /// Written out by hand, because the shader is too.
    #[test]
    fn bits_are_where_the_shader_expects_them() {
        let corner = |k: u16| ModelCorner {
            at: [k, 16 + k, 512],
            uv: [7 * k, 100 + k],
            ao: 3,
            light: Light::new(10, 5),
        };
        let quad = ModelQuad::new(&ModelFields {
            corners: [0, 1, 2, 3].map(corner),
            texture: TextureId(0xABC),
            tint: 0x5D,
            side: Some(Direction::East),
            cutout: true,
            double_sided: false,
            fluid: true,
        });
        assert_eq!(quad.0[2], 1 | 17 << 10 | 512 << 20 | 3 << 30);
        assert_eq!(quad.0[3], 7 | 101 << 10 | 0xA5 << 20);
        assert_eq!(quad.0[8], 0xABC | 0x5D << 12 | 5 << 20 | 1 << 23 | 1 << 25);
        assert_eq!(size_of::<ModelQuad>(), 36);
        assert_eq!(QUADS, 3);
    }

    #[test]
    fn a_cube_face_keeps_its_place_and_its_looks() {
        let quad = Quad::new(&QuadFields {
            face: Direction::East,
            block: [1, 2, 3],
            width: 4,
            height: 5,
            texture: TextureId(9),
            tint: 2,
            ao: [3, 3, 3, 1],
            light: [Light::new(1, 2); 4],
        });
        let model = ModelQuad::from_quad(quad).unwrap().fields();
        assert_eq!(model.side, Some(Direction::East));
        let dark = model.corners.iter().find(|c| c.ao == 1).unwrap();
        // Width runs along y and height along z. The last corner is the one with only height.
        assert_eq!(dark.at, [32, 32, 16 * 8]);
        // To the right is north, and down is down.
        assert_eq!(dark.uv, [512 - 128, 512 - 32]);
    }

    proptest! {
        #[test]
        fn fields_survive_packing(
            corners in prop::array::uniform4(corner()),
            texture in 0_u16..4096,
            tint: u8,
            side in 0_usize..7,
            [cutout, double_sided, fluid]: [bool; 3],
        ) {
            let fields = ModelFields {
                corners,
                texture: TextureId(texture),
                tint,
                side: Direction::from_index(side),
                cutout,
                double_sided,
                fluid,
            };
            let quad = ModelQuad::new(&fields);
            let mut got = quad.fields();
            // Turned by one corner or not at all.
            if got.corners != corners {
                got.corners.rotate_right(1);
            }
            prop_assert_eq!(got, fields);
            prop_assert_eq!(quad.0[8] >> 26, 0);
            let [low, high] = quad.bounds();
            for axis in 0..3 {
                let along = corners.map(|c| c.at[axis]);
                prop_assert_eq!(low[axis], along.into_iter().min().unwrap());
                prop_assert_eq!(high[axis], along.into_iter().max().unwrap());
            }
        }
    }
}
