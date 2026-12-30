//! Deterministic terrain generation: a pure function of seed and position.
//!
//! A column goes through internal stages:
//!
//! 1. **Terrain** depends on the column's position alone. 2D climate fields give a base height
//!    and a roughness (`climate`), and the biome (`biome`). 3D noise breaks the ground up into a
//!    density (`density`), from which small rocks that hang in the air are taken away
//!    (`floating`). The surface rules of the biomes choose the blocks (`surface`). Then caves are
//!    taken out (`caves`) and ore is put into the rock that is left (`ores`). Finished columns
//!    stay in a bounded cache.
//! 2. **Features** reads the terrain of the 3×3 columns around it, never their features. Trees,
//!    boulders, plants and ruins are worked out for all nine, and the column takes the blocks that
//!    fall into it (`features`).
//!
//! Every machine must compute the same bits, so this crate uses `+ - * /`, `sqrt` and `libm`
//! only. `tests/determinism.rs` compares hashes between systems.

mod biome;
mod cache;
mod caves;
mod climate;
mod density;
mod features;
mod floating;
mod noise;
mod ores;
mod spline;
mod surface;

use std::cell::OnceCell;
use std::sync::Arc;

use outcrop_content::Content;
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{
    BiomeId, BlockPos, BlockState, COLUMN_AREA, ColumnPos, Error, MIN_Y, Result, SEA_LEVEL,
    SECTION_SIZE, SECTION_VOLUME, SECTIONS_PER_COLUMN,
};
use outcrop_world::{Column, ColumnStage, Section};

use cache::StageCache;
use caves::Caves;
use density::{Density, Terrain};
use features::Features;
use ores::Ores;
use surface::Surface;

/// Raise it with every change that gives a seed different terrain.
const VERSION: u32 = 4;

/// How far below the ground to look for caves under a place to start, in blocks.
const SPAWN_GROUND: i32 = 6;

/// How far from the origin to look for a place to start, in columns.
const SPAWN_SEARCH: i32 = 128;

/// Generates endless terrain from a seed.
///
/// Shared by all worker threads. The cache is the only mutable state and never changes a result.
#[derive(Debug)]
pub struct TerrainGenerator {
    content: Arc<Content>,
    terrain: Terrain,
    surface: Surface,
    caves: Caves,
    ores: Ores,
    features: Features,
    /// All air. Columns start as a clone, so that they share their empty sections.
    empty: Column,
    /// Columns at stage `Terrain`.
    finished: StageCache<Arc<Column>>,
}

impl TerrainGenerator {
    /// Fails if no pack has a biome.
    pub fn new(seed: u64, content: Arc<Content>) -> Result<Self> {
        if content.biomes.is_empty() {
            return Err(Error::Content {
                file: "data/biomes".into(),
                message: "terrain needs a biome, and no pack defines one".into(),
            });
        }
        Ok(Self {
            terrain: Terrain::new(seed, Arc::clone(&content)),
            surface: Surface::new(seed, Arc::clone(&content)),
            caves: Caves::new(seed),
            ores: Ores::new(seed, Arc::clone(&content)),
            features: Features::new(seed, Arc::clone(&content)),
            content,
            empty: Column::empty(ColumnPos::default()),
            finished: StageCache::new(),
        })
    }

    /// The column at stage `Terrain`, from the cache if it is there.
    fn terrain(&self, pos: ColumnPos) -> Arc<Column> {
        self.finished
            .get_or_make(pos, || Arc::new(self.make_terrain(pos)))
    }

    fn make_terrain(&self, pos: ColumnPos) -> Column {
        let (mut column, density) = self.make_surface(pos);
        self.dig(&mut column, &density);
        self.finish(&mut column);
        column
    }

    /// The column as the surface rules leave it, with no caves, no ores and no features.
    ///
    /// For tests and tools, which compare it with what [`generate`](ColumnGenerator::generate)
    /// gives. Not cached.
    #[doc(hidden)]
    pub fn surface_only(&self, pos: ColumnPos) -> Column {
        let (mut column, _) = self.make_surface(pos);
        self.finish(&mut column);
        column.stage = ColumnStage::Features;
        column
    }

