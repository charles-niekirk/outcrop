//! Which biome a place has, and what that does to the shape of the land.
//!
//! A biome is the one whose climate, as its pack gives it, is nearest to that of the place. So
//! mountains are not made by a biome: they are where erosion is low, and the biome for that is
//! there too. All that a biome changes is how much of the hills and crags is left, and that goes
//! over from one biome to the next, so no border makes a cliff that would not be there anyway.
//!
//! Everything here is worked out on the lattice of `density`, whose points have the same values
//! for every column that asks.

use std::sync::Arc;

use outcrop_content::{Content, MAX_SHORE, Relief};
use outcrop_types::{BiomeId, COLUMN_AREA, ColumnPos, SEA_LEVEL};

use crate::climate::{Climate, ClimateNoise, Shape, Shaper};
use crate::density::{CELL, POINTS, lattice};
use crate::noise::lerp;

/// How many lattice points beyond its own a [`Region`] knows the climate of. Relief is blended
/// over so many cells to each side, 32 blocks in all, and water is seen from as far.
const MARGIN: usize = 4;
/// Lattice points of a [`Region`] of `N` points along each side, with the margin.
const fn wide(n: usize) -> usize {
    n + 2 * MARGIN
}
/// Those of a column.
const WIDE: usize = wide(POINTS);

const _: () = assert!(MAX_SHORE as usize == MARGIN * CELL);

/// All that the climate decides, for a seed.
#[derive(Debug)]
pub struct Land {
    content: Arc<Content>,
    climate: ClimateNoise,
    shaper: Shaper,
    /// Whether no biome changes the shape of the land.
    plain: bool,
}

/// A square of `N` lattice points along each side, and `W` with the margin around them, by `z`
/// and `x`.
struct Region<const N: usize, const W: usize> {
    climate: [[Climate; W]; W],
    biomes: [[BiomeId; W]; W],
    shapes: [[Shape; N]; N],
}

/// What a column is like, by lattice point and by block column.
pub struct ColumnLand {
    pub shapes: [[Shape; POINTS]; POINTS],
    /// In `column_index` order.
    pub biomes: [BiomeId; COLUMN_AREA],
    /// Blocks to the nearest place below the sea, see `SurfaceRule::shore`. In the same order.
    pub shore: [f32; COLUMN_AREA],
}

impl Land {
    /// There has to be a biome.
    pub fn new(seed: u64, content: Arc<Content>) -> Self {
        debug_assert!(!content.biomes.is_empty());
        let whole = Relief::default();
        Self {
            climate: ClimateNoise::new(seed),
            shaper: Shaper::new(),
            plain: content.biomes.iter().all(|biome| biome.relief == whole),
            content,
        }
    }

    /// The nearest match. Of equal ones the first.
    pub fn biome(&self, climate: &Climate) -> BiomeId {
        let mut best = (f32::INFINITY, 0);
        for (i, biome) in (0..).zip(self.content.biomes.iter()) {
            let target = &biome.climate;
            let distance = [
                target.temperature.distance(climate.temperature),
                target.humidity.distance(climate.humidity),
                target.continentalness.distance(climate.continentalness),
                target.erosion.distance(climate.erosion),
            ];
            let distance = distance.iter().fold(0.0, |sum, d| sum + d * d);
            if distance < best.0 {
                best = (distance, i);
            }
        }
        BiomeId(best.1)
    }

    fn relief(&self, biome: BiomeId) -> Relief {
        let props = self.content.biomes.get(biome);
        props.map_or_else(Relief::default, |props| props.relief)
    }

    /// The shape at a point as if its biome were everywhere. Cheap, and close to
    /// [`shapes`](Self::shapes).
    pub fn rough_shape(&self, x: f64, z: f64) -> Shape {
        let [climate] = self.climate.sample(&[x], &[z]);
        self.shape_alone(&climate, self.biome(&climate))
    }

    fn shape_alone(&self, climate: &Climate, biome: BiomeId) -> Shape {
        self.shaper.shape(climate, &self.relief(biome))
    }

    /// `x` and `z` give the lattice points from the margin's first one on.
    fn region<const N: usize, const W: usize>(
        &self,
        x: impl Fn(i32) -> f64,
        z: impl Fn(i32) -> f64,
    ) -> Region<N, W> {
        const { assert!(W == wide(N)) };
        let point = |i: usize| i as i32 - MARGIN as i32;
        let xs: [f64; W] = std::array::from_fn(|i| x(point(i)));
        let climate: [[Climate; W]; W] =
            std::array::from_fn(|i| self.climate.sample(&xs, &[z(point(i)); W]));
        let biomes = climate
            .each_ref()
            .map(|row| row.each_ref().map(|c| self.biome(c)));
        let relief: [[Relief; N]; N] = self.blended(&biomes);
        Region {
            shapes: std::array::from_fn(|z| {
                std::array::from_fn(|x| {
                    let climate = &climate[z + MARGIN][x + MARGIN];
                    self.shaper.shape(climate, &relief[z][x])
                })
            }),
            climate,
            biomes,
        }
    }

