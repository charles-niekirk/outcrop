//! The surfaces and sides of fluids.
//!
//! The height of a corner follows from the four blocks around it alone, so all of them agree on
//! it: between two levels the surface slopes, and there is never a gap to fill with a side face.

use glam::DVec3;
use outcrop_content::{BlockRegistry, RenderLayer, Shape, StateProps};
use outcrop_types::{BlockPos, BlockState, Direction};

use super::model_layout::DEEPEST;
use super::{ModelCorner, ModelFields, ModelQuad, Models, list, next_to, placed, state_at};
use crate::SectionMesh;
use crate::layout::{AXES, CORNERS};
use crate::mesher::{PADDED, PADDED_AREA, SIZE, boxed, ones, row_index, same_kind, voxel_index};

/// The bits of a row that belong to the section.
const MIDDLE: u64 = (u32::MAX as u64) << 1;
/// Corners along one side of a layer.
const CORNERS_ALONG: usize = SIZE + 1;
/// Of a corner whose height is not known yet.
const UNKNOWN: u8 = u8::MAX;
/// A fluid with more of it above fills its block.
const FULL: u8 = 16;
/// How many blocks below the surface of a fluid can change what it looks like. All other faces see
/// one block far.
pub const FLUID_REACH: u32 = DEEPEST as u32 / 16 - 1;

/// The depth given to the sides of a fluid, where it cannot be told: two blocks.
const SIDE_DEPTH: u16 = 32;

/// How high a fluid stands in its block with nothing above it, in sixteenths: a source 14, and
/// the last level 2.
const fn height_of(level: u8) -> u8 {
    let level = if level > 7 { 7 } else { level };
    14 - (level * 12 + 3) / 7
}

pub(crate) struct FluidScratch {
    /// Which voxels are fluid, by row, as in the mesher.
    rows: Box<[u64; PADDED_AREA]>,
    /// Of one layer.
    heights: Box<[u8; CORNERS_ALONG * CORNERS_ALONG]>,
    /// Blocks of fluid from this layer down, for each voxel of a layer and those around it.
    depths: Box<[u8; PADDED_AREA]>,
    tops: Box<[Option<Top>; SIZE * SIZE]>,
}

impl Default for FluidScratch {
    fn default() -> Self {
        Self {
            rows: boxed(0),
            heights: boxed(UNKNOWN),
            depths: boxed(0),
            tops: boxed(None),
        }
    }
}

/// All that must be equal for the surfaces of two blocks to become one. By corner.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Top {
    state: BlockState,
    tint: u8,
    heights: [u8; 4],
    depths: [u8; 4],
    light: [u8; 4],
}

impl Top {
    /// Whether nothing changes from one end to the other, along `u` and along `v`.
    fn is_even(&self) -> [bool; 2] {
        let even = |values: [u8; 4], [a, b, c, d]: [usize; 4]| {
            values[a] == values[b] && values[c] == values[d]
        };
        [[0, 1, 3, 2], [0, 3, 1, 2]].map(|pairs| {
            even(self.heights, pairs) && even(self.depths, pairs) && even(self.light, pairs)
        })
    }
}

