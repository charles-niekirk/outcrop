//! Light for a whole column at once.
//!
//! Voxels are bits, and a row of 64 of them is one word. The light floods level by level, from 15
//! down to 1: all voxels that reach a level are found together, and pass on what is left. So the
//! work depends on how many layers have light that is not simply open sky, and hardly on how many
//! voxels do.

use std::cell::RefCell;
use std::sync::Arc;

use outcrop_content::BlockRegistry;
use outcrop_types::{BlockState, COLUMN_AREA, SECTION_SIZE, SECTION_VOLUME, SECTIONS_PER_COLUMN};

use super::{REACH, fill_traits, loss};
use crate::{Column, Light, LightSection};

const SIZE: usize = SECTION_SIZE as usize;
/// The column and [`MARGIN`] voxels on each side, which is one word.
const WIDTH: usize = u64::BITS as usize;
const MARGIN: usize = (WIDTH - SIZE) / 2;
const _: () = assert!(MARGIN >= REACH as usize);

const LEVELS: usize = Light::MAX as usize + 1;
/// Bits per channel.
const CHANNEL: usize = 4;

/// A set of voxels in one layer. Rows run along `x`, lowest bit first.
type Layer = [u64; WIDTH];
const EMPTY: Layer = [0; WIDTH];
/// The same for the column alone.
type Rows = [u32; SIZE];
/// Voxels by level, each with its layer, its row and the bits in it.
type Emitters = [Vec<(u16, u8, u64)>; LEVELS];

/// Lights the column in the middle of `neighbours`, which are in `z`, `x` order. All 9 need their
/// final blocks, and no light. A function of the blocks alone.
///
/// Sections in the dark or under open sky come back uniform, and share their memory.
pub fn light_column(
    neighbours: &[&Column; 9],
    blocks: &BlockRegistry,
) -> [Arc<LightSection>; SECTIONS_PER_COLUMN] {
    thread_local! {
        /// Up to 3 MB for a world with blocks up to the top.
        static SCRATCH: RefCell<Scratch> = RefCell::default();
    }
    SCRATCH.with_borrow_mut(|scratch| scratch.light(neighbours, blocks))
}

#[derive(Default)]
struct Scratch {
    traits: Vec<u8>,
    /// The traits of each voxel of a section.
    voxels: Vec<u8>,
    /// Layers in use: up to the highest block that light notices, and a bit of air.
    height: usize,
    /// Voxels that sky light falls through.
    clear: Vec<Layer>,
    /// By what entering costs, those voxels. Empty for a cost that does not occur. Opaque voxels
    /// are in none.
    costs: [Vec<Layer>; LEVELS],
    /// By emission.
    emitters: Emitters,
    flood: Flood,
    /// The light of the column, one plane per bit of [`Light`].
    planes: [Vec<Rows>; 2 * CHANNEL],
}

#[derive(Default)]
struct Flood {
    /// What was reached at a higher level.
    done: Vec<Layer>,
    /// What this level reaches, valid in `active` layers.
    reached: Vec<Layer>,
    active: Vec<u16>,
    /// What later levels will reach at least, as a ring: only as many levels as the highest cost.
    pending: Vec<Pending>,
}

#[derive(Default)]
struct Pending {
    layers: Vec<Layer>,
    /// The layers that are not empty.
    used: Vec<bool>,
}

fn reset<T: Clone>(values: &mut Vec<T>, len: usize, value: T) {
    values.clear();
    values.resize(len, value);
}

impl Scratch {
    fn light(
        &mut self,
        neighbours: &[&Column; 9],
        blocks: &BlockRegistry,
    ) -> [Arc<LightSection>; SECTIONS_PER_COLUMN] {
        fill_traits(blocks, &mut self.traits);
        self.read_blocks(neighbours);
        for plane in &mut self.planes {
            reset(plane, self.height, [0; SIZE]);
        }
        let (block_planes, sky_planes) = self.planes.split_at_mut(CHANNEL);
        let shape = Shape {
            clear: &self.clear,
            costs: &self.costs,
        };
        self.flood.run(&shape, None, sky_planes);
        if self.emitters.iter().any(|level| !level.is_empty()) {
            self.flood.run(&shape, Some(&self.emitters), block_planes);
        }

        let open = Arc::new(LightSection::uniform(Light::FULL_SKY));
        let dark = Arc::new(LightSection::uniform(Light::DARK));
        std::array::from_fn(|i| {
            if i * SIZE >= self.height {
                return Arc::clone(&open);
            }
            match self.section(i) {
                light if light == *open => Arc::clone(&open),
                light if light == *dark => Arc::clone(&dark),
                light => Arc::new(light),
            }
        })
    }

