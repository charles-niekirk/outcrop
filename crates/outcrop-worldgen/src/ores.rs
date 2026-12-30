//! Veins of ore.
//!
//! A vein starts in one column and may reach into the next. Which blocks it has follows from the
//! seed, the name of its ore, the column it starts in and its number there, and from nothing that
//! is in the world. So every column works out the veins of the 3×3 around it for itself, and takes
//! the blocks that fall into it.

use std::sync::Arc;

use outcrop_content::{Content, MAX_VEIN_SIZE, OreProps, VeinHeight};
use outcrop_types::{
    BlockState, ColumnPos, LocalPos, MAX_Y, MIN_Y, SECTION_SIZE, SECTION_VOLUME,
    SECTIONS_PER_COLUMN,
};
use outcrop_world::Section;

use crate::noise::Seeds;

/// The stream of the world's seed that veins are drawn from. It is part of the world.
const STREAM: u64 = 24;

#[derive(Debug)]
pub struct Ores {
    seed: u64,
    content: Arc<Content>,
    /// By ore: from its name, so that another ore in a pack does not move the veins of this one.
    salts: Vec<u64>,
}

/// The blocks of all veins that fall into one column.
pub struct ColumnVeins<'a> {
    content: &'a Content,
    /// By section: the index of the block there and the number of the ore, in the order in which
    /// they are placed.
    sections: [Vec<(u16, u8)>; SECTIONS_PER_COLUMN],
}

impl Ores {
    pub fn new(seed: u64, content: Arc<Content>) -> Self {
        let salts = content.ores.iter().map(|(name, _)| salt(name)).collect();
        Self {
            seed,
            content,
            salts,
        }
    }

    pub fn column(&self, pos: ColumnPos) -> ColumnVeins<'_> {
        let mut sections: [Vec<(u16, u8)>; SECTIONS_PER_COLUMN] =
            std::array::from_fn(|_| Vec::new());
        let mut vein = [[0; 3]; MAX_VEIN_SIZE as usize];
        // Ores first: every column places two that meet in the same order.
        for (number, ((_, ore), &salt)) in self.content.ores.iter().zip(&self.salts).enumerate() {
            for (dz, dx) in (-1..=1).flat_map(|z| (-1..=1).map(move |x| (z, x))) {
                let origin = ColumnPos::new(pos.x.wrapping_add(dx), pos.z.wrapping_add(dz));
                let mut column = Dice::column(self.seed, salt, origin);
                for i in 0..count(ore.veins, &mut column) {
                    let mut dice = Dice::column(self.seed, salt ^ (u64::from(i) + 1), origin);
                    // Relative to this column.
                    let start = [
                        dx * SECTION_SIZE + dice.below(SECTION_SIZE as u32) as i32,
                        height(ore.height, dice.share()),
                        dz * SECTION_SIZE + dice.below(SECTION_SIZE as u32) as i32,
                    ];
                    let reach = i32::from(ore.size) - 1;
                    let near = |v: i32| v >= -reach && v < SECTION_SIZE + reach;
                    if !(near(start[0]) && near(start[2])) {
                        continue;
                    }
                    for &[x, y, z] in grow(start, ore, &mut dice, &mut vein) {
                        let inside = 0..SECTION_SIZE;
                        if !(inside.contains(&x) && inside.contains(&z))
                            || !(MIN_Y..MAX_Y).contains(&y)
                        {
                            continue;
                        }
                        let above = (y - MIN_Y) as usize;
                        let size = SECTION_SIZE as usize;
                        let index = (above % size * size + z as usize) * size + x as usize;
                        sections[above / size].push((index as u16, number as u8));
                    }
                }
            }
        }
        ColumnVeins {
            content: &self.content,
            sections,
        }
    }
}

impl ColumnVeins<'_> {
    /// Whether [`place`](Self::place) would change anything in this section: whether any block of
    /// a vein hits its host rock there.
    pub fn changes(&self, section: usize, of: &Section) -> bool {
        self.sections[section].iter().any(|&(index, ore)| {
            let at = LocalPos::from_index(usize::from(index));
            let ore = self.content.ores.get(usize::from(ore));
            ore.zip(at).is_some_and(|(ore, at)| of.get(at) == ore.host)
        })
    }

    /// Puts the ore into the host rock of a section.
    pub fn place(&self, section: usize, blocks: &mut [BlockState; SECTION_VOLUME]) {
        for &(index, ore) in &self.sections[section] {
            let (Some(block), Some(ore)) = (
                blocks.get_mut(usize::from(index)),
                self.content.ores.get(usize::from(ore)),
            ) else {
                continue;
            };
            if *block == ore.host {
                *block = ore.block;
            }
        }
    }
}

