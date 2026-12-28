//! Slabs and stairs, which are made of eighths of a block.

use outcrop_content::{RenderLayer, StateProps};
use outcrop_types::Direction;
use outcrop_world::Light;

use super::quad::upright;
use super::{
    ModelCorner, ModelFields, ModelQuad, Models, list, next_to, placed, rectangle, voxel_of,
};
use crate::SectionMesh;
use crate::layout::AXES;

/// The quarters of a side as rectangles: `from` and `to` in halves along `u` and `v`. The larger
/// ones come first, so that they are used where they fit.
const RECTANGLES: [([u16; 2], [u16; 2]); 9] = [
    ([0, 0], [2, 2]),
    ([0, 0], [2, 1]),
    ([0, 1], [2, 2]),
    ([0, 0], [1, 2]),
    ([1, 0], [2, 2]),
    ([0, 0], [1, 1]),
    ([1, 0], [2, 1]),
    ([0, 1], [1, 2]),
    ([1, 1], [2, 2]),
];

/// The quarters that a rectangle covers: bit `u + 2 * v`.
fn quarters(([u0, v0], [u1, v1]): ([u16; 2], [u16; 2])) -> u8 {
    let inside = |i: u16| (u0..u1).contains(&(i % 2)) && (v0..v1).contains(&(i / 2));
    (0..4).filter(|&i| inside(i)).map(|i| 1 << i).sum()
}

/// The eighths in one half of a block, seen from `side`: the half at that side or the far one.
fn layer(octants: u8, side: Direction, near: bool) -> u8 {
    let [u, v] = AXES[side.index()];
    let weight = |axis| match axis {
        outcrop_types::Axis::X => 1,
        outcrop_types::Axis::Y => 4,
        outcrop_types::Axis::Z => 2,
    };
    let first = if side.is_positive() == near {
        weight(side.axis())
    } else {
        0
    };
    (0..4)
        .map(|i| (octants >> (first + i % 2 * weight(u) + i / 2 * weight(v)) & 1) << i)
        .sum()
}

pub(super) fn mesh(
    models: &Models<'_>,
    block: [usize; 3],
    props: &StateProps,
    mesh: &mut SectionMesh,
) {
    let voxel = voxel_of(block);
    let octants = props.octants();
    let quads = list(props, mesh);
    for side in Direction::ALL {
        let near = layer(octants, side, true);
        let far = layer(octants, side, false);
        // What of the side is hidden by the neighbour, and of the middle by the block itself.
        let hidden = if models.occludes(next_to(voxel, side)) {
            0b1111
        } else {
            let other = models.props(next_to(voxel, side));
            let solid = other.render == RenderLayer::Opaque;
            let same = other.block == props.block && props.render == RenderLayer::Translucent;
            if solid || same {
                layer(other.octants(), side.opposite(), true)
            } else {
                0
            }
        };
        let hidden = mirrored(hidden);
        let outer = if side.is_positive() { 16 } else { 0 };
        for (visible, plane, front) in [
            (near & !hidden, outer, next_to(voxel, side)),
            (far & !near, 8, voxel),
        ] {
            if visible == 0 {
                continue;
            }
            let shades = models.shading.corners(front, side);
            let mut left = visible;
            for rect in RECTANGLES {
                let covered = quarters(rect);
                if left & covered != covered {
                    continue;
                }
                left &= !covered;
                let (from, to) = rect;
                let ends = rectangle(side, plane, from.map(|c| 8 * c), to.map(|c| 8 * c));
                let corners = std::array::from_fn(|k| {
                    let [du, dv] = crate::layout::CORNERS[k];
                    let u = if du == 0 { from[0] } else { to[0] };
                    let v = if dv == 0 { from[1] } else { to[1] };
                    let (ao, light) = between(shades, u, v);
                    let at = placed(block, ends[k]);
                    ModelCorner {
                        at,
                        uv: upright(side, at),
                        ao,
                        light,
                    }
                });
                quads.push(ModelQuad::new(&ModelFields {
                    corners,
                    texture: props.textures[side.index()],
                    tint: models.tint(props, block),
                    side: Some(side),
                    cutout: props.render == RenderLayer::Cutout,
                    double_sided: false,
                    fluid: false,
                }));
            }
        }
    }
}

/// The quarters of a side that those of the opposite side touch. Opposite sides have the same axes
/// the other way round, all three pairs of them.
fn mirrored(quarters: u8) -> u8 {
    quarters & 0b1001 | (quarters & 0b0010) << 1 | (quarters & 0b0100) >> 1
}

/// What [`super::Shading::corners`] found, at a point `u`, `v` halves of a block along the side.
fn between((ao, light): (u32, u32), u: u16, v: u16) -> (u8, Light) {
    let [u, v] = [u, v].map(u32::from);
    let weights = [(2 - u) * (2 - v), u * (2 - v), u * v, (2 - u) * v];
    let mean = |value: &dyn Fn(usize) -> u32| {
        let sum: u32 = (0..4).map(|k| weights[k] * value(k)).sum();
        ((sum + 2) / 4) as u8
    };
    let lights = light.to_le_bytes().map(Light);
    (
        mean(&|k| ao >> (2 * k) & 3),
        Light::new(
            mean(&|k| lights[k].sky().into()),
            mean(&|k| lights[k].block().into()),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Of every side, against the coordinates of the eighths themselves.
    #[test]
    fn layers_and_mirrors_agree_with_coordinates() {
        for octants in 0..=u8::MAX {
            for side in Direction::ALL {
                let [u, v] = AXES[side.index()].map(|axis| axis as usize);
                let n = side.axis() as usize;
                for near in [true, false] {
                    let got = layer(octants, side, near);
                    for i in 0..4 {
                        let mut p = [0; 3];
                        p[u] = i % 2;
                        p[v] = i / 2;
                        p[n] = u8::from(side.is_positive() == near);
                        let filled = octants >> (p[0] + 2 * p[2] + 4 * p[1]) & 1;
                        assert_eq!(got >> i & 1, filled, "{octants:b} {side:?} {near} {i}");
                    }
                }
                // The far half seen from one side is the near one seen from the other.
                let back = layer(octants, side.opposite(), true);
                assert_eq!(mirrored(back), layer(octants, side, false));
            }
        }
    }

    #[test]
    fn every_set_of_quarters_is_covered_once() {
        for visible in 0..16_u8 {
            let mut left = visible;
            for covered in RECTANGLES.map(quarters) {
                if left & covered == covered {
                    left &= !covered;
                }
            }
            assert_eq!(left, 0, "{visible:b}");
        }
    }
}
