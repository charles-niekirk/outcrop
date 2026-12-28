//! Which block each place holds, once it is known what is solid.
//!
//! The biomes of the content packs say so: their ground, and the rules for the layers below the
//! surface, see [`SurfaceRule`]. Nothing here knows a block by name.

use std::sync::Arc;

use outcrop_content::{BiomeProps, Content, Ground, MAX_SURFACE_DEPTH, SurfaceRule};
use outcrop_types::{
    BiomeId, BlockState, COLUMN_AREA, ColumnPos, MIN_Y, SEA_LEVEL, SECTION_SIZE, SECTION_VOLUME,
    SECTIONS_PER_COLUMN,
};
use outcrop_world::Section;

use crate::density::{Density, SolidLayer};
use crate::noise::{Fractal, Seeds};

/// The layers below the surface that rules can reach.
const LAYERS: usize = MAX_SURFACE_DEPTH as usize;

#[derive(Debug)]
pub struct Surface {
    content: Arc<Content>,
    /// Of [`SurfaceRule::noise`].
    patches: Fractal<3>,
    /// By biome: sections far below the surface, the lowest and the others. Biomes with the same
    /// ground share them, and so do all columns.
    deep: Vec<[Arc<Section>; 2]>,
}

/// What the surface of one block column is like, for the conditions of the rules.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    height: f32,
    slope: f32,
    noise: f32,
    shore: f32,
}

/// Follows every block column of one column downwards, layer by layer.
pub struct SurfaceWalk<'a> {
    density: &'a Density,
    shore: &'a [f32; COLUMN_AREA],
    noise: [f32; COLUMN_AREA],
    biomes: [&'a BiomeProps; COLUMN_AREA],
    /// Solid blocks since the last open one. Stops counting at `u8::MAX`.
    depth: [u8; COLUMN_AREA],
    /// What lies below the ground entered last, from its surface down.
    layers: [[BlockState; LAYERS]; COLUMN_AREA],
}

impl Surface {
    /// How many blocks below an open one the ground may be something else than deep rock.
    pub const DEPTH: i32 = LAYERS as i32;

    pub fn new(seed: u64, content: Arc<Content>) -> Self {
        let mut made: Vec<(Ground, [Arc<Section>; 2])> = Vec::new();
        let deep = content.biomes.iter().map(|biome| {
            let ground = biome.ground;
            // The sea is not part of it.
            let same = |(other, _): &&(Ground, _)| {
                (other.floor, other.rock) == (ground.floor, ground.rock)
            };
            if let Some((_, sections)) = made.iter().find(same) {
                return sections.clone();
            }
            let mut lowest = [ground.rock; SECTION_VOLUME];
            lowest[..COLUMN_AREA].fill(ground.floor);
            let sections = [
                Arc::new(Section::from_blocks(&lowest)),
                Arc::new(Section::uniform(ground.rock)),
            ];
            made.push((ground, sections.clone()));
            sections
        });
        Self {
            deep: deep.collect(),
            patches: Fractal::flat(Seeds::new(seed, 9), 60.0),
            content,
        }
    }

    /// Sections of a column where all ground is deep, lowest first. `None` if its biomes are not
    /// all made of the same.
    pub fn deep(
        &self,
        biomes: &[BiomeId; COLUMN_AREA],
    ) -> Option<[Arc<Section>; SECTIONS_PER_COLUMN]> {
        let [lowest, others] = &self.deep[biomes[0].index()];
        let same = |biome: &BiomeId| Arc::ptr_eq(&self.deep[biome.index()][0], lowest);
        biomes
            .iter()
            .all(same)
            .then(|| std::array::from_fn(|i| Arc::clone(if i == 0 { lowest } else { others })))
    }

    /// Starts above the ground.
    pub fn walk<'a>(
        &'a self,
        pos: ColumnPos,
        biomes: &[BiomeId; COLUMN_AREA],
        shore: &'a [f32; COLUMN_AREA],
        density: &'a Density,
    ) -> SurfaceWalk<'a> {
        const SIZE: usize = SECTION_SIZE as usize;
        let at = |column: i32, i: usize| f64::from(column) * SIZE as f64 + i as f64;
        let x: [f64; SIZE] = std::array::from_fn(|i| at(pos.x, i));
        let mut noise = [0.0; COLUMN_AREA];
        for (z, row) in noise.as_chunks_mut::<SIZE>().0.iter_mut().enumerate() {
            *row = self.patches.sample2(&x, &[at(pos.z, z); SIZE]);
        }
        SurfaceWalk {
            density,
            shore,
            noise,
            biomes: biomes.map(|biome| {
                let props = self.content.biomes.get(biome);
                props.expect("the generator only gives out biomes of the registry")
            }),
            depth: [0; COLUMN_AREA],
            layers: [[BlockState::AIR; LAYERS]; COLUMN_AREA],
        }
    }
}