/// How many veins start in one column.
fn count(veins: f32, dice: &mut Dice) -> u32 {
    let whole = veins as u32;
    whole + u32::from(dice.share() < veins - whole as f32)
}

/// A height from the triangle of an ore, by a number from 0 to 1.
fn height(height: VeinHeight, share: f32) -> i32 {
    let [min, peak, max] = [height.min, height.peak, height.max].map(f64::from);
    let share = f64::from(share);
    let width = max - min;
    let y = if share * width < peak - min {
        min + (share * width * (peak - min)).sqrt()
    } else {
        max - ((1.0 - share) * width * (max - peak)).sqrt()
    };
    y.floor() as i32
}

/// A clump of `ore.size` blocks: again and again, the neighbour of a block that is already in it.
fn grow<'a>(
    start: [i32; 3],
    ore: &OreProps,
    dice: &mut Dice,
    vein: &'a mut [[i32; 3]; MAX_VEIN_SIZE as usize],
) -> &'a [[i32; 3]] {
    let size = usize::from(ore.size.min(MAX_VEIN_SIZE));
    vein[0] = start;
    let mut len = 1;
    // Bounded, though a free neighbour is hit long before.
    for _ in 0..size * 8 {
        if len == size {
            break;
        }
        let mut next = vein[dice.below(len as u32) as usize];
        let step = dice.below(6);
        next[(step / 2) as usize] += if step.is_multiple_of(2) { -1 } else { 1 };
        if !vein[..len].contains(&next) {
            vein[len] = next;
            len += 1;
        }
    }
    &vein[..len]
}

/// FNV-1a.
fn salt(name: &str) -> u64 {
    name.bytes().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    })
}

/// Random numbers for one thing in one column.
struct Dice(Seeds);

impl Dice {
    fn column(seed: u64, salt: u64, pos: ColumnPos) -> Self {
        let place = u64::from(pos.x as u32) | u64::from(pos.z as u32) << 32;
        // The world's part is mixed before the place joins it, so that seeds do not just shift
        // veins around.
        let world = Seeds::new(seed, STREAM).next();
        Self(Seeds::new(world ^ place, salt))
    }

    /// From 0 up to but not including `n`.
    fn below(&mut self, n: u32) -> u32 {
        (((self.0.next() >> 32) * u64::from(n)) >> 32) as u32
    }

