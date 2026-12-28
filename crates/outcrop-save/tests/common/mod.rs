//! What the tests of the store share.

#![allow(dead_code, reason = "each test binary uses its own part")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use outcrop_content::Content;
use outcrop_types::{BiomeId, BlockPos, BlockState, ColumnPos, MIN_Y};
use outcrop_world::{Column, ColumnStage, Section};

pub fn base_pack() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base")
}

pub fn content() -> Arc<Content> {
    static CONTENT: OnceLock<Arc<Content>> = OnceLock::new();
    let load = || Content::load(&[base_pack()]).expect("the base pack loads");
    Arc::clone(CONTENT.get_or_init(load))
}

/// A column that is recognisably the one of `pos`, and that `seed` tells apart from other ones.
/// Has sections of every kind of storage.
pub fn column(content: &Content, pos: ColumnPos, seed: u32) -> Column {
    let blocks = &content.blocks;
    let state = |name: &str| blocks.state(name).unwrap();
    let mut column = Column::empty(pos);
    column.sections[0] = Arc::new(Section::uniform(state("bedrock")));
    column.sections[1] = Arc::new(Section::uniform(state("stone")));
    let origin = pos.section(0).origin();
    for i in 0..300_u32 {
        let n = i.wrapping_mul(2_654_435_761).wrapping_add(seed);
        let at = BlockPos::new(
            origin.x + (n % 32) as i32,
            MIN_Y + 64 + ((n >> 5) % 96) as i32,
            origin.z + ((n >> 12) % 32) as i32,
        );
        column.set(at, BlockState((n >> 17) as u16 % blocks.len() as u16));
    }
    for (i, height) in column.heights_mut().iter_mut().enumerate() {
        *height = (i as u32).wrapping_add(seed) as i16 % 300;
    }
    for (i, biome) in column.biomes_mut().iter_mut().enumerate() {
        *biome = BiomeId(((i as u32 / 64 + seed) % content.biomes.len() as u32) as u8);
    }
    column.stage = ColumnStage::Features;
    column
}
