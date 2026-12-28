use outcrop_content::{BlockRegistry, RenderLayer, Shape, StateProps};
use outcrop_types::{Axis, BlockState, Direction, LocalPos, SECTION_SIZE, SECTION_VOLUME};
use outcrop_world::Light;

use crate::layout::{AO_SHIFT, AXES, TEXTURE_SHIFT, TINT_SHIFT};
use crate::models::{FluidScratch, Models, Shading, mesh_models, sides};
use crate::neighbourhood::Place;
use crate::tint::Tints;
use crate::visibility::links_of;
use crate::{FaceLinks, ModelQuad, Neighbourhood, Quad};

pub(crate) const SIZE: usize = SECTION_SIZE as usize;
/// A section with one voxel of its neighbours on each side.
pub(crate) const PADDED: usize = SIZE + 2;
pub(crate) const PADDED_AREA: usize = PADDED * PADDED;
pub(crate) const PADDED_VOLUME: usize = PADDED * PADDED_AREA;

/// The quads of one section, by how and in which [`Direction`] they are drawn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionMesh {
    pub opaque: [Vec<Quad>; 6],
    pub cutout: [Vec<Quad>; 6],
    pub translucent: [Vec<Quad>; 6],
    /// All that is not made of whole block faces, solid or cut out.
    pub models: Vec<ModelQuad>,
    /// The same, blended: fluids above all.
    pub blended: Vec<ModelQuad>,
    /// Which faces of the section see each other through it. All of them for one that was not
    /// meshed.
    pub links: FaceLinks,
}

impl SectionMesh {
    fn layers(&self) -> impl Iterator<Item = &Vec<Quad>> {
        [&self.opaque, &self.cutout, &self.translucent]
            .into_iter()
            .flatten()
    }

    /// Keeps the memory for the next mesh.
    pub fn clear(&mut self) {
        for layer in [&mut self.opaque, &mut self.cutout, &mut self.translucent] {
            layer.iter_mut().for_each(Vec::clear);
        }
        self.models.clear();
        self.blended.clear();
        self.links = FaceLinks::default();
    }

    /// Of both kinds together.
    pub fn quad_count(&self) -> usize {
        let models = self.models.len() + self.blended.len();
        self.layers().map(Vec::len).sum::<usize>() + models
    }

    pub fn is_empty(&self) -> bool {
        self.layers().all(Vec::is_empty) && self.models.is_empty() && self.blended.is_empty()
    }
}

/// Working memory for [`mesh_section`], about 370 KB. Keep one per thread: once it and the
/// [`SectionMesh`] have grown to fit, meshing allocates nothing.
pub struct Scratch {
    /// A set of the flags below for each state in the registry.
    traits: Vec<u8>,
    /// The whole sides of slabs and stairs, for each state too.
    sides: Vec<u8>,
    blocks: Box<[BlockState; SECTION_VOLUME]>,
    lights: Box<[Light; SECTION_VOLUME]>,
    padded: Padded,
    shade: Box<[u16; PADDED_VOLUME]>,
    masks: Box<[SliceMasks; 6]>,
    keys: Box<[[u64; SIZE]; SIZE]>,
    fluids: FluidScratch,
    tints: Tints,
}

/// The visible faces in one direction: a word for each row of each slice.
type SliceMasks = [[u32; SIZE]; SIZE];

/// A full opaque cube, which hides the faces of its neighbours.
const OCCLUDES: u8 = 1;
/// Meshed here as a full cube.
const DRAWN: u8 = 2;
/// Hides the faces between two blocks of its own kind.
const JOINS: u8 = 4;
/// Neither a cube nor nothing.
const MODEL: u8 = 8;
const FLUID: u8 = 16;

fn traits(props: &StateProps) -> u8 {
    let drawn = props.shape == Shape::Cube;
    let joins = props.render == RenderLayer::Translucent;
    let flags = [
        (props.occludes, OCCLUDES),
        (drawn, DRAWN),
        (drawn && joins, JOINS),
        (!drawn && props.shape != Shape::None, MODEL),
        (props.shape == Shape::Fluid, FLUID),
    ];
    flags
        .iter()
        .filter(|(set, _)| *set)
        .map(|(_, flag)| flag)
        .sum()
}