pub(super) fn mesh(models: &Models<'_>, scratch: &mut FluidScratch, mesh: &mut SectionMesh) {
    let states = models.shading.states;
    let fluid = models.is_fluid;
    for (row, states) in scratch.rows.iter_mut().zip(states.as_chunks::<PADDED>().0) {
        let uniform = states.iter().fold(true, |same, &s| same & (s == states[0]));
        *row = if uniform {
            if fluid(states[0]) {
                (1 << PADDED) - 1
            } else {
                0
            }
        } else {
            let bits = states.iter().enumerate();
            bits.map(|(i, &s)| u64::from(fluid(s)) << i).sum()
        };
    }

    for y in 0..SIZE as i32 {
        scratch.heights.fill(UNKNOWN);
        let mut any_top = false;
        for z in 0..SIZE as i32 {
            let r = row_index(y, z);
            let here = scratch.rows[r] & MIDDLE;
            if here == 0 {
                continue;
            }
            let rows = &scratch.rows;
            let row = |r: usize| &states[r * PADDED..][..PADDED];
            let same = |bits, a, b| same_kind(bits, a, b, models.registry);
            // Where the voxels of this row have more of their fluid in another row, or in their
            // own on either side.
            let joined = |other: usize, by: i32| match by {
                0 if here & rows[other] == 0 => 0,
                0 => same(here & rows[other], row(r), row(other)),
                1 => same(here & rows[r] >> 1, &row(r)[..PADDED - 1], &row(r)[1..]),
                _ => same(here >> 1 & rows[r], &row(r)[1..], &row(r)[..PADDED - 1]) << 1,
            };
            let top = here & !joined(r + PADDED, 0);
            let sides = [
                (Direction::Down, r - PADDED, 0),
                (Direction::North, r - 1, 0),
                (Direction::South, r + 1, 0),
                (Direction::West, r, -1),
                (Direction::East, r, 1),
            ];
            for (side, other, by) in sides {
                let hidden = match by {
                    -1 => models.occludes[other] << 1 | joined(other, by),
                    1 => models.occludes[other] >> 1 | joined(other, by),
                    _ => models.occludes[other] | joined(other, by),
                };
                for i in ones(here & !hidden) {
                    let block = [i - 1, y as usize, z as usize];
                    add_side(models, &mut scratch.heights, block, side, mesh);
                }
            }

            let tops = &mut scratch.tops[z as usize * SIZE..][..SIZE];
            tops.fill(None);
            if top == 0 {
                continue;
            }
            if !any_top {
                any_top = true;
                // Rows without any are not cleared below, as they are not reached.
                fill_depths(models, &scratch.rows, y, &mut scratch.depths);
            }
            for i in ones(top) {
                let x = i as i32 - 1;
                tops[i - 1] = find_top(models, &mut scratch.heights, &scratch.depths, [x, y, z]);
            }
        }
        if any_top {
            // Those of rows without fluid are left over from another layer.
            for z in 0..SIZE {
                if scratch.rows[row_index(y, z as i32)] & MIDDLE == 0 {
                    scratch.tops[z * SIZE..][..SIZE].fill(None);
                }
            }
            merge_tops(models, &mut scratch.tops, y as usize, mesh);
        }
    }
}

/// The height of a corner of a layer: the highest of the blocks of this fluid that touch it.
fn corner_height(
    models: &Models<'_>,
    heights: &mut [u8; CORNERS_ALONG * CORNERS_ALONG],
    state: BlockState,
    [x, y, z]: [i32; 3],
) -> u8 {
    let known = &mut heights[z as usize * CORNERS_ALONG + x as usize];
    if *known != UNKNOWN {
        return *known;
    }
    let states = models.shading.states;
    let kind = models.registry.props(state).block;
    let mut mixed = false;
    let mut height = 0;
    for (dx, dz) in [(-1, -1), (0, -1), (-1, 0), (0, 0)] {
        let voxel = voxel_index(x + dx, y, z + dz);
        let props = models.registry.props(states[voxel]);
        if props.block != kind {
            mixed |= props.shape == Shape::Fluid;
            continue;
        }
        let covered = models.props(next_to(voxel, Direction::Up)).block == kind;
        height = height.max(if covered {
            FULL
        } else {
            height_of(props.level)
        });
    }
    if !mixed {
        // Where two fluids meet, each has its own height.
        *known = height;
    }
    height
}

/// How deep the fluid is below each voxel of layer `y`, up to [`DEEPEST`].
fn fill_depths(
    models: &Models<'_>,
    rows: &[u64; PADDED_AREA],
    y: i32,
    depths: &mut [u8; PADDED_AREA],
) {
    const MOST: i32 = DEEPEST as i32 / 16;
    for z in -1..=SIZE as i32 {
        let depths = &mut depths[(z + 1) as usize * PADDED..][..PADDED];
        // A counter of four bits per voxel, a word for each bit.
        let mut counters = [0_u64; 4];
        let mut left = u64::MAX;
        for down in 0..MOST {
            let at = y - down;
            left &= if at >= -1 {
                rows[row_index(at, z)]
            } else {
                // Far below, in the next section.
                let fluid = |x| {
                    let state = state_at(models.shading.around, [x, at, z]);
                    models.registry.props(state).shape == Shape::Fluid
                };
                ones(left & ((1 << PADDED) - 1))
                    .filter(|&i| fluid(i as i32 - 1))
                    .fold(0, |row, i| row | 1 << i)
            };
            if left == 0 {
                break;
            }
            let mut carry = left;
            for bit in &mut counters {
                (*bit, carry) = (*bit ^ carry, *bit & carry);
            }
        }
        for (x, depth) in depths.iter_mut().enumerate() {
            let bits = (0..).zip(counters).map(|(i, word)| (word >> x & 1) << i);
            *depth = bits.sum::<u64>() as u8;
        }
    }
}

