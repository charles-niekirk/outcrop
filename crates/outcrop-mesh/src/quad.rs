use outcrop_content::{MAX_TEXTURES, TextureId};
use outcrop_types::Direction;
use outcrop_world::Light;

/// The bits of a [`Quad`](super::Quad) and the geometry they stand for. The terrain shader
/// mirrors this module.
///
/// | Word | Bits | Field |
/// | --- | --- | --- |
/// | 0 | 0..5, 5..10, 10..15 | `x`, `y`, `z` of the covered block with the lowest coordinates |
/// | 0 | 15..20 | width - 1, in blocks along the face's `u` axis |
/// | 0 | 20..25 | height - 1, in blocks along the face's `v` axis |
/// | 0 | 25..28 | face, numbered as `Direction` |
/// | 0 | 28..32 | zero |
/// | 1 | 0..12 | texture layer |
/// | 1 | 12..20 | ambient occlusion, 2 bits per corner, corner 0 lowest: 0 darkest, 3 open |
/// | 1 | 20..28 | tint: a number in the palette of `outcrop_content::BiomeTints` |
/// | 1 | 28 | flip: the diagonal joins corners 1 and 3 instead of 0 and 2 |
/// | 1 | 29..32 | zero |
/// | 2 | 0..32 | light, one byte per corner, corner 0 lowest: block in bits 0..4, sky in 4..8 |
///
/// **Stride.** Quads lie [`STRIDE`] = 12 bytes apart. In WGSL, `array<vec3<u32>>` has a stride of
/// 16, so the shader must read an `array<u32>`: quad `i` is at `3 * i`, `3 * i + 1`, `3 * i + 2`.
///
/// **Corners.** Corner `k` lies at [`CORNERS`]`[k]`, in units of width along `u` and height
/// along `v`:
///
/// ```text
///   v
///   ^  3 --- 2
///   |  |     |
///   |  0 --- 1
///   +---------> u
/// ```
///
/// Its position in the section, from 0 to 32 on each axis, is
///
/// ```text
/// (x, y, z) + CORNERS[k].u * width * u + CORNERS[k].v * height * v + (normal if it is positive)
/// ```
///
/// with `u` and `v` the positive unit vectors named by [`AXES`]`[face]`. A face looking along +X,
/// +Y or +Z is on the far side of its blocks, hence the last term.
///
/// **Winding.** The axes are chosen so that `u × v` is the outward normal. Corners 0, 1, 2, 3
/// therefore run counter-clockwise for every face when seen from outside.
///
/// **Diagonal.** The index buffer repeats [`INDICES`] for each quad, and vertex `i` of a quad
/// takes corner `(i + flip) & 3`. That moves the diagonal and keeps the winding. The diagonal
/// joins the brighter pair of corners.
///
/// **Texture coordinates.** Width and height follow the axes above, which are not upright on every
/// side. Derive the coordinates from a corner's position `p` instead, with `s` and `t` from
/// [`TEXTURE_AXES`]`[face]`: `(dot(p, s), dot(p, t))`. With repeat addressing, one block is one
/// texture, and negative coordinates are fine. As usual (0, 0) is the top left of the image and
/// `t` grows downwards. Seen from outside, no image is mirrored, and they lie like this:
///
/// | Face | Top of the image | Right of the image | Coordinates |
/// | --- | --- | --- | --- |
/// | Down | +Z | +X | `(x, -z)` |
/// | Up | -Z | +X | `(x, z)` |
/// | North | +Y | -X | `(-x, -y)` |
/// | South | +Y | +X | `(x, -y)` |
/// | West | +Y | +Z | `(z, -y)` |
/// | East | +Y | -Z | `(-z, -y)` |
pub mod layout {
    use outcrop_types::Axis;

    /// Bytes from one quad to the next.
    pub const STRIDE: usize = size_of::<super::Quad>();