    /// Sorts the voxels by what they do to light.
    fn read_blocks(&mut self, neighbours: &[&Column; 9]) {
        let traits_of = |state: BlockState| self.traits.get(state.index()).copied().unwrap_or(0);
        let highest = |test: &dyn Fn(BlockState) -> bool| {
            let sections = (0..SECTIONS_PER_COLUMN).rev();
            let mut sections =
                sections.filter(|&i| neighbours.iter().any(|c| c.sections[i].may_contain(test)));
            sections.next().map_or(0, |i| i + 1)
        };
        // Light that is given off rises into the air above.
        let sections = highest(&|state| traits_of(state) & 15 != 0)
            .max(highest(&|state| traits_of(state) >> 4 != 0) + 1)
            .min(SECTIONS_PER_COLUMN);
        self.height = sections * SIZE;
        reset(&mut self.clear, self.height, EMPTY);
        self.costs.iter_mut().for_each(Vec::clear);
        self.costs[1].resize(self.height, EMPTY);
        self.emitters.iter_mut().for_each(Vec::clear);
        self.voxels.resize(SECTION_VOLUME, 0);

        for (n, column) in neighbours.iter().enumerate() {
            let (cx, cz) = (n % 3, n / 3);
            // The rows of the column that are in the window, and where they start in it.
            let rows = match cz {
                0 => SIZE - MARGIN..SIZE,
                1 => 0..SIZE,
                _ => 0..MARGIN,
            };
            for (i, section) in column.sections[..sections].iter().enumerate() {
                let uniform = section.as_uniform().map(traits_of);
                if uniform == Some(OPAQUE) {
                    continue;
                }
                if uniform.is_none() {
                    let voxels = self.voxels.first_chunk_mut().expect("resized above");
                    section.map_to(traits_of, voxels);
                }
                for y in 0..SIZE {
                    for z in rows.clone() {
                        // Puts the bits of a row where the column lies in the window.
                        let place = |bits: u32| (u128::from(bits) << (cx * SIZE) >> MARGIN) as u64;
                        let mut add = |traits: u8, bits: u32| {
                            if traits == OPAQUE {
                                return;
                            }
                            let bits = place(bits);
                            let layer = i * SIZE + y;
                            let row = cz * SIZE + z - MARGIN;
                            let (emission, filter) = (traits >> 4, traits & 15);
                            if filter == 0 {
                                self.clear[layer][row] |= bits;
                            }
                            if filter < 15 {
                                let cost = &mut self.costs[usize::from(loss(filter))];
                                if cost.is_empty() {
                                    cost.resize(self.height, EMPTY);
                                }
                                cost[layer][row] |= bits;
                            }
                            if emission != 0 && bits != 0 {
                                let emitters = &mut self.emitters[usize::from(emission)];
                                emitters.push((layer as u16, row as u8, bits));
                            }
                        };
                        if let Some(traits) = uniform {
                            add(traits, u32::MAX);
                            continue;
                        }
                        let start = y * COLUMN_AREA + z * SIZE;
                        let row: &[u8; SIZE] = self.voxels[start..]
                            .first_chunk()
                            .expect("inside a section");
                        let mut left = u32::MAX;
                        while left != 0 {
                            let traits = row[left.trailing_zeros() as usize];
                            let bits = equal_bytes(row, traits);
                            add(traits, bits);
                            left &= !bits;
                        }
                    }
                }
            }
        }
    }

    /// Turns the planes of one section into bytes.
    fn section(&self, index: usize) -> LightSection {
        let planes: [&[Rows]; 2 * CHANNEL] =
            std::array::from_fn(|bit| &self.planes[bit][index * SIZE..][..SIZE]);
        let all = |plane: &[Rows], rows: Rows| plane.iter().all(|layer| *layer == rows);
        let (block, sky) = planes.split_at(CHANNEL);
        if block.iter().all(|plane| all(plane, [0; SIZE])) {
            if sky.iter().all(|plane| all(plane, [0; SIZE])) {
                return LightSection::uniform(Light::DARK);
            }
            if sky.iter().all(|plane| all(plane, [u32::MAX; SIZE])) {
                return LightSection::uniform(Light::FULL_SKY);
            }
        }
        let mut lights = [Light::DARK; SECTION_VOLUME];
        for (i, row) in lights.as_chunks_mut::<SIZE>().0.iter_mut().enumerate() {
            let words: [u32; 2 * CHANNEL] =
                std::array::from_fn(|bit| planes[bit][i / SIZE][i % SIZE]);
            for (at, eight) in row.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                let bytes = (0..).zip(words).fold(0, |bytes, (bit, word)| {
                    bytes | SPREAD[(word >> (8 * at)) as usize & 0xFF] << bit
                });
                *eight = bytes.to_le_bytes().map(Light);
            }
        }
        LightSection::from_lights(&lights)
    }
}

/// The traits of most blocks: no light comes in or out.
const OPAQUE: u8 = 15;