/// The blocks of a section and one voxel around it. Rows run along `x`, and bit `x + 1` of a word
/// is the voxel at `x`.
struct Padded {
    states: Box<[BlockState; PADDED_VOLUME]>,
    occludes: Box<[u64; PADDED_AREA]>,
    drawn: Box<[u64; PADDED_AREA]>,
    joins: Box<[u64; PADDED_AREA]>,
}

/// Index of a row. Coordinates start at -1.
pub(crate) const fn row_index(y: i32, z: i32) -> usize {
    (y + 1) as usize * PADDED + (z + 1) as usize
}

/// Index of a voxel. Coordinates start at -1.
pub(crate) const fn voxel_index(x: i32, y: i32, z: i32) -> usize {
    row_index(y, z) * PADDED + (x + 1) as usize
}

/// How far apart two neighbouring voxels lie.
pub(crate) const fn step(axis: Axis) -> usize {
    match axis {
        Axis::X => 1,
        Axis::Y => PADDED_AREA,
        Axis::Z => PADDED,
    }
}

pub(crate) fn boxed<T: Copy, const N: usize>(value: T) -> Box<[T; N]> {
    match vec![value; N].into_boxed_slice().try_into() {
        Ok(array) => array,
        Err(_) => unreachable!("the length is N"),
    }
}

impl Default for Scratch {
    fn default() -> Self {
        Self {
            traits: Vec::new(),
            sides: Vec::new(),
            blocks: boxed(BlockState::AIR),
            lights: boxed(Light::DARK),
            padded: Padded {
                states: boxed(BlockState::AIR),
                occludes: boxed(0),
                drawn: boxed(0),
                joins: boxed(0),
            },
            shade: boxed(0),
            masks: boxed([[0; SIZE]; SIZE]),
            keys: boxed([0; SIZE]),
            fluids: FluidScratch::default(),
            tints: Tints::default(),
        }
    }
}

/// Replaces `mesh` with the quads of the section in the middle of `around`.
///
/// A face of a cube is visible unless the block in front occludes. Between two blocks of the same
/// kind it also vanishes if they are translucent. Faces in one plane that look the same, including
/// their ambient occlusion and light, become one quad. Other shapes hide nothing from cubes; what
/// they look like is in the module `models`.
pub fn mesh_section(
    around: &Neighbourhood,
    registry: &BlockRegistry,
    scratch: &mut Scratch,
    mesh: &mut SectionMesh,
) {
    mesh.clear();
    let Place::Loaded(section, light) = around.place([0; 3]) else {
        return;
    };
    let drawn = |state| traits(registry.props(state)) & (DRAWN | MODEL) != 0;
    if section.as_uniform().is_some_and(|state| !drawn(state)) {
        return;
    }

    // Built anew each time, as another call may bring another registry. It has few states.
    scratch.traits.clear();
    let states = (0..registry.len()).map(|i| traits(registry.props(BlockState(i as u16))));
    scratch.traits.extend(states);
    let is_model = |state| traits_of(&scratch.traits, state) & MODEL != 0;
    let has_models = section.may_contain(is_model);
    scratch.sides.clear();
    let states = (0..registry.len()).map(|i| sides(registry.props(BlockState(i as u16))));
    scratch.sides.extend(states);
    // They change how the cubes next to them are shaded, also across the border.
    let has_partial = around.may_contain(|state| traits_of(&scratch.sides, state) != 0);

    section.copy_to(&mut scratch.blocks);
    scratch.padded.fill_middle(&scratch.blocks, &scratch.traits);
    // The rows of the section are there already, which makes this cheaper than `connectivity`.
    let occludes = &scratch.padded.occludes;
    mesh.links = links_of(|y, z| !(occludes[row_index(y as i32, z as i32)] >> 1) as u32);
    scratch.padded.fill_border(around, &scratch.traits);
    let has_faces = scratch.padded.find_faces(registry, &mut scratch.masks);
    if !has_faces && !has_models {
        return;
    }

    light.copy_to(&mut scratch.lights);
    fill_shade(
        around,
        &scratch.padded.occludes,
        &scratch.lights,
        &mut scratch.shade,
    );
    scratch.tints.fill(around, section, registry);
    let shading = Shading {
        around,
        states: &scratch.padded.states,
        shade: &scratch.shade,
        sides: &scratch.sides,
        partial: has_partial,
    };
    if has_models {
        let models = Models {
            registry,
            is_fluid: &|state| traits_of(&scratch.traits, state) & FLUID != 0,
            shading,
            occludes: &scratch.padded.occludes,
            tints: &scratch.tints,
        };
        mesh_models(
            &models,
            &scratch.blocks,
            is_model,
            &mut scratch.fluids,
            mesh,
        );
    }
    if !has_faces {
        return;
    }
    for face in Direction::ALL {
        let plane = Plane::new(face);
        for (slice, rows) in scratch.masks[face.index()].iter_mut().enumerate() {
            if rows.iter().all(|&row| row == 0) {
                continue;
            }
            let cells = Cells {
                states: &scratch.padded.states,
                shade: &scratch.shade,
                registry,
                tints: &scratch.tints,
            };
            if has_partial {
                let shade = |front| shading.corners(front, face);
                plane.find_keys(slice, rows, &cells, shade, &mut scratch.keys);
            } else {
                let [u, v] = AXES[face.index()].map(step);
                let shade = |front| pack(corners(cells.shade, front, u, v));
                plane.find_keys(slice, rows, &cells, shade, &mut scratch.keys);
            }
            plane.merge(slice, rows, &scratch.keys, mesh);
        }
    }
}