    /// Biomes and the ground as the surface rules make it. Heights are not set yet.
    fn make_surface(&self, pos: ColumnPos) -> (Column, Density) {
        let mut column = self.empty.clone();
        column.pos = pos;
        column.stage = ColumnStage::Terrain;

        let land = self.terrain.land.column(pos);
        column.biomes_mut().copy_from_slice(&land.biomes);
        let density = self.terrain.density(pos, &land);
        // Sections with a chance of anything but deep rock or air.
        let deep = self.surface.deep(&land.biomes);
        let first = match deep {
            Some(_) => section_of(density.solid_below() - Surface::DEPTH),
            None => 0,
        };
        let last = section_of((density.open_from() - 1).max(SEA_LEVEL));

        if let Some(deep) = deep {
            column.sections[..first].clone_from_slice(&deep[..first]);
        }
        let mut walk = (self.surface).walk(pos, &land.biomes, &land.shore, &density);
        let mut solid = [false; COLUMN_AREA];
        let mut blocks = [BlockState::AIR; SECTION_VOLUME];
        for i in (first..=last.min(SECTIONS_PER_COLUMN - 1)).rev() {
            let bottom = MIN_Y + i as i32 * SECTION_SIZE;
            let layers = blocks.as_chunks_mut::<COLUMN_AREA>().0.iter_mut();
            for (y, layer) in (bottom..bottom + SECTION_SIZE).zip(layers).rev() {
                density.solid(y, &mut solid);
                walk.layer(y, &solid, layer);
            }
            column.sections[i] = Arc::new(Section::from_blocks(&blocks));
        }
        (column, density)
    }

    /// Takes out the caves and puts in the ores. Sections that neither changes stay as they are,
    /// and so stay shared.
    fn dig(&self, column: &mut Column, density: &Density) {
        let pos = column.pos;
        let caves = self.caves.column(&self.terrain.land, pos, density);
        let veins = self.ores.column(pos);
        // What fills the caves at the bottom, by block column.
        let fill: [BlockState; COLUMN_AREA] = std::array::from_fn(|i| {
            let biome = self.content.biomes.get(column.biomes()[i]);
            biome.map_or(BlockState::AIR, |biome| biome.ground.deep)
        });
        let mut blocks = [BlockState::AIR; SECTION_VOLUME];
        let mut carved = Vec::new();
        for (i, section) in column.sections.iter_mut().enumerate() {
            carved.clear();
            // Nothing is carved out of air.
            if section.may_contain(|state| !state.is_air()) {
                caves.carve(i, |y, index| carved.push((index, y)));
            }
            if carved.is_empty() && !veins.changes(i, section) {
                continue;
            }
            section.copy_to(&mut blocks);
            // Ore first: what is carved is gone, whatever it was.
            veins.place(i, &mut blocks);
            for &(index, y) in &carved {
                let column = index % COLUMN_AREA;
                blocks[index] = if y < caves::DEEP_BELOW {
                    fill[column]
                } else {
                    BlockState::AIR
                };
            }
            *section = Arc::new(Section::from_blocks(&blocks));
        }
    }

    fn finish(&self, column: &mut Column) {
        let blocks = &self.content.blocks;
        column.recompute_heights(|state| blocks.props(state).light_filter > 0);
    }

    /// Whether the middle of a column could be a good place to start, judging by the climate
    /// alone. Much cheaper than generating the column.
    fn may_be_spawn(&self, pos: ColumnPos) -> bool {
        let middle = |column: i32| f64::from(column * SECTION_SIZE + SECTION_SIZE / 2);
        let shape = (self.terrain.land).rough_shape(middle(pos.x), middle(pos.z));
        let sea = SEA_LEVEL as f32;
        shape.roughness < 6.0 && shape.base > sea + 4.0 && shape.base < sea + 40.0
    }

    /// A block column with level, dry ground around it and nothing above. No cave opens there, nor
    /// is there one right below, and no feature stands there.
    fn spawn_in(&self, pos: ColumnPos) -> Option<BlockPos> {
        let column = self.terrain(pos);
        // The same without caves, made only if a place looks good.
        let plain = OnceCell::new();
        // And with features.
        let finished = OnceCell::new();
        let origin = pos.section(0).origin();
        let mut places = (1..SECTION_SIZE - 1)
            .flat_map(|z| (1..SECTION_SIZE - 1).map(move |x| (origin.x + x, origin.z + z)));
        places.find_map(|(x, z)| {
            let y = column.height(x, z);
            let level = (-1..=1).all(|dz| (-1..=1).all(|dx| column.height(x + dx, z + dz) == y));
            // Above the sea, `height` is the top of the ground: water is never higher.
            if !level || y <= SEA_LEVEL + 1 {
                return None;
            }
            let plain = plain.get_or_init(|| self.surface_only(pos));
            let whole = (-1..=1).all(|dz| {
                (-1..=1).all(|dx| {
                    let (x, z) = (x + dx, z + dz);
                    plain.height(x, z) == column.height(x, z)
                        && (y - SPAWN_GROUND..y)
                            .all(|y| !column.get(BlockPos::new(x, y, z)).is_air())
                })
            });
            if !whole {
                return None;
            }
            // A crown overhead, a boulder and a wall all make it higher.
            let finished = finished.get_or_init(|| self.generate(pos));
            let spot = BlockPos::new(x, y, z);
            let free = (-1..=1).all(|dz| (-1..=1).all(|dx| finished.height(x + dx, z + dz) == y));
            (free && finished.get(spot).is_air()).then_some(spot)
        })
    }