/// The surface of one block, or `None` if nothing shows it.
fn find_top(
    models: &Models<'_>,
    heights: &mut [u8; CORNERS_ALONG * CORNERS_ALONG],
    depths: &[u8; PADDED_AREA],
    [x, y, z]: [i32; 3],
) -> Option<Top> {
    let voxel = voxel_index(x, y, z);
    let state = models.shading.states[voxel];
    let ends = CORNERS.map(|corner| offset(Direction::Up, corner));
    let heights = ends.map(|[dx, dz]| corner_height(models, heights, state, [x + dx, y, z + dz]));
    let above = next_to(voxel, Direction::Up);
    let covered = models.hides(voxel, Direction::Up);
    if covered && heights == [FULL; 4] {
        return None;
    }
    // Under a ceiling there is no light but its own.
    let front = if covered { voxel } else { above };
    let (_, light) = models.shading.corners(front, Direction::Up);
    // In quarters of a block, as the mean of four. Towards the shore it goes to nothing.
    let depths = ends.map(|[dx, dz]| {
        let around = [(-1, -1), (0, -1), (-1, 0), (0, 0)];
        let at = |(ax, az)| (z + dz + az + 1) as usize * PADDED + (x + dx + ax + 1) as usize;
        around.map(|a| depths[at(a)]).iter().sum()
    });
    let props = models.registry.props(state);
    Some(Top {
        state,
        tint: models.tint(props, [x, y, z].map(|c| c as usize)),
        heights,
        depths,
        light: light.to_le_bytes(),
    })
}

/// How far a corner is from the lowest one along x and z, for the sides up and down.
fn offset(side: Direction, corner: [u32; 2]) -> [i32; 2] {
    let mut at = [0; 3];
    for (axis, c) in AXES[side.index()].into_iter().zip(corner) {
        at[axis as usize] = c as i32;
    }
    [at[0], at[2]]
}

/// Covers a layer of surfaces with quads, as the mesher does with the sides of cubes.
fn merge_tops(
    models: &Models<'_>,
    tops: &mut [Option<Top>; SIZE * SIZE],
    y: usize,
    mesh: &mut SectionMesh,
) {
    for first in 0..SIZE * SIZE {
        let Some(top) = tops[first] else { continue };
        let (x, z) = (first % SIZE, first / SIZE);
        // Up has `u` along z and `v` along x.
        let [along_z, along_x] = top.is_even();
        let same = |other: &Option<Top>| *other == Some(top);
        let mut width = 1;
        if along_x {
            let row = &tops[first..(z + 1) * SIZE];
            width = row.iter().take_while(|t| same(t)).count();
        }
        let mut length = 1;
        if along_z {
            while z + length < SIZE && tops[first + length * SIZE..][..width].iter().all(same) {
                length += 1;
            }
        }
        for row in 0..length {
            tops[first + row * SIZE..][..width].fill(None);
        }

        let props = models.registry.props(top.state);
        let corners = std::array::from_fn(|k| {
            let [du, dv] = CORNERS[k];
            let at = [x + dv as usize * width, y, z + du as usize * length];
            ModelCorner {
                at: placed(at, [0, top.heights[k].into(), 0]),
                uv: [(4 * u16::from(top.depths[k])).min(DEEPEST), 0],
                ao: 3,
                light: outcrop_world::Light(top.light[k]),
            }
        });
        // Also seen from below.
        list(props, mesh).push(quad(props, top.tint, corners, Direction::Up, true));
    }
}