    // Word 0.
    pub const X_SHIFT: u32 = 0;
    pub const Y_SHIFT: u32 = 5;
    pub const Z_SHIFT: u32 = 10;
    pub const WIDTH_SHIFT: u32 = 15;
    pub const HEIGHT_SHIFT: u32 = 20;
    /// Of `x`, `y`, `z`, width - 1 and height - 1.
    pub const COORD_BITS: u32 = 5;
    pub const FACE_SHIFT: u32 = 25;
    pub const FACE_BITS: u32 = 3;

    // Word 1.
    pub const TEXTURE_SHIFT: u32 = 0;
    pub const TEXTURE_BITS: u32 = 12;
    pub const AO_SHIFT: u32 = 12;
    /// Per corner.
    pub const AO_BITS: u32 = 2;
    pub const TINT_SHIFT: u32 = 20;
    pub const TINT_BITS: u32 = 8;
    pub const FLIP_SHIFT: u32 = 28;

    // Word 2.
    /// Per corner: 4 bits of block light, then 4 bits of sky light.
    pub const LIGHT_BITS: u32 = 8;
    /// Within a corner's bits.
    pub const BLOCK_LIGHT_SHIFT: u32 = 0;
    /// Within a corner's bits.
    pub const SKY_LIGHT_SHIFT: u32 = 4;

    /// The `u` and `v` axes of each face, in `Direction` order.
    pub const AXES: [[Axis; 2]; 6] = [
        [Axis::X, Axis::Z],
        [Axis::Z, Axis::X],
        [Axis::Y, Axis::X],
        [Axis::X, Axis::Y],
        [Axis::Z, Axis::Y],
        [Axis::Y, Axis::Z],
    ];

    /// The directions in which the texture coordinates `s` and `t` of each face grow, as
    /// `(x, y, z)`, in `Direction` order.
    pub const TEXTURE_AXES: [[[i32; 3]; 2]; 6] = [
        [[1, 0, 0], [0, 0, -1]],
        [[1, 0, 0], [0, 0, 1]],
        [[-1, 0, 0], [0, -1, 0]],
        [[1, 0, 0], [0, -1, 0]],
        [[0, 0, 1], [0, -1, 0]],
        [[0, 0, -1], [0, -1, 0]],
    ];

    /// `u` and `v` of each corner.
    pub const CORNERS: [[u32; 2]; 4] = [[0, 0], [1, 0], [1, 1], [0, 1]];

    /// The two triangles of a quad, as vertices 0 to 3.
    pub const INDICES: [u32; 6] = [0, 1, 2, 2, 3, 0];
}

use layout::*;

const _: () = assert!(MAX_TEXTURES == 1 << TEXTURE_BITS);

/// A rectangle of equal block faces in 12 bytes. [`layout`] describes the bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(transparent)]
pub struct Quad(pub [u32; 3]);

/// The contents of a [`Quad`], unpacked. The flip is not among them: it follows from the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuadFields {
    pub face: Direction,
    /// `x`, `y`, `z` of the covered block with the lowest coordinates, 0 to 31.
    pub block: [u32; 3],
    /// In blocks along `u`, 1 to 32.
    pub width: u32,
    /// In blocks along `v`, 1 to 32.
    pub height: u32,
    pub texture: TextureId,
    pub tint: u8,
    /// By corner, from 0 (darkest) to 3 (open).
    pub ao: [u8; 4],
    /// By corner.
    pub light: [Light; 4],
}

const fn field(word: u32, shift: u32, bits: u32) -> u32 {
    (word >> shift) & ((1 << bits) - 1)
}

impl Quad {
    /// Values too large for their field lose their upper bits.
    pub fn new(fields: &QuadFields) -> Self {
        let texture = field(u32::from(fields.texture.0), 0, TEXTURE_BITS);
        let ao = (0..4).fold(0, |ao, k| {
            ao | field(u32::from(fields.ao[k]), 0, AO_BITS) << (k as u32 * AO_BITS)
        });
        let surface =
            texture << TEXTURE_SHIFT | ao << AO_SHIFT | u32::from(fields.tint) << TINT_SHIFT;
        let light = u32::from_le_bytes(fields.light.map(|light| light.0));
        let size = [fields.width, fields.height];
        Self::from_words(fields.face, fields.block, size, surface, light)
    }