impl SurfaceWalk<'_> {
    /// Fills the layer at `y`, which must be the one below the last call's.
    pub fn layer(&mut self, y: i32, solid: &SolidLayer, out: &mut [BlockState; COLUMN_AREA]) {
        if y == MIN_Y {
            *out = self.biomes.map(|biome| biome.ground.floor);
            return;
        }
        for i in 0..COLUMN_AREA {
            if !solid[i] {
                self.depth[i] = 0;
                out[i] = if y <= SEA_LEVEL {
                    self.biomes[i].ground.sea
                } else {
                    BlockState::AIR
                };
                continue;
            }
            let depth = usize::from(self.depth[i]);
            self.depth[i] = self.depth[i].saturating_add(1);
            if depth == 0 {
                self.enter(i, y);
            }
            out[i] = match self.layers[i].get(depth) {
                Some(&block) => block,
                None => self.biomes[i].ground.rock,
            };
        }
    }

    /// Finds what lies below a surface.
    fn enter(&mut self, i: usize, y: i32) {
        // A surface has something open above it, so the density was computed there.
        let above = (y - self.density.solid_below()).max(0) as usize;
        let place = Place {
            height: y as f32,
            slope: self.density.slope([i % 32, above, i / 32]),
            noise: self.noise[i],
            shore: self.shore[i],
        };
        self.layers[i] = layers(self.biomes[i], &place);
    }
}

/// The layers from a surface down.
fn layers(biome: &BiomeProps, place: &Place) -> [BlockState; LAYERS] {
    let mut layers = [biome.ground.rock; LAYERS];
    let mut filled = 0;
    for rule in &biome.surface {
        let depth = usize::from(rule.depth);
        // Those above went to rules before it.
        if depth > filled && holds(rule, place) {
            layers[filled..depth].fill(rule.block);
            filled = depth;
        }
    }
    layers
}

fn holds(rule: &SurfaceRule, place: &Place) -> bool {
    rule.height.contains(place.height)
        && rule.slope.contains(place.slope)
        && rule.noise.contains(place.noise)
        && rule.shore.contains(place.shore)
}

#[cfg(test)]
mod tests {
    use super::*;
    use outcrop_content::{BiomeColours, ClimateTarget, Relief, Span};

    const OPEN: Place = Place {
        height: 80.0,
        slope: 0.2,
        noise: 0.0,
        shore: f32::INFINITY,
    };

    fn biome(surface: Vec<SurfaceRule>) -> BiomeProps {
        let colour = [0; 3];
        BiomeProps {
            climate: ClimateTarget::default(),
            relief: Relief::default(),
            colours: BiomeColours {
                grass: colour,
                foliage: colour,
                water: colour,
            },
            ground: Ground {
                floor: BlockState(1),
                rock: BlockState(2),
                sea: BlockState(3),
            },
            surface,
        }
    }

    fn rule(block: u16, depth: u8) -> SurfaceRule {
        SurfaceRule {
            block: BlockState(block),
            depth,
            height: Span::ALL,
            slope: Span::ALL,
            noise: Span::ALL,
            shore: Span::ALL,
        }
    }

    #[test]
    fn each_layer_goes_by_the_first_rule_that_reaches_it() {
        let span = |min, max| Span { min, max };
        let biome = biome(vec![
            SurfaceRule {
                shore: span(0.0, 8.0),
                height: span(f32::NEG_INFINITY, 66.0),
                ..rule(10, 3)
            },
            SurfaceRule {
                slope: span(2.0, f32::INFINITY),
                ..rule(11, 16)
            },
            SurfaceRule {
                noise: span(0.5, 1.0),
                ..rule(12, 1)
            },
            rule(13, 1),
            rule(14, 4),
            // Never seen, as another one goes as deep.
            rule(15, 4),
        ]);
        let shown = |place: Place| layers(&biome, &place).map(|block| block.0);
        let expected = |blocks: &[u16]| {
            let mut all = [2; LAYERS];
            all[..blocks.len()].copy_from_slice(blocks);
            all
        };
        assert_eq!(shown(OPEN), expected(&[13, 14, 14, 14]));
        let patch = Place { noise: 0.5, ..OPEN };
        assert_eq!(shown(patch), expected(&[12, 14, 14, 14]));
        let cliff = Place { slope: 2.0, ..OPEN };
        assert_eq!(shown(cliff), [11; LAYERS]);
        let beach = Place {
            height: 66.0,
            shore: 8.0,
            ..OPEN
        };
        assert_eq!(shown(beach), expected(&[10, 10, 10, 14]));
        // One condition of two is not enough.
        let dune = Place {
            shore: f32::INFINITY,
            ..beach
        };
        assert_eq!(shown(dune), expected(&[13, 14, 14, 14]));
    }
}
