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
    use crate::TerrainGenerator;
    use crate::climate::{Climate, ClimateNoise};
    use crate::density::tests::{Known, content, density_at};
    use crate::noise::lerp;
    use outcrop_content::{BiomeColours, ClimateTarget, MAX_SHORE, Relief, Span};
    use outcrop_types::{BlockPos, MAX_Y};
    use std::collections::HashMap;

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
                deep: BlockState::AIR,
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

    /// Works out what a surface is like the slow way: one block at a time, everything from its
    /// position in the world. It knows nothing of columns.
    struct Reference<'a> {
        generator: &'a TerrainGenerator,
        climate: ClimateNoise,
        known: Known,
        climates: HashMap<(i32, i32), Climate>,
        wet: HashMap<(i32, i32), bool>,
    }

    /// The lattice point to the north-west, below, and how far it is from there, 0 to 1.
    fn split(v: i32) -> (i32, f32) {
        (v.div_euclid(4), v.rem_euclid(4) as f32 / 4.0)
    }

    impl Reference<'_> {
        fn climate(&mut self, x: i32, z: i32) -> Climate {
            let at = |v: i32| [f64::from(v) * 4.0];
            let make = || self.climate.sample(&at(x), &at(z))[0];
            *self.climates.entry((x, z)).or_insert_with(make)
        }

        /// The first of the nearest.
        fn nearest_biome(&self, climate: &Climate) -> BiomeId {
            let mut all: Vec<_> = (0..)
                .map(BiomeId)
                .zip(self.generator.content.biomes.iter())
                .map(|(id, biome)| {
                    let target = &biome.climate;
                    let off = [
                        (target.temperature, climate.temperature),
                        (target.humidity, climate.humidity),
                        (target.continentalness, climate.continentalness),
                        (target.erosion, climate.erosion),
                    ]
                    .map(|(span, value)| (span.min - value).max(value - span.max).max(0.0));
                    (off.iter().map(|off| off * off).sum::<f32>(), id)
                })
                .collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0));
            all[0].1
        }

        fn biome(&mut self, x: i32, z: i32) -> BiomeId {
            let ((x, tx), (z, tz)) = (split(x), split(z));
            let corners = [(0, 0), (1, 0), (0, 1), (1, 1)];
            let climates = corners.map(|(dx, dz)| self.climate(x + dx, z + dz));
            let biomes = climates.map(|climate| self.nearest_biome(&climate));
            if biomes.iter().all(|&biome| biome == biomes[0]) {
                return biomes[0];
            }
            let mix = |of: fn(&Climate) -> f32| {
                let [a, b, c, d] = climates.each_ref().map(of);
                lerp(lerp(a, b, tx), lerp(c, d, tx), tz)
            };
            self.nearest_biome(&Climate {
                temperature: mix(|c| c.temperature),
                humidity: mix(|c| c.humidity),
                continentalness: mix(|c| c.continentalness),
                erosion: mix(|c| c.erosion),
                ..climates[0]
            })
        }

        fn slope(&mut self, x: i32, y: i32, z: i32) -> f32 {
            let ((x, tx), (y, ty), (z, tz)) = (split(x), split(y), split(z));
            let terrain = &self.generator.terrain;
            let known = &mut self.known;
            let mut at = |dx, dy, dz| density_at(terrain, known, [x + dx, y + dy, z + dz]);
            let mut east = |dy, dz| at(1, dy, dz) - at(0, dy, dz);
            let east = lerp(
                lerp(east(0, 0), east(0, 1), tz),
                lerp(east(1, 0), east(1, 1), tz),
                ty,
            );
            let mut south = |dy, dx| at(dx, dy, 1) - at(dx, dy, 0);
            let south = lerp(
                lerp(south(0, 0), south(0, 1), tx),
                lerp(south(1, 0), south(1, 1), tx),
                ty,
            );
            let mut down = |dz, dx| at(dx, 0, dz) - at(dx, 1, dz);
            let down = lerp(
                lerp(down(0, 0), down(0, 1), tx),
                lerp(down(1, 0), down(1, 1), tx),
                tz,
            );
            let along = f32::sqrt(east * east + south * south);
            if down > 0.0 {
                (along / down).min(100.0)
            } else {
                100.0
            }
        }

        fn is_wet(&mut self, x: i32, z: i32) -> bool {
            let land = &self.generator.terrain.land;
            let make = || {
                let shape = land.rough_shape(f64::from(x) * 4.0, f64::from(z) * 4.0);
                shape.base < SEA_LEVEL as f32 - 0.5
            };
            *self.wet.entry((x, z)).or_insert_with(make)
        }

        fn shore(&mut self, x: i32, z: i32) -> f32 {
            let ((x, tx), (z, tz)) = (split(x), split(z));
            let mut from = |x: i32, z: i32| {
                let mut nearest = MAX_SHORE + 4.0;
                for (dx, dz) in (-4..=4).flat_map(|dz| (-4..=4).map(move |dx| (dx, dz))) {
                    if self.is_wet(x + dx, z + dz) {
                        nearest = nearest.min(f32::sqrt((16 * (dx * dx + dz * dz)) as f32));
                    }
                }
                nearest
            };
            let north = lerp(from(x, z), from(x + 1, z), tx);
            let south = lerp(from(x, z + 1), from(x + 1, z + 1), tx);
            let distance = lerp(north, south, tz);
            if distance > MAX_SHORE {
                f32::INFINITY
            } else {
                distance
            }
        }

        fn place(&mut self, x: i32, y: i32, z: i32) -> Place {
            let noise = &self.generator.surface.patches;
            Place {
                height: y as f32,
                slope: self.slope(x, y, z),
                noise: noise.sample2(&[f64::from(x)], &[f64::from(z)])[0],
                shore: self.shore(x, z),
            }
        }
    }

    /// The block so many layers below a surface: that of the first rule that holds and reaches it.
    fn laid(biome: &BiomeProps, place: &Place, depth: i32) -> BlockState {
        let inside = |span: &Span, value: f32| value >= span.min && value <= span.max;
        let first = biome.surface.iter().find(|rule| {
            depth < i32::from(rule.depth)
                && inside(&rule.height, place.height)
                && inside(&rule.slope, place.slope)
                && inside(&rule.noise, place.noise)
                && inside(&rule.shore, place.shore)
        });
        first.map_or(biome.ground.rock, |rule| rule.block)
    }

    /// Two by two columns in several places, so that there are borders in both directions. What is
    /// solid is taken as given: `density` has its own reference.
    #[test]
    fn every_layer_is_as_the_rules_say_for_its_position() {
        let content = content();
        let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
        let mut reference = Reference {
            generator: &generator,
            climate: ClimateNoise::new(1),
            known: Known::default(),
            climates: HashMap::new(),
            wet: HashMap::new(),
        };
        let mut biomes = vec![0; content.biomes.len()];
        // At how many surfaces the block hangs on the slope, the noise and the shore.
        let mut decided = [0; 3];
        let corners = [
            (0, -1),
            (6, 1),
            (40, 40),
            (-29, -14),
            (-13, 5),
            (20, 60),
            (-50, 30),
            (70, -45),
        ];
        for pos in corners.iter().flat_map(|&(x, z)| {
            [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dz)| ColumnPos::new(x + dx, z + dz))
        }) {
            // Before caves and ores, which have their own tests.
            let column = generator.surface_only(pos);
            let origin = pos.section(0).origin();
            for i in 0..COLUMN_AREA as i32 {
                let (x, z) = (origin.x + i % SECTION_SIZE, origin.z + i / SECTION_SIZE);
                let id = reference.biome(x, z);
                assert_eq!(column.biome(x, z), id, "{x} {z}");
                biomes[id.index()] += 1;
                let biome = content.biomes.get(id).unwrap();
                let get = |y| column.get(BlockPos::new(x, y, z));
                let mut depth = 0;
                let mut place = OPEN;
                for y in (MIN_Y + 1..MAX_Y).rev() {
                    let block = get(y);
                    if block.is_air() || block == biome.ground.sea {
                        depth = 0;
                        continue;
                    }
                    if depth == 0 {
                        place = reference.place(x, y, z);
                        let others = [
                            Place {
                                slope: 0.0,
                                ..place
                            },
                            Place {
                                noise: 0.0,
                                ..place
                            },
                            Place {
                                shore: f32::INFINITY,
                                ..place
                            },
                        ];
                        for (count, other) in decided.iter_mut().zip(&others) {
                            *count += usize::from(laid(biome, other, 0) != laid(biome, &place, 0));
                        }
                    }
                    let expected = laid(biome, &place, depth);
                    assert_eq!(block, expected, "{x} {y} {z}: {depth} below {place:?}");
                    depth += 1;
                }
            }
        }
        assert!(biomes.iter().all(|&count| count > 100), "{biomes:?}");
        assert!(decided.iter().all(|&count| count > 100), "{decided:?}");
    }
}
