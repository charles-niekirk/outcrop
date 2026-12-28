use std::sync::Arc;

use outcrop_types::{
    BiomeId, BlockPos, BlockState, COLUMN_AREA, ColumnPos, MIN_Y, SECTION_SIZE, SECTION_VOLUME,
    SECTIONS_PER_COLUMN, column_index,
};
use serde::{Deserialize, Serialize};

use crate::{Light, LightSection, Pending, Section};

/// How far a column has got. Ordered: later stages include the earlier ones.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum ColumnStage {
    #[default]
    Empty,
    /// Terrain, surface and caves. Depends on this column only.
    Terrain,
    /// Trees, plants and structures, which needed the neighbours' terrain.
    Features,
    /// Light is valid. Only these columns are sent to clients.
    Lit,
}

/// A full-height column. Cloning is cheap: sections are shared.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub pos: ColumnPos,
    pub stage: ColumnStage,
    /// Lowest first.
    pub sections: [Arc<Section>; SECTIONS_PER_COLUMN],
    pub light: [Arc<LightSection>; SECTIONS_PER_COLUMN],
    /// Invariant: `COLUMN_AREA` entries. See [`Column::height`].
    #[serde(deserialize_with = "full_area")]
    heights: Arc<[i16]>,
    #[serde(deserialize_with = "full_area")]
    biomes: Arc<[BiomeId]>,
    /// `None` in every column that is in use. It is not sent to clients.
    #[serde(skip)]
    pub pending: Option<Arc<Pending>>,
}

fn full_area<'de, D, T>(d: D) -> Result<Arc<[T]>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    let values = Arc::<[T]>::deserialize(d)?;
    if values.len() == COLUMN_AREA {
        Ok(values)
    } else {
        Err(serde::de::Error::invalid_length(
            values.len(),
            &"1024 values",
        ))
    }
}

impl Column {
    /// All air, fully lit by the sky.
    pub fn empty(pos: ColumnPos) -> Self {
        let air = Arc::new(Section::default());
        let light = Arc::new(LightSection::uniform(Light::FULL_SKY));
        Self {
            pos,
            stage: ColumnStage::Empty,
            sections: std::array::from_fn(|_| Arc::clone(&air)),
            light: std::array::from_fn(|_| Arc::clone(&light)),
            heights: vec![MIN_Y as i16; COLUMN_AREA].into(),
            biomes: vec![BiomeId::default(); COLUMN_AREA].into(),
            pending: None,
        }
    }

    /// Air outside the world's height. The caller makes sure `pos` is in this column.
    #[inline]
    pub fn get(&self, pos: BlockPos) -> BlockState {
        debug_assert_eq!(pos.column(), self.pos);
        match pos.section().index_in_column() {
            Some(i) => self.sections[i].get(pos.local()),
            None => BlockState::AIR,
        }
    }

    /// Returns the previous state. Does nothing outside the world's height. Does not update
    /// heights or light: those belong to the light engine.
    pub fn set(&mut self, pos: BlockPos, state: BlockState) -> BlockState {
        debug_assert_eq!(pos.column(), self.pos);
        match pos.section().index_in_column() {
            Some(i) => Arc::make_mut(&mut self.sections[i]).set(pos.local(), state),
            None => BlockState::AIR,
        }
    }

    /// Full sky above the world, dark below it.
    #[inline]
    pub fn light(&self, pos: BlockPos) -> Light {
        match pos.section().index_in_column() {
            Some(i) => self.light[i].get(pos.local()),
            None if pos.y < MIN_Y => Light::DARK,
            None => Light::FULL_SKY,
        }
    }

    /// One above the highest block that stops sky light, or `MIN_Y` if there is none.
    #[inline]
    pub fn height(&self, x: i32, z: i32) -> i32 {
        i32::from(self.heights[column_index(x, z)])
    }

    /// Mutable heights in [`column_index`] order. Copies if shared.
    pub fn heights_mut(&mut self) -> &mut [i16] {
        Arc::make_mut(&mut self.heights)
    }