impl Padded {
    /// Sets the traits of the voxels in row `r` that `bits` covers.
    fn set_row(&mut self, r: usize, bits: u64, [occludes, drawn, joins]: [u64; 3]) {
        let set = |word: &mut u64, new| *word = *word & !bits | new;
        set(&mut self.occludes[r], occludes);
        set(&mut self.drawn[r], drawn);
        set(&mut self.joins[r], joins);
    }

    fn fill_middle(&mut self, blocks: &[BlockState; SECTION_VOLUME], traits: &[u8]) {
        const BITS: u64 = (u32::MAX as u64) << 1;
        let (rows, _) = blocks.as_chunks::<SIZE>();
        for (i, row) in rows.iter().enumerate() {
            let (y, z) = ((i / SIZE) as i32, (i % SIZE) as i32);
            let start = voxel_index(0, y, z);
            self.states[start..start + SIZE].copy_from_slice(row);

            // Terrain comes in runs, so most rows need only one lookup. No early exit, so that
            // the comparison is done many voxels at a time.
            let uniform = row.iter().fold(true, |same, &s| same & (s == row[0]));
            let words = if uniform {
                spread(traits_of(traits, row[0]), BITS)
            } else {
                let mut words = [0; 3];
                for (x, &state) in row.iter().enumerate() {
                    let flags = spread(traits_of(traits, state), 1 << (x + 1));
                    for (word, flag) in words.iter_mut().zip(flags) {
                        *word |= flag;
                    }
                }
                words
            };
            self.set_row(row_index(y, z), BITS, words);
        }
    }

    fn fill_border(&mut self, around: &Neighbourhood, traits: &[u8]) {
        for offset in Neighbourhood::around() {
            let place = around.place(offset);
            for_border(offset, |x, y, z| {
                let (state, flags) = match place {
                    Place::Loaded(section, _) => {
                        let state = section.get(local(x, y, z));
                        (state, traits_of(traits, state))
                    }
                    Place::Sky => (BlockState::AIR, 0),
                    Place::Solid => (BlockState::AIR, OCCLUDES),
                };
                self.states[voxel_index(x, y, z)] = state;
                let bit = 1 << (x + 1);
                self.set_row(row_index(y, z), bit, spread(flags, bit));
            });
        }
    }

    /// Marks the visible faces of the section. Returns whether there are any.
    fn find_faces(&self, registry: &BlockRegistry, masks: &mut [SliceMasks; 6]) -> bool {
        let mut any = 0;
        for y in 0..SIZE {
            // Rows of the faces along `x`, which have to be turned.
            let mut west = [0; SIZE];
            let mut east = [0; SIZE];
            for z in 0..SIZE {
                let r = row_index(y as i32, z as i32);
                let drawn = self.drawn[r] & (u64::from(u32::MAX) << 1);
                let mut visible = [0; 6];
                if drawn != 0 {
                    let occludes = self.occludes[r];
                    let joined = self.joined_along_x(r, registry);
                    let beside = |other| self.occludes[other] | self.joined(r, other, registry);
                    visible = [
                        beside(r - PADDED),
                        beside(r + PADDED),
                        beside(r - 1),
                        beside(r + 1),
                        occludes << 1 | joined << 1,
                        occludes >> 1 | joined,
                    ]
                    // The cast drops the bit of the voxel at 32, which is never drawn.
                    .map(|hidden| ((drawn & !hidden) >> 1) as u32);
                }
                let [down, up, north, south, w, e] = visible;
                masks[Direction::Down.index()][y][z] = down;
                masks[Direction::Up.index()][y][z] = up;
                masks[Direction::North.index()][z][y] = north;
                masks[Direction::South.index()][z][y] = south;
                west[z] = w;
                east[z] = e;
                any |= down | up | north | south | w | e;
            }
            for (face, mut rows) in [(Direction::West, west), (Direction::East, east)] {
                if rows != [0; SIZE] {
                    transpose(&mut rows);
                }
                for (slice, &row) in masks[face.index()].iter_mut().zip(&rows) {
                    slice[y] = row;
                }
            }
        }
        any != 0
    }

