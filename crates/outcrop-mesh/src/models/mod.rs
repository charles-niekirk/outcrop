//! Everything that is not a whole cube: plants, slabs, stairs, torches and fluids.
//!
//! Cubes never come here, and a section without other shapes spends no time on them. What they
//! have in common with cubes is how light and ambient occlusion are found, see [`Shading`].

mod fluid;
mod octants;
mod plain;
mod quad;

use outcrop_content::{BlockRegistry, RenderLayer, Shape, StateProps};
use outcrop_types::{Axis, BlockState, Direction, LocalPos, SECTION_VOLUME};
use outcrop_world::Light;

use crate::layout::{AXES, CORNERS};
use crate::mesher::{PADDED, PADDED_AREA, PADDED_VOLUME, SIZE, corners, pack, shade_of, step};
use crate::neighbourhood::Place;
use crate::tint::Tints;
use crate::{Neighbourhood, SectionMesh};

pub(crate) use fluid::FluidScratch;
pub use fluid::{FLUID_REACH, FluidSurface, fluid_surface};
pub use quad::{ModelCorner, ModelFields, ModelQuad, model_layout};

/// In [`Shading::sides`]: the light of such a block is not that of the air in it.
const PARTIAL: u8 = 1 << 6;

/// The whole sides of a slab or stairs, a bit per [`Direction`], and [`PARTIAL`]. Zero for all
/// other blocks.
pub(crate) fn sides(props: &StateProps) -> u8 {
    let partial = matches!(props.shape, Shape::Slab | Shape::Stairs);
    if !partial || props.render != RenderLayer::Opaque {
        return 0;
    }
    let covered = Direction::ALL.into_iter().filter(|&d| props.covers(d));
    covered.fold(PARTIAL, |sides, d| sides | 1 << d.index())
}

/// Light and ambient occlusion next to slabs and stairs.
///
/// They stop light, so there is none stored in their blocks, and they hide no faces. Taken for
/// air they would darken all around them, and taken for a cube they would hide too much. So at a
/// corner that touches a side they fill they count as solid, and at the others as air as bright
/// as the brightest block next to them.
///
/// That depends on the corner alone and not on the face it is seen from. The mesher needs it to
/// be so: two faces with the same corners may then become one.
#[derive(Clone, Copy)]
pub(crate) struct Shading<'a> {
    pub around: &'a Neighbourhood,
    pub states: &'a [BlockState; PADDED_VOLUME],
    pub shade: &'a [u16; PADDED_VOLUME],
    /// By state, see [`sides`].
    pub sides: &'a [u8],
    /// Whether there are any slabs or stairs, here or next door.
    pub partial: bool,
}

impl Shading<'_> {
    /// What a voxel adds to a corner that touches its sides `touched`.
    fn shade_at(&self, voxel: usize, touched: u8) -> u16 {
        let state = self.states[voxel];
        match self.sides.get(state.index()).copied().unwrap_or(0) {
            0 => self.shade[voxel],
            sides if sides & touched != 0 => 0,
            _ => shade_of(self.light_around(voxel)),
        }
    }

    /// Like those of the mesher, for a voxel that may have slabs or stairs around it, or be one.
    pub fn corners(&self, front: usize, face: Direction) -> (u32, u32) {
        let axes = AXES[face.index()];
        if !self.partial {
            let [u, v] = axes.map(step);
            return pack(corners(self.shade, front, u, v).map(not_walled_in));
        }
        pack(CORNERS.map(|corner| {
            // The sides of the voxel in front that touch the corner, and the voxels behind them.
            let [a, b] = [0, 1].map(|i| towards(axes[i], corner[i] == 1));
            let [bit_a, bit_b] = [a, b].map(|d| 1 << d.index());
            let [back_a, back_b] = [a, b].map(|d| 1 << d.opposite().index());
            let (beside_a, beside_b) = (next_to(front, a), next_to(front, b));

            let middle = self.shade_at(front, bit_a | bit_b);
            let side_a = self.shade_at(beside_a, back_a | bit_b);
            let side_b = self.shade_at(beside_b, bit_a | back_b);
            // Past two cubes only. What looks out of a slab beside them sees round the corner.
            let hidden = self.shade[beside_a] | self.shade[beside_b] == 0;
            let diagonal = if hidden {
                0
            } else {
                self.shade_at(next_to(beside_a, b), back_a | back_b)
            };
            not_walled_in(middle + side_a + side_b + diagonal)
        }))
    }

    /// The brightest light next to a voxel, in each channel.
    fn light_around(&self, voxel: usize) -> Light {
        let at =
            [voxel % PADDED, voxel / PADDED_AREA, voxel / PADDED % PADDED].map(|c| c as i32 - 1);
        Direction::ALL.into_iter().fold(Light::DARK, |light, d| {
            let (x, y, z) = d.offset();
            let other = light_at(self.around, [at[0] + x, at[1] + y, at[2] + z]);
            Light::new(
                light.sky().max(other.sky()),
                light.block().max(other.block()),
            )
        })
    }
}

/// Everything around a corner is solid only where a shape shines and is walled in. It is as dark
/// as a corner can be.
fn not_walled_in(sum: u16) -> u16 {
    if sum == 0 { shade_of(Light::DARK) } else { sum }
}