    /// The relief at each point: the mean of those within the margin, which count less the
    /// further away they are, down to nothing.
    fn blended<const N: usize, const W: usize>(
        &self,
        biomes: &[[BiomeId; W]; W],
    ) -> [[Relief; N]; N] {
        // By how far away a point is, along x or z. All together they are `TOTAL` squared.
        const WEIGHTS: [f32; MARGIN + 1] = {
            let mut weights = [0.0; MARGIN + 1];
            let mut away = 0;
            while away <= MARGIN {
                weights[away] = (MARGIN + 1 - away) as f32;
                away += 1;
            }
            weights
        };
        const TOTAL: f32 = ((MARGIN + 1) * (MARGIN + 1)) as f32;
        let at = |x: usize, z: usize| {
            let window = || {
                let rows = biomes[z..=z + 2 * MARGIN].iter();
                rows.map(|row| &row[x..=x + 2 * MARGIN])
            };
            let here = biomes[z + MARGIN][x + MARGIN];
            // Decided for each point by itself, so that every column gets the same bits.
            if window().all(|row| row.iter().all(|&biome| biome == here)) {
                return self.relief(here);
            }
            let (mut hills, mut crags) = (0.0, 0.0);
            for (dz, row) in window().enumerate() {
                for (dx, &biome) in row.iter().enumerate() {
                    let weight = WEIGHTS[dx.abs_diff(MARGIN)] * WEIGHTS[dz.abs_diff(MARGIN)];
                    let relief = self.relief(biome);
                    hills += weight * relief.hills;
                    crags += weight * relief.crags;
                }
            }
            Relief {
                hills: hills / (TOTAL * TOTAL),
                crags: crags / (TOTAL * TOTAL),
            }
        };
        let first = biomes[0][0];
        if self.plain || biomes.as_flattened().iter().all(|&biome| biome == first) {
            return [[self.relief(first); N]; N];
        }
        std::array::from_fn(|z| std::array::from_fn(|x| at(x, z)))
    }

    /// The shapes at `N` by `N` lattice points, from their world positions.
    pub fn shapes<const N: usize, const W: usize>(
        &self,
        x: impl Fn(i32) -> f64,
        z: impl Fn(i32) -> f64,
    ) -> [[Shape; N]; N] {
        self.region::<N, W>(x, z).shapes
    }

    fn column_region(&self, pos: ColumnPos) -> Region<POINTS, WIDE> {
        self.region(|i| lattice(pos.x, i), |i| lattice(pos.z, i))
    }

    pub fn column(&self, pos: ColumnPos) -> ColumnLand {
        let region = self.column_region(pos);
        ColumnLand {
            shapes: region.shapes,
            biomes: self.biomes_in(&region),
            shore: self.shore_in(&region),
        }
    }

    /// Only the biomes of a column.
    pub fn biomes(&self, pos: ColumnPos) -> [BiomeId; COLUMN_AREA] {
        self.biomes_in(&self.column_region(pos))
    }

    /// The biome of each block column, by the climate between the four points around it. Where
    /// these agree nothing else is between them: a biome has a convex share of all climates, or
    /// close to it.
    fn biomes_in(&self, region: &Region<POINTS, WIDE>) -> [BiomeId; COLUMN_AREA] {
        let climate = |x: usize, z: usize| &region.climate[z + MARGIN][x + MARGIN];
        let biome = |x: usize, z: usize| region.biomes[z + MARGIN][x + MARGIN];
        by_block(|x, z, tx, tz| {
            let first = biome(x, z);
            if [(1, 0), (0, 1), (1, 1)]
                .iter()
                .all(|&(dx, dz)| biome(x + dx, z + dz) == first)
            {
                return first;
            }
            let between = |of: fn(&Climate) -> f32| {
                let row = |z| lerp(of(climate(x, z)), of(climate(x + 1, z)), tx);
                lerp(row(z), row(z + 1), tz)
            };
            self.biome(&Climate {
                temperature: between(|c| c.temperature),
                humidity: between(|c| c.humidity),
                continentalness: between(|c| c.continentalness),
                erosion: between(|c| c.erosion),
                ..*climate(x, z)
            })
        })
    }