    /// From 0 up to but not including 1.
    fn share(&mut self) -> f32 {
        (self.0.next() >> 40) as f32 / (1_u32 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerrainGenerator;
    use crate::density::tests::content;
    use outcrop_types::{BlockPos, COLUMN_AREA};
    use std::collections::HashMap;

    /// The ore of every place near a square of columns, the slow way: every vein of every column
    /// around, in world coordinates, and where two meet the first stays.
    fn all_veins(ores: &Ores, first: ColumnPos, edge: i32) -> HashMap<[i32; 3], usize> {
        let mut found = HashMap::new();
        let mut vein = [[0; 3]; MAX_VEIN_SIZE as usize];
        // Two columns further than any vein reaches.
        let around = -3..edge + 3;
        for (number, (name, ore)) in ores.content.ores.iter().enumerate() {
            for dz in around.clone() {
                for dx in around.clone() {
                    let origin = first.offset(dx, dz);
                    let salt = salt(name);
                    let mut column = Dice::column(ores.seed, salt, origin);
                    for i in 0..count(ore.veins, &mut column) {
                        let mut dice = Dice::column(ores.seed, salt ^ (u64::from(i) + 1), origin);
                        let start = [
                            origin.x * SECTION_SIZE + dice.below(SECTION_SIZE as u32) as i32,
                            height(ore.height, dice.share()),
                            origin.z * SECTION_SIZE + dice.below(SECTION_SIZE as u32) as i32,
                        ];
                        for &at in grow(start, ore, &mut dice, &mut vein) {
                            found.entry(at).or_insert(number);
                        }
                    }
                }
            }
        }
        found
    }

    /// Each block of a column is what the surface made it, unless a vein has it and it is host
    /// rock, or a cave took it. So veins that cross a border are whole on both sides.
    #[test]
    fn every_ore_block_follows_from_its_position() {
        let content = content();
        let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
        let ores: Vec<_> = content.ores.iter().collect();
        let lava = content.blocks.state("lava").unwrap();
        let mut counts = vec![0; ores.len()];
        // Ore blocks of veins that start in another column.
        let mut crossed = 0;
        for first in [
            ColumnPos::new(0, 0),
            ColumnPos::new(-29, -14),
            ColumnPos::new(-60_000, 80_000),
        ] {
            let veins = all_veins(&generator.ores, first, 2);
            let own = all_veins_of(&generator.ores, first, 2);
            for pos in [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, z)| first.offset(x, z)) {
                // Before anything stands on it.
                let column = generator.terrain(pos);
                let plain = generator.surface_only(pos);
                let origin = pos.section(0).origin();
                for i in 0..COLUMN_AREA as i32 {
                    let (x, z) = (origin.x + i % SECTION_SIZE, origin.z + i / SECTION_SIZE);
                    for y in MIN_Y..MAX_Y {
                        let at = BlockPos::new(x, y, z);
                        let (got, before) = (column.get(at), plain.get(at));
                        // Caves are `caves`' to test.
                        if (got.is_air() || got == lava) && got != before {
                            continue;
                        }
                        let vein = veins.get(&[x, y, z]).map(|&n| (n, ores[n].1));
                        match vein {
                            Some((number, ore)) if before == ore.host => {
                                assert_eq!(got, ore.block, "{at:?}");
                                counts[number] += 1;
                                crossed += usize::from(!own.contains_key(&(pos, [x, y, z])));
                            }
                            _ => assert_eq!(got, before, "{at:?}"),
                        }
                    }
                }
            }
        }
        assert!(counts.iter().all(|&count| count > 100), "{counts:?}");
        assert!(crossed > 150, "{crossed}");
    }

    /// The places of veins by the column they start in.
    fn all_veins_of(
        ores: &Ores,
        first: ColumnPos,
        edge: i32,
    ) -> HashMap<(ColumnPos, [i32; 3]), ()> {
        let mut found = HashMap::new();
        for dz in 0..edge {
            for dx in 0..edge {
                let origin = first.offset(dx, dz);
                for (name, ore) in ores.content.ores.iter() {
                    let salt = salt(name);
                    let mut column = Dice::column(ores.seed, salt, origin);
                    let mut vein = [[0; 3]; MAX_VEIN_SIZE as usize];
                    for i in 0..count(ore.veins, &mut column) {
                        let mut dice = Dice::column(ores.seed, salt ^ (u64::from(i) + 1), origin);
                        let start = [
                            origin.x * SECTION_SIZE + dice.below(SECTION_SIZE as u32) as i32,
                            height(ore.height, dice.share()),
                            origin.z * SECTION_SIZE + dice.below(SECTION_SIZE as u32) as i32,
                        ];
                        for &at in grow(start, ore, &mut dice, &mut vein) {
                            found.insert((origin, at), ());
                        }
                    }
                }
            }
        }
        found
    }

    #[test]
    fn a_vein_is_a_clump_of_its_size() {
        let content = content();
        let mut vein = [[0; 3]; MAX_VEIN_SIZE as usize];
        let (_, ore) = content.ores.iter().next().unwrap();
        for size in [1, 2, 14, MAX_VEIN_SIZE] {
            let ore = OreProps { size, ..*ore };
            for i in 0..200 {
                let mut dice = Dice::column(i, 7, ColumnPos::new(-3, 9));
                let blocks = grow([0; 3], &ore, &mut dice, &mut vein);
                assert_eq!(blocks.len(), usize::from(size));
                for (n, a) in blocks.iter().enumerate() {
                    assert!(!blocks[..n].contains(a), "twice: {a:?}");
                    let joined = blocks[..n]
                        .iter()
                        .any(|b| (0..3).map(|i| a[i].abs_diff(b[i])).sum::<u32>() == 1);
                    assert!(n == 0 || joined, "apart: {a:?} of {blocks:?}");
                    assert!(a.iter().all(|v| v.abs() < i32::from(size)));
                }
            }
        }
    }

    #[test]
    fn heights_follow_the_triangle() {
        let triangle = VeinHeight {
            min: -16,
            peak: 48,
            max: 112,
        };
        let at = |share| height(triangle, share);
        assert_eq!([at(0.0), at(0.5), at(0.999_999)], [-16, 48, 111]);
        // Half of all lie below the peak of an even triangle, an eighth in its first quarter.
        let below = |y| (0..10_000).filter(|&i| at(i as f32 / 10_000.0) < y).count();
        assert!(below(48).abs_diff(5_000) <= 1, "{}", below(48));
        assert!(below(16).abs_diff(1_250) <= 1, "{}", below(16));
        // A peak at an end.
        let falling = VeinHeight {
            peak: -16,
            ..triangle
        };
        assert_eq!(height(falling, 0.0), -16);
        let rising = VeinHeight {
            peak: 112,
            ..triangle
        };
        assert_eq!(height(rising, 0.0), -16);
    }
}