    /// Finds every [`height`](Self::height) from scratch. `blocks_sky` says which states stop
    /// sky light.
    pub fn recompute_heights(&mut self, blocks_sky: impl Fn(BlockState) -> bool) {
        let mut heights = [MIN_Y as i16; COLUMN_AREA];
        let mut open = COLUMN_AREA;
        let mut blocks = [BlockState::AIR; SECTION_VOLUME];
        'sections: for (i, section) in self.sections.iter().enumerate().rev() {
            if !section.may_contain(&blocks_sky) {
                continue;
            }
            section.copy_to(&mut blocks);
            // `LocalPos` order: each layer is laid out like a heightmap.
            for (y, layer) in blocks.as_chunks::<COLUMN_AREA>().0.iter().enumerate().rev() {
                let above = MIN_Y + i as i32 * SECTION_SIZE + y as i32 + 1;
                for (height, &state) in heights.iter_mut().zip(layer) {
                    // `MIN_Y` still means "nothing found": every real height is above it.
                    if *height == MIN_Y as i16 && blocks_sky(state) {
                        *height = above as i16;
                        open -= 1;
                    }
                }
                if open == 0 {
                    break 'sections;
                }
            }
        }
        self.heights_mut().copy_from_slice(&heights);
    }

    #[inline]
    pub fn biome(&self, x: i32, z: i32) -> BiomeId {
        self.biomes[column_index(x, z)]
    }

    /// All biomes in [`column_index`] order. Cheap to clone.
    pub fn biomes(&self) -> &Arc<[BiomeId]> {
        &self.biomes
    }

    /// Mutable biomes in [`column_index`] order. Copies if shared.
    pub fn biomes_mut(&mut self) -> &mut [BiomeId] {
        Arc::make_mut(&mut self.biomes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use outcrop_types::MAX_Y;
    use proptest::prelude::*;

    #[test]
    fn edits_do_not_affect_snapshots() {
        let mut column = Column::empty(ColumnPos::new(-1, 2));
        let snapshot = column.clone();
        let pos = BlockPos::new(-5, 70, 66);
        assert_eq!(column.set(pos, BlockState(3)), BlockState::AIR);
        assert_eq!(column.get(pos), BlockState(3));
        assert_eq!(snapshot.get(pos), BlockState::AIR);
        let touched = pos.section().index_in_column().unwrap();
        for i in 0..SECTIONS_PER_COLUMN {
            let shared = Arc::ptr_eq(&column.sections[i], &snapshot.sections[i]);
            assert_eq!(shared, i != touched);
        }
    }

    #[test]
    fn outside_the_world_is_air() {
        let mut column = Column::empty(ColumnPos::new(0, 0));
        for y in [MIN_Y - 1, MAX_Y] {
            let pos = BlockPos::new(0, y, 0);
            column.set(pos, BlockState(3));
            assert_eq!(column.get(pos), BlockState::AIR);
        }
    }

    #[test]
    fn heights_reach_both_ends_of_the_world() {
        let mut column = Column::empty(ColumnPos::new(-2, 1));
        let o = column.pos.section(0).origin();
        column.set(BlockPos::new(o.x, MAX_Y - 1, o.z), BlockState(1));
        column.set(BlockPos::new(o.x + 1, MIN_Y, o.z), BlockState(1));
        column.heights_mut()[2] = 7;
        let snapshot = column.clone();
        column.recompute_heights(|state| !state.is_air());
        assert_eq!(snapshot.height(o.x, o.z), MIN_Y);
        assert_eq!(snapshot.height(o.x + 2, o.z), 7);
        assert_eq!(column.height(o.x, o.z), MAX_Y);
        assert_eq!(column.height(o.x + 1, o.z), MIN_Y + 1);
        assert_eq!(column.height(o.x + 2, o.z), MIN_Y);

        column.sections = std::array::from_fn(|_| Arc::new(Section::uniform(BlockState(1))));
        column.recompute_heights(|state| !state.is_air());
        assert!(column.heights.iter().all(|&h| i32::from(h) == MAX_Y));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn heights_match_a_search_from_the_top(
            blocks in prop::collection::vec((0..32, MIN_Y..MAX_Y, 0..32, 0_u16..6), 0..300),
            floor in prop::option::of(0..SECTIONS_PER_COLUMN),
            varied in prop::option::of(0..SECTIONS_PER_COLUMN),
        ) {
            // Odd states stop light, even ones (air, glass) do not.
            let blocks_sky = |state: BlockState| state.0 % 2 == 1;
            let mut column = Column::empty(ColumnPos::new(3, -4));
            if let Some(floor) = floor {
                column.sections[floor] = Arc::new(Section::uniform(BlockState(3)));
            }
            if let Some(varied) = varied {
                // Too many states for a palette. Only every other `x` stops light.
                let states = std::array::from_fn(|i| BlockState((i % 600) as u16));
                column.sections[varied] = Arc::new(Section::from_blocks(&states));
            }
            let o = column.pos.section(0).origin();
            for (x, y, z, state) in blocks {
                column.set(BlockPos::new(o.x + x, y, o.z + z), BlockState(state));
            }
            column.recompute_heights(blocks_sky);
            for z in o.z..o.z + SECTION_SIZE {
                for x in o.x..o.x + SECTION_SIZE {
                    let expected = (MIN_Y..MAX_Y)
                        .rev()
                        .find(|&y| blocks_sky(column.get(BlockPos::new(x, y, z))))
                        .map_or(MIN_Y, |y| y + 1);
                    prop_assert_eq!(column.height(x, z), expected);
                }
            }
        }
    }
}