const fn towards(axis: Axis, positive: bool) -> Direction {
    match (axis, positive) {
        (Axis::X, true) => Direction::East,
        (Axis::X, false) => Direction::West,
        (Axis::Y, true) => Direction::Up,
        (Axis::Y, false) => Direction::Down,
        (Axis::Z, true) => Direction::South,
        (Axis::Z, false) => Direction::North,
    }
}

/// Where a voxel lies that is at most one section away: its section, and the place in that.
fn locate([x, y, z]: [i32; 3]) -> ([i32; 3], LocalPos) {
    let size = SIZE as i32;
    let local = [x, y, z].map(|c| c.rem_euclid(size) as u32);
    (
        [x, y, z].map(|c| c.div_euclid(size)),
        LocalPos::new(local[0], local[1], local[2]),
    )
}

fn light_at(around: &Neighbourhood, at: [i32; 3]) -> Light {
    let (section, local) = locate(at);
    match around.place(section) {
        Place::Loaded(_, light) => light.get(local),
        Place::Sky => Light::FULL_SKY,
        Place::Solid => Light::DARK,
    }
}

fn state_at(around: &Neighbourhood, at: [i32; 3]) -> BlockState {
    let (section, local) = locate(at);
    match around.place(section) {
        Place::Loaded(section, _) => section.get(local),
        Place::Sky | Place::Solid => BlockState::AIR,
    }
}

/// What the shapes are drawn from.
pub(crate) struct Models<'a> {
    pub registry: &'a BlockRegistry,
    /// By state, whether it is a fluid.
    pub is_fluid: &'a dyn Fn(BlockState) -> bool,
    pub shading: Shading<'a>,
    /// By row of voxels, as in the mesher.
    pub occludes: &'a [u64; PADDED_AREA],
    pub tints: &'a Tints,
}

impl Models<'_> {
    fn occludes(&self, voxel: usize) -> bool {
        self.occludes[voxel / PADDED] >> (voxel % PADDED) & 1 == 1
    }

    /// The number of the tint of a block of the section.
    fn tint(&self, props: &StateProps, [x, _, z]: [usize; 3]) -> u8 {
        self.tints.at(props.tint, x, z)
    }

    fn props(&self, voxel: usize) -> &StateProps {
        self.registry.props(self.shading.states[voxel])
    }

    /// Whether the neighbour of a voxel fills the side that they share. Only if both are opaque,
    /// or the same block.
    fn hides(&self, voxel: usize, direction: Direction) -> bool {
        let beside = next_to(voxel, direction);
        self.occludes(beside) || {
            let other = self.props(beside);
            other.render == RenderLayer::Opaque && other.covers(direction.opposite())
        }
    }
}

fn next_to(voxel: usize, direction: Direction) -> usize {
    let step = step(direction.axis());
    if direction.is_positive() {
        voxel + step
    } else {
        voxel - step
    }
}

/// Adds the quads of all blocks of the section that are neither cubes nor nothing.
pub(crate) fn mesh_models(
    models: &Models<'_>,
    blocks: &[BlockState; SECTION_VOLUME],
    is_model: impl Fn(BlockState) -> bool,
    scratch: &mut FluidScratch,
    mesh: &mut SectionMesh,
) {
    let mut fluids = false;
    let (rows, _) = blocks.as_chunks::<SIZE>();
    for (i, row) in rows.iter().enumerate() {
        // Most rows are of one kind. No early exit, as in the mesher.
        if row.iter().fold(true, |same, &s| same & (s == row[0])) && !is_model(row[0]) {
            continue;
        }
        for (x, &state) in row.iter().enumerate() {
            if !is_model(state) {
                continue;
            }
            let block = [x, i / SIZE, i % SIZE];
            let props = models.registry.props(state);
            match props.shape {
                Shape::Slab | Shape::Stairs => octants::mesh(models, block, props, mesh),
                Shape::Cross => plain::cross(models, block, props, mesh),
                Shape::Torch => plain::torch(models, block, props, mesh),
                Shape::Fluid => {
                    // All at once below. The rest of the row is most likely the same.
                    fluids = true;
                }
                Shape::Cube | Shape::None => {}
            }
        }
    }
    if fluids {
        fluid::mesh(models, scratch, mesh);
    }
}

/// The list that a block's quads belong in.
fn list<'a>(props: &StateProps, mesh: &'a mut SectionMesh) -> &'a mut Vec<ModelQuad> {
    match props.render {
        RenderLayer::Opaque | RenderLayer::Cutout => &mut mesh.models,
        RenderLayer::Translucent => &mut mesh.blended,
    }
}

const fn voxel_of([x, y, z]: [usize; 3]) -> usize {
    ((y + 1) * PADDED + z + 1) * PADDED + x + 1
}

/// The corners of a rectangle on a side of a block, in the order of the layout: `from` and `to`
/// along `u` and `v`, `plane` along the normal, all in sixteenths of the block.
fn rectangle(side: Direction, plane: u16, from: [u16; 2], to: [u16; 2]) -> [[u16; 3]; 4] {
    let [u, v] = AXES[side.index()].map(|axis| axis as usize);
    CORNERS.map(|[du, dv]| {
        let mut at = [plane; 3];
        at[u] = if du == 0 { from[0] } else { to[0] };
        at[v] = if dv == 0 { from[1] } else { to[1] };
        at
    })
}

fn placed(block: [usize; 3], at: [u16; 3]) -> [u16; 3] {
    // Fits: at most 512.
    std::array::from_fn(|i| 16 * block[i] as u16 + at[i])
}
