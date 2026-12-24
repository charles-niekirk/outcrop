//! Which block each place holds, once it is known what is solid.
//!
//! The only module that knows blocks by name. PR-301 replaces it with rules read from the
//! content packs.

use std::sync::Arc;

use outcrop_content::Content;
use outcrop_types::{
    BlockState, COLUMN_AREA, ColumnPos, Error, MIN_Y, Result, SEA_LEVEL, SECTION_SIZE,
    SECTION_VOLUME, SECTIONS_PER_COLUMN,
};
use outcrop_world::Section;

use crate::density::SolidLayer;
use crate::noise::{Fractal, Seeds};

/// Blocks of soil or sand on top of the stone.
const SOIL_DEPTH: u8 = 4;
/// How far beaches reach above the sea, on average, and how much that varies.
const BEACH: f32 = 1.5;
const BEACH_VARIATION: f32 = 3.0;

#[derive(Debug)]
pub struct Surface {
    stone: BlockState,
    dirt: BlockState,
    grass: BlockState,
    sand: BlockState,
    water: BlockState,
    bedrock: BlockState,
    beach: Fractal<2>,
    /// Sections far below the surface. All columns share them.
    deep_stone: Arc<Section>,
    floor: Arc<Section>,
}

/// Follows every block column of one column downwards, layer by layer.
pub struct SurfaceWalk<'a> {
    rules: &'a Surface,
    /// Solid blocks since the last open one. Stops counting at `u8::MAX`.
    depth: [u8; COLUMN_AREA],
    /// Whether the ground entered last is covered in sand.
    sandy: [bool; COLUMN_AREA],
    /// Ground at or below this height is sandy.
    beach: [i16; COLUMN_AREA],
}

impl Surface {
    /// How many blocks below an open one the ground may be something else than deep rock.
    pub const DEPTH: i32 = SOIL_DEPTH as i32;

    pub fn new(seed: u64, content: &Content) -> Result<Self> {
        let find = |name: &str| {
            content.blocks.state(name).ok_or_else(|| Error::Content {
                file: "data/blocks".into(),
                message: format!("terrain needs the block `{name}`, which no pack defines"),
            })
        };
        let (stone, bedrock) = (find("stone")?, find("bedrock")?);
        let mut floor = [stone; SECTION_VOLUME];
        floor[..COLUMN_AREA].fill(bedrock);
        Ok(Self {
            stone,
            dirt: find("dirt")?,
            grass: find("grass_block")?,
            sand: find("sand")?,
            water: find("water")?,
            bedrock,
            beach: Fractal::flat(Seeds::new(seed, 9), 90.0),
            deep_stone: Arc::new(Section::uniform(stone)),
            floor: Arc::new(Section::from_blocks(&floor)),
        })
    }

    /// Sections of a column where all ground is deep, lowest first.
    pub fn deep(&self) -> [Arc<Section>; SECTIONS_PER_COLUMN] {
        std::array::from_fn(|i| {
            Arc::clone(if i == 0 {
                &self.floor
            } else {
                &self.deep_stone
            })
        })
    }

    /// Starts above the ground.
    pub fn walk(&self, pos: ColumnPos) -> SurfaceWalk<'_> {
        const SIZE: usize = SECTION_SIZE as usize;
        let at = |column: i32, i: usize| f64::from(column) * SIZE as f64 + i as f64;
        let x: [f64; SIZE] = std::array::from_fn(|i| at(pos.x, i));
        let mut beach = [0; COLUMN_AREA];
        for (z, row) in beach.as_chunks_mut::<SIZE>().0.iter_mut().enumerate() {
            *row = self
                .beach
                .sample2(&x, &[at(pos.z, z); SIZE])
                // Never below the sea, or grass would grow under water.
                .map(|n| SEA_LEVEL as i16 + (BEACH + BEACH_VARIATION * n).max(0.0) as i16);
        }
        SurfaceWalk {
            rules: self,
            depth: [0; COLUMN_AREA],
            sandy: [false; COLUMN_AREA],
            beach,
        }
    }
}

impl SurfaceWalk<'_> {
    /// Fills the layer at `y`, which must be the one below the last call's.
    pub fn layer(&mut self, y: i32, solid: &SolidLayer, out: &mut [BlockState; COLUMN_AREA]) {
        let rules = self.rules;
        if y == MIN_Y {
            out.fill(rules.bedrock);
            return;
        }
        let open = if y <= SEA_LEVEL {
            rules.water
        } else {
            BlockState::AIR
        };
        for i in 0..COLUMN_AREA {
            if !solid[i] {
                self.depth[i] = 0;
                out[i] = open;
                continue;
            }
            let depth = self.depth[i].saturating_add(1);
            self.depth[i] = depth;
            if depth == 1 {
                self.sandy[i] = y <= i32::from(self.beach[i]);
            }
            out[i] = match depth {
                _ if depth > SOIL_DEPTH => rules.stone,
                _ if self.sandy[i] => rules.sand,
                1 => rules.grass,
                _ => rules.dirt,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn beaches_vary_and_never_start_below_the_sea() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let surface = Surface::new(5, &content).unwrap();
        let tops: Vec<_> = (0..400)
            .map(|i| ColumnPos::new(i % 20, i / 20))
            .flat_map(|pos| surface.walk(pos).beach)
            .map(|top| i32::from(top) - SEA_LEVEL)
            .collect();
        assert_eq!(tops.iter().min(), Some(&0));
        assert_eq!(tops.iter().max(), Some(&4));
    }
}