    fn shore_in(&self, region: &Region<POINTS, WIDE>) -> [f32; COLUMN_AREA] {
        let wet: [[bool; WIDE]; WIDE] = std::array::from_fn(|z| {
            std::array::from_fn(|x| {
                let shape = self.shape_alone(&region.climate[z][x], region.biomes[z][x]);
                // Not quite up to the surface: where the ground is level and hardly lower than that,
                // noise makes most of it dry.
                shape.base < SEA_LEVEL as f32 - 0.5
            })
        });
        if !wet.as_flattened().contains(&true) {
            return [f32::INFINITY; COLUMN_AREA];
        }
        let far = MAX_SHORE + CELL as f32;
        let distance: [[f32; POINTS]; POINTS] = std::array::from_fn(|z| {
            std::array::from_fn(|x| {
                let mut nearest = f32::INFINITY;
                for (dz, row) in wet[z..=z + 2 * MARGIN].iter().enumerate() {
                    for (dx, &wet) in row[x..=x + 2 * MARGIN].iter().enumerate() {
                        let [dx, dz] = [dx, dz].map(|d| (d.abs_diff(MARGIN) * CELL) as f32);
                        if wet {
                            nearest = nearest.min(dx * dx + dz * dz);
                        }
                    }
                }
                f32::sqrt(nearest).min(far)
            })
        });
        by_block(|x, z, tx, tz| {
            let row = |z: usize| lerp(distance[z][x], distance[z][x + 1], tx);
            let distance = lerp(row(z), row(z + 1), tz);
            if distance <= MAX_SHORE {
                distance
            } else {
                f32::INFINITY
            }
        })
    }
}

/// Calls `at` for each block column of a column, in `column_index` order, with the lattice point
/// to its north-west and how far it is from there, 0 to 1.
fn by_block<T>(at: impl Fn(usize, usize, f32, f32) -> T) -> [T; COLUMN_AREA] {
    std::array::from_fn(|i| {
        let (x, z) = (i % 32, i / 32);
        let t = |v: usize| (v % CELL) as f32 / CELL as f32;
        at(x / CELL, z / CELL, t(x), t(z))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// How far the blend alone moves the ground from one block to the next, with one and the same
    /// climate: at most as far as the smooth ground moves, and as the roughness changes.
    #[test]
    fn a_change_of_biome_moves_the_ground_by_no_more_than_three_blocks() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let mut largest = 0.0_f32;
        for seed in [1, 2, 3] {
            let land = Land::new(seed, Arc::clone(&content));
            for i in 0..900 {
                let column = ColumnPos::new(i % 30 * 7 - 100, i / 30 * 7 - 100);
                let region = land.column_region(column);
                let relief: [[Relief; POINTS]; POINTS] = land.blended(&region.biomes);
                for z in 0..POINTS - 1 {
                    for x in 0..POINTS - 1 {
                        let climate = &region.climate[z + MARGIN][x + MARGIN];
                        let here = land.shaper.shape(climate, &relief[z][x]);
                        for beside in [&relief[z][x + 1], &relief[z + 1][x]] {
                            let there = land.shaper.shape(climate, beside);
                            let moved = (here.base - there.base).abs()
                                + (here.roughness - there.roughness).abs();
                            largest = largest.max(moved / CELL as f32);
                        }
                    }
                }
            }
        }
        assert!(largest > 0.2, "there was no border: {largest}");
        assert!(largest <= 3.0, "{largest} blocks");
    }

    /// Blending adds nothing and takes nothing away, and reaches 16 blocks to both sides.
    #[test]
    fn relief_goes_over_evenly_from_one_biome_to_the_next() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let id = |name| content.biomes.id(name).unwrap();
        let [plains, mountains] = [id("plains"), id("mountains")];
        let land = Land::new(1, Arc::clone(&content));
        let middle = WIDE / 2;
        let biomes = [std::array::from_fn(|x| if x < middle { plains } else { mountains }); WIDE];
        let relief: [[Relief; POINTS]; POINTS] = land.blended(&biomes);
        assert!(relief.iter().all(|row| *row == relief[0]));
        let crags = relief[0].map(|relief| relief.crags);
        assert!(crags.is_sorted());
        let changing = crags.iter().filter(|&&c| c > 0.0 && c < 1.0).count();
        assert_eq!(changing, 2 * MARGIN);
        assert!(crags.windows(2).all(|pair| pair[1] - pair[0] <= 0.201));
        // The first point sees one row of mountains, the last no plains any more.
        assert_eq!((crags[0], crags[POINTS - 1]), (0.04, 1.0));
    }
}