    fn row(&self, r: usize) -> &[BlockState] {
        &self.states[r * PADDED..][..PADDED]
    }

    /// Where the voxels of two rows join, so that no face is drawn between them.
    fn joined(&self, a: usize, b: usize, registry: &BlockRegistry) -> u64 {
        let both = self.joins[a] & self.joins[b];
        if both == 0 {
            return 0;
        }
        same_kind(both, self.row(a), self.row(b), registry)
    }

    /// Where a voxel joins the next one in its row.
    fn joined_along_x(&self, r: usize, registry: &BlockRegistry) -> u64 {
        let both = self.joins[r] & self.joins[r] >> 1;
        if both == 0 {
            return 0;
        }
        let row = self.row(r);
        same_kind(both, &row[..PADDED - 1], &row[1..], registry)
    }
}

/// Those of `bits` at which the two rows hold the same block, in whichever state.
pub(crate) fn same_kind(
    bits: u64,
    a: &[BlockState],
    b: &[BlockState],
    registry: &BlockRegistry,
) -> u64 {
    // The usual case under water.
    if a == b {
        return bits;
    }
    ones(bits)
        .filter(|&i| registry.block_of(a[i]) == registry.block_of(b[i]))
        .fold(0, |same, i| same | 1 << i)
}

/// The positions of the bits that are set.
pub(crate) fn ones(mut bits: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let i = bits.trailing_zeros();
        bits &= bits.wrapping_sub(1);
        (i < u64::BITS).then_some(i as usize)
    })
}

/// States that are not in the registry read as air there, and have no traits here.
fn traits_of(traits: &[u8], state: BlockState) -> u8 {
    traits.get(state.index()).copied().unwrap_or(0)
}

/// A word per flag, holding `bits` if the flag is set.
fn spread(flags: u8, bits: u64) -> [u64; 3] {
    [OCCLUDES, DRAWN, JOINS].map(|flag| if flags & flag != 0 { bits } else { 0 })
}

fn local(x: i32, y: i32, z: i32) -> LocalPos {
    // Wraps around, into the neighbour.
    LocalPos::new(x as u32, y as u32, z as u32)
}

/// Visits the voxels of a neighbour that touch the section.
fn for_border(offset: [i32; 3], mut visit: impl FnMut(i32, i32, i32)) {
    let [xs, ys, zs] = offset.map(|d| match d {
        -1 => -1..0,
        0 => 0..SECTION_SIZE,
        _ => SECTION_SIZE..SECTION_SIZE + 1,
    });
    for y in ys {
        for z in zs.clone() {
            for x in xs.clone() {
                visit(x, y, z);
            }
        }
    }
}

/// Turns a square of bits: bit `i` of word `k` becomes bit `k` of word `i`.
fn transpose(rows: &mut [u32; SIZE]) {
    let mut width = SIZE / 2;
    let mut mask = u32::MAX >> width;
    while width != 0 {
        // Swaps two of the four quarters of each square, then goes on inside the quarters.
        let mut k = 0;
        while k < SIZE {
            let changed = (rows[k] >> width ^ rows[k + width]) & mask;
            rows[k] ^= changed << width;
            rows[k + width] ^= changed;
            k = (k + width + 1) & !width;
        }
        width /= 2;
        mask ^= mask << width;
    }
}

