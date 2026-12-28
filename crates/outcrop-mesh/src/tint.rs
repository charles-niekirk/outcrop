//! The numbers of the colours that grass, leaves and water take on in each block column.

use outcrop_content::{BiomeTints, BlockRegistry, Tint};
use outcrop_types::BiomeId;
use outcrop_world::Section;

use crate::Neighbourhood;
use crate::mesher::{SIZE, boxed};

/// How many block columns further on a biome still shows: colours are the mean of 5×5.
const REACH: usize = 2;
const WIDTH: usize = 2 * REACH + 1;
const COUNT: u32 = (WIDTH * WIDTH) as u32;
/// A section with that much of its neighbours on each side.
const WIDE: usize = SIZE + 2 * REACH;
const KINDS: usize = Tint::Lava as usize + 1;
const BY_BIOME: [Tint; 3] = [Tint::Grass, Tint::Foliage, Tint::Water];
/// Must be a power of two. Between two biomes there are 25 steps for each kind.
const MEMO: usize = 128;

/// A sum of colours, and the number of their mean.
type Known = Option<([u32; 3], u8)>;

/// See [`Tints::at`]. Kept from section to section for its memory only.
pub(crate) struct Tints {
    /// By kind and block column, in `z`, `x` order.
    numbers: Box<[[u8; SIZE * SIZE]; KINDS]>,
    biomes: Box<[BiomeId; WIDE * WIDE]>,
    /// The sums of 5 colours along `x`, of all rows.
    rows: Box<[[u32; 3]; SIZE * WIDE]>,
    /// Finding the nearest colour is slow, and there are few different ones in a section.
    memo: Box<[Known; MEMO]>,
}

impl Default for Tints {
    fn default() -> Self {
        Self {
            numbers: boxed([0; SIZE * SIZE]),
            biomes: boxed(BiomeId::UNKNOWN),
            rows: boxed([0; 3]),
            memo: boxed(None),
        }
    }
}

impl Tints {
    /// Works out the numbers of all kinds that the section may have.
    ///
    /// They depend on nothing but the biomes in reach of each block column. So two sections agree
    /// on what lies at their border, whichever of them is meshed first.
    pub fn fill(&mut self, around: &Neighbourhood, section: &Section, registry: &BlockRegistry) {
        for (number, numbers) in (0..).zip(self.numbers.iter_mut()) {
            numbers.fill(number);
        }
        let Some(biomes) = around.biomes() else {
            return;
        };
        let used = BY_BIOME.map(|tint| section.may_contain(|s| registry.props(s).tint == tint));
        if used == [false; 3] {
            return;
        }
        for (i, id) in self.biomes.iter_mut().enumerate() {
            // Counted from the lowest corner of the lowest neighbour.
            let [x, z] = [i % WIDE, i / WIDE].map(|c| c + SIZE - REACH);
            let ids = &biomes.ids[z / SIZE * 3 + x / SIZE];
            let id_of = ids.get(z % SIZE * SIZE + x % SIZE);
            *id = id_of.copied().unwrap_or(BiomeId::UNKNOWN);
        }
        let first = self.biomes[0];
        let uniform = self.biomes.iter().all(|&id| id == first);
        for tint in BY_BIOME
            .into_iter()
            .zip(used)
            .filter_map(|(t, u)| u.then_some(t))
        {
            if uniform {
                self.numbers[tint as usize].fill(biomes.tints.number(tint, first));
            } else {
                self.blend(tint, &biomes.tints);
            }
        }
    }

    fn blend(&mut self, tint: Tint, tints: &BiomeTints) {
        let add = |mut sum: [u32; 3], other: [u32; 3]| {
            sum.iter_mut().zip(other).for_each(|(a, b)| *a += b);
            sum
        };
        let (rows, _) = self.rows.as_chunks_mut::<SIZE>();
        let (biomes, _) = self.biomes.as_chunks::<WIDE>();
        for (sums, ids) in rows.iter_mut().zip(biomes) {
            let colours = ids.map(|id| tints.colour(tint, id).map(u32::from));
            for (sum, colours) in sums.iter_mut().zip(colours.windows(WIDTH)) {
                *sum = colours.iter().copied().fold([0; 3], add);
            }
        }
        // Of this content, as another call may bring another.
        self.memo.fill(None);
        for (i, number) in self.numbers[tint as usize].iter_mut().enumerate() {
            let (x, z) = (i % SIZE, i / SIZE);
            let window = rows[z..z + WIDTH].iter().map(|row| row[x]);
            let sum = window.fold([0; 3], add);
            let [r, g, b] = sum;
            let known = &mut self.memo[(r + 5 * g + 23 * b) as usize % MEMO];
            *number = match *known {
                Some((of, number)) if of == sum => number,
                _ => {
                    let number = tints.blended(sum, COUNT);
                    *known = Some((sum, number));
                    number
                }
            };
        }
    }

    /// The number in the palette for a block with this tint, by its place in the section.
    #[inline]
    pub fn at(&self, tint: Tint, x: usize, z: usize) -> u8 {
        self.numbers[tint as usize][z * SIZE + x]
    }
}