    /// See [`ColumnGenerator::spawn_point`]. `radius` is in columns.
    fn spawn_within(&self, radius: i32) -> BlockPos {
        rings(radius)
            .filter(|&pos| self.may_be_spawn(pos))
            .find_map(|pos| self.spawn_in(pos))
            .unwrap_or_else(|| {
                let y = self.terrain(ColumnPos::default()).height(0, 0);
                BlockPos::new(0, y, 0)
            })
    }
}

impl ColumnGenerator for TerrainGenerator {
    fn generate(&self, pos: ColumnPos) -> Column {
        let terrain = self.terrain(pos);
        let mut column = Column::clone(&terrain);
        let land = &self.terrain.land;
        let around = |pos| self.terrain(pos);
        if (self.features).place(&mut column, &terrain, land, around) {
            self.finish(&mut column);
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn fill_biomes(&self, column: &mut Column) {
        if !column.biomes().contains(&BiomeId::UNKNOWN) {
            return;
        }
        let biomes = self.terrain.land.biomes(column.pos);
        for (biome, found) in column.biomes_mut().iter_mut().zip(biomes) {
            if *biome == BiomeId::UNKNOWN {
                *biome = found;
            }
        }
    }

    /// The block to put the player's feet in: level, dry ground under an open sky, as near to
    /// the origin as the search finds it. Usually takes some ten milliseconds, for the columns
    /// around it.
    ///
    /// If there is no such place within 128 columns of the origin, this is the block above the
    /// ground or the water at x = 0, z = 0. Over open sea that is not dry: the player starts at
    /// the surface, in the air just above the water.
    fn spawn_point(&self) -> BlockPos {
        self.spawn_within(SPAWN_SEARCH)
    }

    fn version(&self) -> u32 {
        VERSION
    }
}

/// The section that a height lies in, counted from the lowest.
fn section_of(y: i32) -> usize {
    ((y - MIN_Y).max(0) / SECTION_SIZE) as usize
}

/// All columns within `radius`, in square rings outwards from the origin.
fn rings(radius: i32) -> impl Iterator<Item = ColumnPos> {
    (0..=radius).flat_map(|r| {
        (-r..=r).flat_map(move |z| {
            // Whole rows at the ends of the ring, only the two sides in between.
            let step = if z.abs() == r { 1 } else { (2 * r).max(1) };
            (-r..=r)
                .step_by(step as usize)
                .map(move |x| ColumnPos::new(x, z))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Seed 3 has open sea at the origin and land about ten columns away.
    #[test]
    fn without_land_the_start_is_just_above_the_water() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let generator = TerrainGenerator::new(3, Arc::clone(&content)).unwrap();
        let spawn = generator.spawn_within(2);
        assert_eq!(spawn, BlockPos::new(0, SEA_LEVEL + 1, 0));
        let column = generator.generate(spawn.column());
        assert!(column.get(spawn).is_air());
        let below = column.get(BlockPos::new(0, SEA_LEVEL, 0));
        assert!(!below.is_air() && !content.blocks.props(below).collision);
        assert_ne!(generator.spawn_point(), spawn);
    }

    #[test]
    fn sections_of_air_stay_shared() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
        let empty = &generator.empty.sections;
        let mut shared = 0;
        for pos in (0..64).map(|i| ColumnPos::new(i % 8 * 5, i / 8 * 5)) {
            let [column, plain] = [generator.generate(pos), generator.surface_only(pos)];
            for ((column, plain), empty) in column.sections.iter().zip(&plain.sections).zip(empty) {
                // Unless a tree reaches into it.
                if Arc::ptr_eq(plain, empty) && !column.may_contain(|state| !state.is_air()) {
                    assert!(Arc::ptr_eq(column, empty), "rebuilt for nothing in {pos:?}");
                    shared += 1;
                }
            }
        }
        assert!(shared > 400, "{shared}");
    }

    #[test]
    fn rings_visit_every_column_once_from_the_inside() {
        let all: Vec<_> = rings(5).collect();
        assert_eq!(all.len(), 11 * 11);
        let ring = |pos: &ColumnPos| pos.x.abs().max(pos.z.abs());
        assert!(all.is_sorted_by_key(ring));
        for z in -5..=5 {
            for x in -5..=5 {
                assert!(all.contains(&ColumnPos::new(x, z)), "{x} {z}");
            }
        }
    }
}