    /// `surface` is word 1 without the flip, `light` is word 2.
    #[inline]
    pub(crate) fn from_words(
        face: Direction,
        [x, y, z]: [u32; 3],
        [width, height]: [u32; 2],
        surface: u32,
        light: u32,
    ) -> Self {
        let coord = |value: u32, shift| field(value, 0, COORD_BITS) << shift;
        Self([
            coord(x, X_SHIFT)
                | coord(y, Y_SHIFT)
                | coord(z, Z_SHIFT)
                | coord(width.wrapping_sub(1), WIDTH_SHIFT)
                | coord(height.wrapping_sub(1), HEIGHT_SHIFT)
                | (face as u32) << FACE_SHIFT,
            surface | u32::from(flips(surface, light)) << FLIP_SHIFT,
            light,
        ])
    }

    /// `None` if the face number is not a direction, which no quad of ours has.
    pub fn fields(self) -> Option<QuadFields> {
        let [place, surface, light] = self.0;
        let coord = |shift| field(place, shift, COORD_BITS);
        Some(QuadFields {
            face: Direction::from_index(field(place, FACE_SHIFT, FACE_BITS) as usize)?,
            block: [coord(X_SHIFT), coord(Y_SHIFT), coord(Z_SHIFT)],
            width: coord(WIDTH_SHIFT) + 1,
            height: coord(HEIGHT_SHIFT) + 1,
            // Both fit: the fields are 12 and 8 bits wide.
            texture: TextureId(field(surface, TEXTURE_SHIFT, TEXTURE_BITS) as u16),
            tint: field(surface, TINT_SHIFT, TINT_BITS) as u8,
            ao: std::array::from_fn(|k| corner_ao(surface, k as u32) as u8),
            light: light.to_le_bytes().map(Light),
        })
    }

    /// Whether the diagonal joins corners 1 and 3 instead of 0 and 2.
    #[inline]
    pub const fn is_flipped(self) -> bool {
        field(self.0[1], FLIP_SHIFT, 1) == 1
    }
}

const fn corner_ao(surface: u32, corner: u32) -> u32 {
    field(surface, AO_SHIFT + corner * AO_BITS, AO_BITS)
}

/// Whether corners 0 and 2 are darker together than 1 and 3. Two triangles only blend along
/// their shared edge, so a fixed diagonal would make the four corners of a pit look different.
#[inline]
fn flips(surface: u32, light: u32) -> bool {
    let ao = |k| corner_ao(surface, k);
    let light = |k| {
        let corner = Light(light.to_le_bytes()[k]);
        u32::from(corner.sky()) + u32::from(corner.block())
    };
    let kept = (ao(0) + ao(2), light(0) + light(2));
    let other = (ao(1) + ao(3), light(1) + light(3));
    kept < other
}

#[cfg(test)]
mod tests {
    use super::*;
    use outcrop_content::Tint;
    use outcrop_types::Axis;
    use proptest::prelude::*;

    fn quad() -> QuadFields {
        QuadFields {
            face: Direction::Up,
            block: [0; 3],
            width: 1,
            height: 1,
            texture: TextureId(0),
            tint: 0,
            ao: [3; 4],
            light: [Light::FULL_SKY; 4],
        }
    }

    /// Written out by hand, because the shader is too.
    #[test]
    fn bits_are_where_the_shader_expects_them() {
        let quad = Quad::new(&QuadFields {
            face: Direction::East,
            block: [1, 2, 3],
            width: 5,
            height: 32,
            texture: TextureId(0xABC),
            tint: 0x5D,
            ao: [0, 1, 2, 3],
            light: [
                Light::new(1, 2),
                Light::new(3, 4),
                Light::new(5, 6),
                Light::new(7, 8),
            ],
        });
        assert_eq!(
            quad.0[0],
            1 | 2 << 5 | 3 << 10 | 4 << 15 | 31 << 20 | 5 << 25
        );
        // Corners 0 and 2 sum to 2, corners 1 and 3 to 4: flipped.
        assert_eq!(
            quad.0[1],
            0xABC | 0b11_10_01_00 << 12 | 0x5D << 20 | 1 << 28
        );
        assert_eq!(quad.0[2], 0x78_56_34_12);
    }

