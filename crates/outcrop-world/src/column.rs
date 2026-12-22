use std::sync::Arc;

use outcrop_types::{
    BiomeId, BlockPos, BlockState, COLUMN_AREA, ColumnPos, MIN_Y, SECTIONS_PER_COLUMN, column_index,
};
use serde::{Deserialize, Serialize};

use crate::{Light, LightSection, Section};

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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

    #[inline]
    pub fn biome(&self, x: i32, z: i32) -> BiomeId {
        self.biomes[column_index(x, z)]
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
}