/// A bit for each byte that is `value`. Eight at a time, without a branch.
fn equal_bytes(bytes: &[u8; SIZE], value: u8) -> u32 {
    const LOW: u64 = 0x0101_0101_0101_0101;
    const REST: u64 = 0x7F * LOW;
    let mut found = 0;
    for (i, eight) in bytes.as_chunks::<8>().0.iter().enumerate() {
        let differs = u64::from_le_bytes(*eight) ^ (LOW * u64::from(value));
        // The top bit of each byte, set if any bit of it is.
        let differs = ((differs & REST) + REST) | differs;
        let equal = !differs >> 7 & LOW;
        // Moves the bit of byte `n` to bit `56 + n`.
        found |= ((equal.wrapping_mul(0x0102_0408_1020_4080) >> 56) as u32) << (8 * i);
    }
    found
}

/// Each bit of a byte in a byte of its own.
const SPREAD: [u64; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut bit = 0;
        while bit < 8 {
            table[i] |= ((i as u64 >> bit) & 1) << (8 * bit);
            bit += 1;
        }
        i += 1;
    }
    table
};

/// What light runs into.
struct Shape<'a> {
    clear: &'a [Layer],
    costs: &'a [Vec<Layer>; LEVELS],
}

impl Flood {
    /// Light from `emitters`, or from the sky if there are none. Adds each level that a voxel of
    /// the column reaches to `planes`, one per bit.
    fn run(&mut self, shape: &Shape<'_>, emitters: Option<&Emitters>, planes: &mut [Vec<Rows>]) {
        let height = shape.clear.len();
        if height == 0 {
            return;
        }
        reset(&mut self.done, height, EMPTY);
        reset(&mut self.reached, height, EMPTY);
        let costs = || (1..).zip(&shape.costs[1..]).filter(|(_, c)| !c.is_empty());
        let ring = 1 + costs().map(|(cost, _)| cost).max().unwrap_or(1);
        if self.pending.len() < ring {
            self.pending.resize_with(ring, Pending::default);
        }
        for pending in &mut self.pending[..ring] {
            reset(&mut pending.layers, height, EMPTY);
            reset(&mut pending.used, height, false);
        }

        if emitters.is_none() {
            // The open sky above also shines into blocks that filter. Clear ones follow below.
            for (cost, voxels) in costs().take_while(|&(cost, _)| cost < LEVELS - 1) {
                let next = &mut self.pending[(LEVELS - 1 - cost) % ring];
                next.layers[height - 1] = voxels[height - 1];
                next.used[height - 1] = true;
            }
        }
        for level in (1..LEVELS).rev() {
            let now = &mut self.pending[level % ring];
            for &(layer, row, bits) in emitters.map_or(&[][..], |all| &all[level]) {
                now.layers[usize::from(layer)][usize::from(row)] |= bits;
                now.used[usize::from(layer)] = true;
            }
            // From the top, so that sky light falls all the way in one go.
            let mut falling = match emitters {
                None if level == LEVELS - 1 => Some([u64::MAX; WIDTH]),
                _ => None,
            };
            self.active.clear();
            for y in (0..height).rev() {
                if !now.used[y] && falling.is_none() {
                    continue;
                }
                let fallen = falling.unwrap_or(EMPTY);
                let (waiting, done) = (&mut now.layers[y], &mut self.done[y]);
                let (reached, clear) = (&mut self.reached[y], &shape.clear[y]);
                let mut any = 0;
                for z in 0..WIDTH {
                    let new = (waiting[z] | fallen[z] & clear[z]) & !done[z];
                    done[z] |= new;
                    reached[z] = new;
                    any |= new;
                    waiting[z] = 0;
                }
                now.used[y] = false;
                falling = (any != 0 && emitters.is_none()).then_some(*reached);
                if any != 0 {
                    self.active.push(y as u16);
                    for (bit, plane) in planes.iter_mut().enumerate() {
                        if level >> bit & 1 == 1 {
                            let rows = &reached[MARGIN..MARGIN + SIZE];
                            for (out, &row) in plane[y].iter_mut().zip(rows) {
                                *out |= (row >> MARGIN) as u32;
                            }
                        }
                    }
                }
            }

            for &y in &self.active {
                let y = usize::from(y);
                let from = &self.reached[y];
                let mut beside = [0; WIDTH];
                for z in 0..WIDTH {
                    let north = if z > 0 { from[z - 1] } else { 0 };
                    let south = if z + 1 < WIDTH { from[z + 1] } else { 0 };
                    beside[z] = from[z] << 1 | from[z] >> 1 | north | south;
                }
                let above = (y + 1 < height).then_some((y + 1, from));
                let below = y.checked_sub(1).map(|y| (y, from));
                let targets = [Some((y, &beside)), above, below];
                for (to, light) in targets.into_iter().flatten() {
                    let done = &self.done[to];
                    for (cost, voxels) in costs().take_while(|&(cost, _)| cost < level) {
                        let next = &mut self.pending[(level - cost) % ring];
                        let mut any = 0;
                        for z in 0..WIDTH {
                            let new = light[z] & voxels[to][z] & !done[z];
                            next.layers[to][z] |= new;
                            any |= new;
                        }
                        next.used[to] |= any != 0;
                    }
                }
            }
        }
    }
}