/// What a voxel adds to the corners it touches, in sums that do not overflow for four voxels:
/// block light in bits 0..6, sky light in 6..12, and a one in 12..15. Zero if it occludes.
pub(crate) const fn shade_of(light: Light) -> u16 {
    1 << COUNT_SHIFT | (light.sky() as u16) << SKY_SHIFT | light.block() as u16
}
const SKY_SHIFT: u32 = 6;
const COUNT_SHIFT: u32 = 12;
const SUM_MASK: u16 = (1 << SKY_SHIFT) - 1;

/// `MEAN[n][sum]` is `sum / n`, rounded to the nearest, halves up.
const MEAN: [[u8; 64]; 5] = {
    let mut table = [[0; 64]; 5];
    let mut n = 1;
    while n < 5 {
        let mut sum = 0;
        while sum < 64 {
            table[n][sum] = ((2 * sum + n) / (2 * n)) as u8;
            sum += 1;
        }
        n += 1;
    }
    table
};

fn fill_shade(
    around: &Neighbourhood,
    occludes: &[u64; PADDED_AREA],
    lights: &[Light; SECTION_VOLUME],
    shade: &mut [u16; PADDED_VOLUME],
) {
    let (rows, _) = lights.as_chunks::<SIZE>();
    for (i, row) in rows.iter().enumerate() {
        let (y, z) = ((i / SIZE) as i32, (i % SIZE) as i32);
        let start = voxel_index(0, y, z);
        let out = &mut shade[start..start + SIZE];
        let solid = (occludes[row_index(y, z)] >> 1) as u32;
        if solid == u32::MAX {
            out.fill(0);
            continue;
        }
        for (out, &light) in out.iter_mut().zip(row) {
            *out = shade_of(light);
        }
        for x in ones(solid.into()) {
            out[x] = 0;
        }
    }
    for offset in Neighbourhood::around() {
        let place = around.place(offset);
        for_border(offset, |x, y, z| {
            let solid = occludes[row_index(y, z)] >> (x + 1) & 1 != 0;
            shade[voxel_index(x, y, z)] = match place {
                _ if solid => 0,
                Place::Loaded(_, light) => shade_of(light.get(local(x, y, z))),
                Place::Sky | Place::Solid => shade_of(Light::FULL_SKY),
            };
        });
    }
}

/// How the slices of one face direction lie in the section.
struct Plane {
    face: Direction,
    /// The axis along the bits of a mask, and the one from mask to mask.
    bits: Axis,
    rows: Axis,
}

struct Cells<'a> {
    states: &'a [BlockState; PADDED_VOLUME],
    shade: &'a [u16; PADDED_VOLUME],
    registry: &'a BlockRegistry,
    tints: &'a Tints,
}

/// The render layer sits in the upper spare bits of word 1 while faces are compared.
const LAYER_SHIFT: u32 = 30;
const SURFACE_MASK: u32 = (1 << LAYER_SHIFT) - 1;

impl Plane {
    const fn new(face: Direction) -> Self {
        let (bits, rows) = match face.axis() {
            Axis::Y => (Axis::X, Axis::Z),
            Axis::Z => (Axis::X, Axis::Y),
            Axis::X => (Axis::Z, Axis::Y),
        };
        Self { face, bits, rows }
    }

    /// Works out for each visible face of a slice all that it must share with another to merge:
    /// word 1 without the flip, and word 2 above it.
    fn find_keys(
        &self,
        slice: usize,
        rows: &[u32; SIZE],
        cells: &Cells<'_>,
        shade: impl Fn(usize) -> (u32, u32),
        keys: &mut [[u64; SIZE]; SIZE],
    ) {
        let normal = step(self.face.axis());
        let first = voxel_index(0, 0, 0) + slice * normal;
        for (j, (&row, keys)) in rows.iter().zip(keys).enumerate() {
            for i in ones(row.into()) {
                let voxel = first + i * step(self.bits) + j * step(self.rows);
                let front = if self.face.is_positive() {
                    voxel + normal
                } else {
                    voxel - normal
                };
                let (ao, light) = shade(front);
                let props = cells.registry.props(cells.states[voxel]);
                let [x, z] = [voxel, voxel / PADDED].map(|c| c % PADDED - 1);
                let tint = cells.tints.at(props.tint, x, z);
                let surface = u32::from(props.textures[self.face.index()].0) << TEXTURE_SHIFT
                    | ao << AO_SHIFT
                    | u32::from(tint) << TINT_SHIFT
                    | (props.render as u32) << LAYER_SHIFT;
                keys[i] = u64::from(light) << 32 | u64::from(surface);
            }
        }
    }