    #[test]
    fn the_diagonal_joins_the_brighter_corners() {
        let flipped = |ao, light: [u8; 4]| {
            let light = light.map(Light);
            Quad::new(&QuadFields {
                ao,
                light,
                ..quad()
            })
            .is_flipped()
        };
        assert!(!flipped([3; 4], [0xF0; 4]));
        for dark in 0..4 {
            let mut ao = [3; 4];
            ao[dark] = 1;
            // Ambient occlusion decides, even if light says the opposite.
            let light = std::array::from_fn(|k| if k % 2 == dark % 2 { 0xFF } else { 0 });
            assert_eq!(flipped(ao, light), dark % 2 == 0, "corner {dark}");

            for lit in [0x0F, 0xF0] {
                let mut light = [lit; 4];
                light[dark] = 0;
                assert_eq!(flipped([2; 4], light), dark % 2 == 0, "corner {dark}");
            }
        }
    }

    /// `Tint` does not number its variants itself, and the shader's palette relies on them.
    #[test]
    fn numbers_the_shader_relies_on() {
        let tints = [
            Tint::None,
            Tint::Grass,
            Tint::Foliage,
            Tint::Water,
            Tint::Lava,
        ];
        assert_eq!(tints.map(|tint| tint as u32), [0, 1, 2, 3, 4]);
        assert_eq!(STRIDE, 12);
    }

    fn cross([a, b, c]: [i32; 3], [d, e, f]: [i32; 3]) -> (i32, i32, i32) {
        (b * f - c * e, c * d - a * f, a * e - b * d)
    }

    #[test]
    fn textures_are_upright_and_not_mirrored() {
        for face in Direction::ALL {
            let [right, down] = TEXTURE_AXES[face.index()];
            let up = down.map(|c| -c);
            assert_eq!(cross(right, up), face.offset(), "{face:?}");
            if face.axis() != Axis::Y {
                assert_eq!(up, [0, 1, 0], "{face:?}");
            }
        }
    }

    #[test]
    fn axes_make_every_face_counter_clockwise() {
        let unit = |axis| match axis {
            Axis::X => [1, 0, 0],
            Axis::Y => [0, 1, 0],
            Axis::Z => [0, 0, 1],
        };
        for face in Direction::ALL {
            let [u, v] = AXES[face.index()].map(unit);
            assert_eq!(cross(u, v), face.offset(), "{face:?}");
        }
        // In the plane of `u` and `v`, twice the area of each triangle, positive if it is
        // counter-clockwise. Together they cover the square.
        for flip in [0, 1] {
            let corner = |i: u32| CORNERS[((i + flip) & 3) as usize].map(|c| c as i32);
            let (triangles, _) = INDICES.as_chunks::<3>();
            for triangle in triangles {
                let [a, b, c] = triangle.map(corner);
                let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                assert_eq!(area, 1);
            }
            let shared = [0, 2].map(corner);
            assert_eq!(shared.contains(&[0, 0]), flip == 0);
        }
    }

    proptest! {
        #[test]
        fn fields_survive_packing(
            face in 0_usize..6,
            block in prop::array::uniform3(0_u32..32),
            (width, height) in (1_u32..=32, 1_u32..=32),
            texture in 0..MAX_TEXTURES as u16,
            tint: u8,
            ao in prop::array::uniform4(0_u8..4),
            light: [u8; 4],
        ) {
            let fields = QuadFields {
                face: Direction::ALL[face],
                block,
                width,
                height,
                texture: TextureId(texture),
                tint,
                ao,
                light: light.map(Light),
            };
            let quad = Quad::new(&fields);
            prop_assert_eq!(quad.fields(), Some(fields));
            // The spare bits stay free for later use.
            prop_assert_eq!(quad.0[0] >> 28, 0);
            prop_assert_eq!(quad.0[1] >> 29, 0);
        }
    }
}
