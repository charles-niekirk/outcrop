//! Shapes that touch no neighbour: plants and torches. All of one has the light of its block.

use outcrop_content::{RenderLayer, StateProps};
use outcrop_types::{Axis, Direction};

use super::{
    ModelCorner, ModelFields, ModelQuad, Models, light_at, list, placed, rectangle, voxel_of,
};
use crate::SectionMesh;
use crate::layout::AXES;

/// How far the planes of a plant stay from the edges of its block, so that they are hardly wider
/// than the texture: 17 sixteenths.
const INSET: u16 = 2;

/// Two planes along the diagonals.
pub(super) fn cross(
    models: &Models<'_>,
    block: [usize; 3],
    props: &StateProps,
    mesh: &mut SectionMesh,
) {
    let light = light_at(models.shading.around, block.map(|c| c as i32));
    let (a, b) = (INSET, 16 - INSET);
    let quads = list(props, mesh);
    for [from, to] in [[[a, a], [b, b]], [[a, b], [b, a]]] {
        let corner = |[x, z]: [u16; 2], y: u16, s: u16| ModelCorner {
            at: placed(block, [x, y, z]),
            uv: [s, 16 - y],
            ao: 3,
            light,
        };
        quads.push(ModelQuad::new(&ModelFields {
            corners: [
                corner(from, 0, 0),
                corner(to, 0, 16),
                corner(to, 16, 16),
                corner(from, 16, 0),
            ],
            texture: props.textures[Direction::North.index()],
            tint: models.tint(props, block),
            side: None,
            cutout: props.render == RenderLayer::Cutout,
            double_sided: true,
            fluid: false,
        }));
    }
}

/// A box of a torch, upright in the middle of its block.
struct Part {
    from: [u16; 3],
    to: [u16; 3],
    /// Where the upper left pixel of the top and of the bottom lies in the texture. The sides
    /// show the pixels that they stand in front of. `None` is not drawn.
    top: Option<[u16; 2]>,
    bottom: Option<[u16; 2]>,
}

/// The stick, whose top is hidden by the head, and the head. The painter in
/// `xtask/src/textures/torch.rs` puts their pixels where this looks for them.
const TORCH: [Part; 2] = [
    Part {
        from: [7, 0, 7],
        to: [9, 7, 9],
        top: None,
        bottom: Some([7, 14]),
    },
    Part {
        from: [6, 7, 6],
        to: [10, 12, 10],
        top: Some([6, 0]),
        bottom: Some([12, 12]),
    },
];

/// How far a torch on a wall is above the floor.
const RAISED: u16 = 3;

/// How far a torch on a wall is moved towards it at a height: it leans away from the wall that its
/// foot touches.
const fn lean(y: u16) -> u16 {
    7 - y * 2 / 5
}

pub(super) fn torch(
    models: &Models<'_>,
    block: [usize; 3],
    props: &StateProps,
    mesh: &mut SectionMesh,
) {
    let light = light_at(models.shading.around, block.map(|c| c as i32));
    debug_assert!(!models.occludes(voxel_of(block)));
    let quads = list(props, mesh);
    for part in &TORCH {
        for side in Direction::ALL {
            let [u, v] = AXES[side.index()].map(|axis| axis as usize);
            let n = side.axis() as usize;
            let plane = if side.is_positive() {
                part.to[n]
            } else {
                part.from[n]
            };
            let ends = rectangle(
                side,
                plane,
                [part.from[u], part.from[v]],
                [part.to[u], part.to[v]],
            );
            let pixels = match side {
                Direction::Up => part.top,
                Direction::Down => part.bottom,
                _ => Some([0; 2]),
            };
            let Some([left, top]) = pixels else { continue };
            let corners = ends.map(|at| {
                let uv = match side.axis() {
                    Axis::Y => [left + at[0] - part.from[0], top + at[2] - part.from[2]],
                    // All four sides show the same.
                    Axis::X => [at[2], 16 - at[1]],
                    Axis::Z => [at[0], 16 - at[1]],
                };
                ModelCorner {
                    at: placed(block, leaning(at, props.facing)),
                    uv,
                    ao: 3,
                    light,
                }
            });
            quads.push(ModelQuad::new(&ModelFields {
                corners,
                texture: props.textures[side.index()],
                tint: models.tint(props, block),
                side: Some(side),
                // The boxes have no holes, and must not get any where the texture shrinks.
                cutout: false,
                double_sided: false,
                fluid: false,
            }));
        }
    }
}

/// Where a point of an upright torch is when it is fixed to the wall on the side `wall`.
fn leaning(at: [u16; 3], wall: Direction) -> [u16; 3] {
    let [x, y, z] = at;
    let by = lean(y);
    let raised = y + RAISED;
    match wall {
        Direction::North => [x, raised, z - by],
        Direction::South => [x, raised, z + by],
        Direction::West => [x - by, raised, z],
        Direction::East => [x + by, raised, z],
        Direction::Down | Direction::Up => at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_torch_stays_in_its_block_and_touches_its_wall() {
        for wall in Direction::ALL {
            let corners = || {
                let ends = TORCH.iter().flat_map(|part| {
                    (0..8).map(|k| {
                        std::array::from_fn(|i| {
                            if k >> i & 1 == 0 {
                                part.from[i]
                            } else {
                                part.to[i]
                            }
                        })
                    })
                });
                ends.map(|at| leaning(at, wall))
            };
            assert!(corners().flatten().all(|c| c <= 16), "{wall:?}");
            let axis = wall.axis() as usize;
            let nearest = match wall {
                Direction::Down | Direction::Up => corners().map(|p| p[1]).min(),
                d if d.is_positive() => corners().map(|p| 16 - p[axis]).min(),
                _ => corners().map(|p| p[axis]).min(),
            };
            assert_eq!(nearest, Some(0), "{wall:?}");
        }
    }
}