    /// Covers the faces of a slice with quads, clearing `rows` on the way.
    ///
    /// Two neighbouring faces have the same values at the corners they share. So if they are equal
    /// they do not change from one to the other, and the merged quad blends as the two did.
    fn merge(
        &self,
        slice: usize,
        rows: &mut [u32; SIZE],
        keys: &[[u64; SIZE]; SIZE],
        mesh: &mut SectionMesh,
    ) {
        for j in 0..SIZE {
            while rows[j] != 0 {
                let i = rows[j].trailing_zeros() as usize;
                let key = keys[j][i];
                let visible = (rows[j] >> i).trailing_ones() as usize;
                let run = keys[j][i..i + visible].iter();
                let length = run.take_while(|&&other| other == key).count();

                let faces = u32::MAX >> (SIZE - length) << i;
                let fits = |j: usize, rows: &[u32; SIZE]| {
                    rows[j] & faces == faces && keys[j][i..i + length].iter().all(|&k| k == key)
                };
                let mut end = j + 1;
                while end < SIZE && fits(end, rows) {
                    end += 1;
                }
                for row in &mut rows[j..end] {
                    *row &= !faces;
                }

                let mut block = [0; 3];
                block[self.face.axis() as usize] = slice as u32;
                block[self.bits as usize] = i as u32;
                block[self.rows as usize] = j as u32;
                let mut size = [length as u32, (end - j) as u32];
                if AXES[self.face.index()][0] != self.bits {
                    size.reverse();
                }
                let (surface, light) = (key as u32, (key >> 32) as u32);
                let layer = match surface >> LAYER_SHIFT {
                    OPAQUE => &mut mesh.opaque,
                    CUTOUT => &mut mesh.cutout,
                    _ => &mut mesh.translucent,
                };
                layer[self.face.index()].push(Quad::from_words(
                    self.face,
                    block,
                    size,
                    surface & SURFACE_MASK,
                    light,
                ));
            }
        }
    }
}

const OPAQUE: u32 = RenderLayer::Opaque as u32;
const CUTOUT: u32 = RenderLayer::Cutout as u32;

/// The sums for [`pack`] of what is around each of the four corners of a face. `front` is the voxel
/// that the face looks into, `u` and `v` are the steps along its axes.
///
/// A corner sees the four voxels around it in the layer in front of the face. Ambient occlusion
/// counts the open ones, and light is their mean. The diagonal voxel cannot be seen past two
/// solid ones.
#[inline]
pub(crate) fn corners(shade: &[u16; PADDED_VOLUME], front: usize, u: usize, v: usize) -> [u16; 4] {
    let sides = [front - u, front + u, front - v, front + v].map(|i| shade[i]);
    let [left, right, below, above] = sides;
    let corner = |a: u16, b: u16, diagonal: usize| {
        let seen = if a | b == 0 { 0 } else { shade[diagonal] };
        shade[front] + a + b + seen
    };
    [
        corner(left, below, front - u - v),
        corner(right, below, front + u - v),
        corner(right, above, front + u + v),
        corner(left, above, front - u + v),
    ]
}

/// Ambient occlusion and light from the sum of what is around each corner, see [`shade_of`]. No
/// sum may be zero.
#[inline]
pub(crate) fn pack(sums: [u16; 4]) -> (u32, u32) {
    let mut ao = 0;
    let mut light = [0; 4];
    for (k, sum) in sums.into_iter().enumerate() {
        // At least one: a face that looks into a solid voxel is not visible.
        let count = usize::from(sum >> COUNT_SHIFT);
        ao |= (count as u32 - 1) << (2 * k);
        let mean = |shift| MEAN[count][usize::from(sum >> shift & SUM_MASK)];
        light[k] = Light::new(mean(SKY_SHIFT), mean(0)).0;
    }
    (ao, u32::from_le_bytes(light))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transposing_swaps_rows_and_bits() {
        let rows: [u32; SIZE] =
            std::array::from_fn(|i| (i as u32 + 1).wrapping_mul(0x9E37_79B9).rotate_left(7));
        let mut turned = rows;
        transpose(&mut turned);
        for (k, row) in rows.iter().enumerate() {
            for (i, column) in turned.iter().enumerate() {
                assert_eq!(row >> i & 1, column >> k & 1, "row {k}, bit {i}");
            }
        }
    }
}