/// A side of one block, or its underside.
fn add_side(
    models: &Models<'_>,
    heights: &mut [u8; CORNERS_ALONG * CORNERS_ALONG],
    block: [usize; 3],
    side: Direction,
    mesh: &mut SectionMesh,
) {
    let [x, y, z] = block.map(|c| c as i32);
    let voxel = voxel_index(x, y, z);
    if models.hides(voxel, side) {
        return;
    }
    let front = next_to(voxel, side);
    let (_, light) = models.shading.corners(front, side);
    let light = light.to_le_bytes();
    let state = models.shading.states[voxel];
    let props = models.registry.props(state);
    let [u, v] = AXES[side.index()].map(|axis| axis as usize);
    let corners = std::array::from_fn(|k| {
        let mut end = [0; 3];
        end[side.axis() as usize] = u16::from(side.is_positive());
        end[u] = CORNERS[k][0] as u16;
        end[v] = CORNERS[k][1] as u16;
        let height = if end[1] == 0 {
            0
        } else {
            let at = [x + i32::from(end[0]), y, z + i32::from(end[2])];
            corner_height(models, heights, state, at).into()
        };
        ModelCorner {
            at: placed(block, [16 * end[0], height, 16 * end[2]]),
            uv: [SIDE_DEPTH, 0],
            ao: 3,
            light: outcrop_world::Light(light[k]),
        }
    });
    // From inside it is seen against the open. Glass has a face there already.
    let open = models.props(front).shape != Shape::Cube;
    list(props, mesh).push(quad(props, models.tint(props, block), corners, side, open));
}

fn quad(
    props: &StateProps,
    tint: u8,
    corners: [ModelCorner; 4],
    side: Direction,
    double_sided: bool,
) -> ModelQuad {
    ModelQuad::new(&ModelFields {
        corners,
        texture: props.textures[side.index()],
        tint,
        side: Some(side),
        cutout: props.render == RenderLayer::Cutout,
        double_sided,
        fluid: true,
    })
}

/// A fluid at some place, and where it ends above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidSurface {
    pub state: BlockState,
    /// The height of the surface in the world. Where the fluid goes on further up than was looked,
    /// that is how far it goes at least.
    pub height: f64,
    /// Whether nothing at all lies on it, not even glass or a slab.
    pub open: bool,
}

/// How many blocks further up to look for a surface.
const HIGHEST: i32 = 64;

/// The fluid that `at` is in or no more than `above` over, as its surface is drawn. `get` says
/// what is at a place, `None` where nothing is known.
///
/// For cameras: the fluid covers what lies below the surface there.
pub fn fluid_surface(
    registry: &BlockRegistry,
    at: DVec3,
    above: f64,
    get: impl Fn(BlockPos) -> Option<BlockState>,
) -> Option<FluidSurface> {
    let props = |pos| get(pos).map(|state| registry.props(state));
    let is_fluid = |pos| props(pos).is_some_and(|p| p.shape == Shape::Fluid);
    let here = BlockPos::containing(at);
    let mut pos = [here, BlockPos::containing(at - DVec3::Y * above)]
        .into_iter()
        .find(|&pos| is_fluid(pos))?;
    let state = get(pos)?;
    let kind = registry.props(state).block;
    let same = |pos| props(pos).filter(|p| p.block == kind);
    let up = |pos: BlockPos| BlockPos::new(pos.x, pos.y + 1, pos.z);
    for _ in 0..HIGHEST {
        if same(up(pos)).is_none() {
            break;
        }
        pos = up(pos);
    }

    // More of the fluid, further up than was looked, is no roof.
    let open = props(up(pos)).is_none_or(|p| p.shape == Shape::None || p.block == kind);

    let corner = |x: i32, z: i32| {
        let blocks = [(-1, -1), (0, -1), (-1, 0), (0, 0)].map(|(dx, dz)| {
            let beside = BlockPos::new(x + dx, pos.y, z + dz);
            same(beside).map_or(0, |props| {
                if same(up(beside)).is_some() {
                    FULL
                } else {
                    height_of(props.level)
                }
            })
        });
        f64::from(blocks.into_iter().max().unwrap_or(0)) / 16.0
    };
    let (s, t) = (at.x - at.x.floor(), at.z - at.z.floor());
    let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let north = mix(corner(pos.x, pos.z), corner(pos.x + 1, pos.z), s);
    let south = mix(corner(pos.x, pos.z + 1), corner(pos.x + 1, pos.z + 1), s);
    let height = f64::from(pos.y) + mix(north, south, t);
    (at.y - above <= height).then_some(FluidSurface {
        state,
        height,
        open,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_go_down_in_steps_that_can_be_seen() {
        let heights: Vec<u8> = (0..8).map(height_of).collect();
        assert_eq!(heights, [14, 12, 11, 9, 7, 5, 4, 2]);
        assert_eq!(height_of(200), 2);
    }
}
