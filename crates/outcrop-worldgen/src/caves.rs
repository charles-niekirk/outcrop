//! Caves, which are taken out of the ground after the surface rules have run, so that their floors
//! are rock and not grass.
//!
//! There are two kinds. **Caverns** are where a slow 3D noise is high. **Tunnels** are where two
//! other noises are both near zero, which happens along lines. Both thin out towards the surface,
//! where only in a few places tunnels keep their width and come out as openings.
//!
//! Like the density, everything is worked out on the lattice of 4×4×4 blocks and interpolated in
//! between. A lattice point says the same to every column that asks, so caves cross borders.
//!
//! **Water.** Caves keep away from the sea, and from all other water, by a margin. Water only
//! fills what is open in the density, which never lies lower than `base - roughness` of the shape.
//! So a cave that stays well below the lowest of those around it cannot touch water.

use outcrop_types::{ColumnPos, MIN_Y, SEA_LEVEL, SECTION_SIZE};

use crate::biome::Land;
use crate::density::{CELL, Density, KNOWN_DEPTH, LAYERS, POINTS, Plane, lattice};
use crate::noise::{Fractal, Seeds, lerp};

/// Cells along each side of a column.
const CELLS: usize = POINTS - 1;
/// Below this height, what is carved is filled with the biome's `ground.deep`.
pub const DEEP_BELOW: i32 = -96;

/// Blocks across the largest caverns, and how much flatter they are than wide.
const CAVERN_LENGTH: f64 = 96.0;
const CAVERN_SQUASH: f64 = 1.7;
/// Where the cavern noise is above this, far below the surface.
const CAVERN_OVER: f32 = 0.55;
/// Blocks between the bends of tunnels, and how much flatter.
const TUNNEL_LENGTH: f64 = 108.0;
const TUNNEL_SQUASH: f64 = 1.6;
/// Tunnels are where both noises are this near to zero, far below the surface: some 7 blocks wide.
const TUNNEL_RADIUS: f32 = 0.095;
/// Blocks across the patches in which tunnels may reach the surface, and how high their noise has
/// to be there.
const MOUTH_LENGTH: f64 = 110.0;
const MOUTH_OVER: f32 = 0.3;

/// How far caves stay below water, in blocks. At least 5 blocks of rock are left.
const WATER_MARGIN: f32 = 8.0;
/// How many lattice points to each side count for how low water could reach.
const WATER_AROUND: usize = 2;
/// Lattice points of a column with those around it.
const WIDE: usize = POINTS + 2 * WATER_AROUND;

#[derive(Debug)]
pub struct Caves {
    cavern: Fractal<2>,
    tunnels: [Fractal<2>; 2],
    mouths: Fractal<2>,
}

/// What the lattice of one column says about its caves.
pub struct ColumnCaves {
    /// Lattice layers that were computed, from the bottom of the world up.
    layers: usize,
    /// How far above its threshold the cavern noise is. Caverns are where this is above zero.
    cavern: Vec<Plane<POINTS>>,
    /// Tunnels are where the two are within `radius` of zero.
    tunnels: [Vec<Plane<POINTS>>; 2],
    radius: Vec<Plane<POINTS>>,
    /// By cell, `z` and `x`: only blocks below this height may be carved.
    limit: [[i32; CELLS]; CELLS],
}

impl Caves {
    /// The stream numbers are part of the world: 20 to 23.
    pub fn new(seed: u64) -> Self {
        let solid =
            |stream, length, squash| Fractal::solid(Seeds::new(seed, stream), length, squash);
        Self {
            cavern: solid(20, CAVERN_LENGTH, CAVERN_SQUASH),
            tunnels: [21, 22].map(|stream| solid(stream, TUNNEL_LENGTH, TUNNEL_SQUASH)),
            mouths: Fractal::flat(Seeds::new(seed, 23), MOUTH_LENGTH),
        }
    }

    pub fn column(&self, land: &Land, pos: ColumnPos, density: &Density) -> ColumnCaves {
        let x = std::array::from_fn(|i| lattice(pos.x, i as i32));
        let z = std::array::from_fn(|i| lattice(pos.z, i as i32));
        // Nothing above the ground needs carving.
        let layers = (((density.open_from() - MIN_Y) as usize).div_ceil(CELL) + 1).min(LAYERS);
        let heights = (0..layers).map(|i| f64::from(MIN_Y) + (i * CELL) as f64);
        let sample = |noise: &Fractal<2>| {
            let mut planes = vec![[[0.0; POINTS]; POINTS]; layers];
            noise.sample3(&x, heights.clone(), &z, &mut planes);
            planes
        };
        let mouths: Plane<POINTS> =
            std::array::from_fn(|i| self.mouths.sample2(&x, &[z[i]; POINTS]));
        let mut cavern = sample(&self.cavern);
        let mut radius = vec![[[0.0; POINTS]; POINTS]; layers];
        for (i, (cavern, radius)) in cavern.iter_mut().zip(&mut radius).enumerate() {
            for (z, (cavern, radius)) in cavern.iter_mut().zip(radius).enumerate() {
                for (x, (cavern, radius)) in cavern.iter_mut().zip(radius).enumerate() {
                    let below = thinning(density.at_point(i, x, z));
                    let open = opening(mouths[z][x]);
                    *cavern -= cavern_threshold(below);
                    *radius = TUNNEL_RADIUS * below.max(open);
                }
            }
        }
        ColumnCaves {
            layers,
            cavern,
            tunnels: [sample(&self.tunnels[0]), sample(&self.tunnels[1])],
            radius,
            limit: water_limit(land, pos),
        }
    }
}

/// From 0 at the surface to 1 where caves are whole. The density of rock is about how many blocks
/// it lies below the surface.
fn thinning(density: f32) -> f32 {
    (density / KNOWN_DEPTH).clamp(0.0, 1.0)
}

/// Above 0 where tunnels may come out, up to 1.
fn opening(noise: f32) -> f32 {
    ((noise - MOUTH_OVER) * 5.0).clamp(0.0, 1.0)
}

/// The noise is never above 1, so near the surface there are no caverns.
fn cavern_threshold(below: f32) -> f32 {
    CAVERN_OVER + (1.0 - below) * 0.5
}

/// By cell of a column: the height that caves stay below, so as not to come near water.
fn water_limit(land: &Land, pos: ColumnPos) -> [[i32; CELLS]; CELLS] {
    let point = |column: i32| move |i: i32| lattice(column, i - WATER_AROUND as i32);
    let shapes = land.shapes::<WIDE, { WIDE + 8 }>(point(pos.x), point(pos.z));
    let points: [[i32; POINTS]; POINTS] = std::array::from_fn(|z| {
        std::array::from_fn(|x| {
            let around = shapes[z..=z + 2 * WATER_AROUND]
                .iter()
                .flat_map(|row| &row[x..=x + 2 * WATER_AROUND]);
            // As low as anything open can be here or next to here.
            let low = around.fold(f32::MAX, |low, s| low.min(s.base - s.roughness));
            limit_over(low)
        })
    });
    std::array::from_fn(|z| {
        std::array::from_fn(|x| {
            let corners = [(0, 0), (1, 0), (0, 1), (1, 1)];
            let corners = corners.map(|(dx, dz)| points[z + dz][x + dx]);
            corners.into_iter().fold(i32::MAX, i32::min)
        })
    })
}

/// The height that caves stay below where nothing is open below `low`.
fn limit_over(low: f32) -> i32 {
    // Water lies no higher than the sea, and a block is at most one cell below the lattice point
    // that opens it.
    if low > (SEA_LEVEL + CELL as i32) as f32 {
        i32::MAX
    } else {
        (low - WATER_MARGIN).floor() as i32
    }
}

impl ColumnCaves {
    /// Calls `carve` with the height and the index in its section of every block of the section
    /// that is taken out.
    pub fn carve(&self, section: usize, mut carve: impl FnMut(i32, usize)) {
        const SIZE: usize = SECTION_SIZE as usize;
        for cy in 0..SIZE / CELL {
            let layer = section * (SIZE / CELL) + cy;
            if layer + 1 >= self.layers {
                return;
            }
            let bottom = MIN_Y + (layer * CELL) as i32;
            for (cz, cx) in (0..CELLS).flat_map(|z| (0..CELLS).map(move |x| (z, x))) {
                let limit = self.limit[cz][cx];
                if bottom >= limit {
                    continue;
                }
                // By `y`, `z` and `x`.
                let corners = |of: &[Plane<POINTS>]| {
                    std::array::from_fn::<f32, 8, _>(|i| {
                        of[layer + i / 4][cz + i / 2 % 2][cx + i % 2]
                    })
                };
                let cavern = corners(&self.cavern);
                let tunnels = self.tunnels.each_ref().map(|t| corners(t));
                let radius = corners(&self.radius);
                if !may_be_cave(&cavern, &tunnels, &radius) {
                    continue;
                }
                for i in 0..CELL * CELL * CELL {
                    let [x, z, y] = [i % CELL, i / CELL % CELL, i / CELL / CELL];
                    let height = bottom + y as i32;
                    // The lowest layer of the world stays.
                    if height <= MIN_Y || height >= limit {
                        continue;
                    }
                    let t = [x, y, z].map(|v| v as f32 / CELL as f32);
                    let [a, b] = tunnels.each_ref().map(|c| between(c, t));
                    let radius = between(&radius, t);
                    if between(&cavern, t) > 0.0 || a * a + b * b < radius * radius {
                        let local = (cy * CELL + y) * SIZE + cz * CELL + z;
                        carve(height, local * SIZE + cx * CELL + x);
                    }
                }
            }
        }
    }
}

/// Whether any block of a cell can be carved, from its corners alone: interpolation gets no higher
/// than the highest of them.
fn may_be_cave(cavern: &[f32; 8], tunnels: &[[f32; 8]; 2], radius: &[f32; 8]) -> bool {
    let highest = |c: &[f32; 8]| c.iter().fold(f32::MIN, |a, &b| a.max(b));
    if highest(cavern) > 0.0 {
        return true;
    }
    let radius = highest(radius);
    tunnels.iter().all(|corners| {
        let low = corners.iter().fold(f32::MAX, |a, &b| a.min(b));
        low < radius && highest(corners) > -radius
    })
}

/// Interpolates between the corners of a cell, `x`, `y` and `z` from 0 to 1 within it.
fn between(corners: &[f32; 8], [x, y, z]: [f32; 3]) -> f32 {
    let along_x = |i: usize| lerp(corners[i], corners[i + 1], x);
    let along_z = |i: usize| lerp(along_x(i), along_x(i + 2), z);
    lerp(along_z(0), along_z(4), y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerrainGenerator;
    use crate::density::tests::{Known, content, density_at};
    use outcrop_types::{BlockPos, BlockState, COLUMN_AREA, MAX_Y};
    use std::collections::HashMap;
    use std::sync::Arc;

    /// What a lattice point says, worked out by itself.
    #[derive(Clone, Copy)]
    struct Point {
        cavern: f32,
        tunnels: [f32; 2],
        radius: f32,
    }

    /// Works out whether a block is carved the slow way: one block at a time, everything from its
    /// position in the world. It knows nothing of columns.
    struct Reference<'a> {
        generator: &'a TerrainGenerator,
        known: Known,
        points: HashMap<[i32; 3], Point>,
        /// The lowest that anything open can be, by lattice point.
        low: HashMap<(i32, i32), f32>,
    }

    impl Reference<'_> {
        fn point(&mut self, [x, y, z]: [i32; 3]) -> Point {
            if let Some(&point) = self.points.get(&[x, y, z]) {
                return point;
            }
            let caves = &self.generator.caves;
            let at = |v: i32| f64::from(v) * 4.0;
            let one = |noise: &Fractal<2>| {
                let mut out = [[[0.0]]];
                noise.sample3(&[at(x)], std::iter::once(at(y)), &[at(z)], &mut out);
                out[0][0][0]
            };
            let below = thinning(density_at(
                &self.generator.terrain,
                &mut self.known,
                [x, y, z],
            ));
            let [mouth] = caves.mouths.sample2(&[at(x)], &[at(z)]);
            let point = Point {
                cavern: one(&caves.cavern) - cavern_threshold(below),
                tunnels: caves.tunnels.each_ref().map(one),
                radius: TUNNEL_RADIUS * below.max(opening(mouth)),
            };
            self.points.insert([x, y, z], point);
            point
        }

        fn low(&mut self, x: i32, z: i32) -> f32 {
            let land = &self.generator.terrain.land;
            *self.low.entry((x, z)).or_insert_with(|| {
                let at = |v: i32| move |i: i32| f64::from(v + i) * 4.0;
                let [[shape]] = land.shapes::<1, 9>(at(x), at(z));
                shape.base - shape.roughness
            })
        }

        fn carved(&mut self, x: i32, y: i32, z: i32) -> bool {
            let [cx, cy, cz] = [x, y, z].map(|v| v.div_euclid(4));
            let mut limit = i32::MAX;
            for (px, pz) in [(cx, cz), (cx + 1, cz), (cx, cz + 1), (cx + 1, cz + 1)] {
                let mut low = f32::MAX;
                for dz in -2..=2 {
                    for dx in -2..=2 {
                        low = low.min(self.low(px + dx, pz + dz));
                    }
                }
                limit = limit.min(limit_over(low));
            }
            if y <= MIN_Y || y >= limit {
                return false;
            }
            let corners: [Point; 8] = std::array::from_fn(|i| {
                let i = i as i32;
                self.point([cx + i % 2, cy + i / 4, cz + i / 2 % 2])
            });
            let t = [x, y, z].map(|v| v.rem_euclid(4) as f32 / 4.0);
            let blend = |of: &dyn Fn(Point) -> f32| between(&corners.map(of), t);
            let (a, b) = (blend(&|p| p.tunnels[0]), blend(&|p| p.tunnels[1]));
            let radius = blend(&|p| p.radius);
            blend(&|p| p.cavern) > 0.0 || a * a + b * b < radius * radius
        }
    }

    /// Two by two columns in several places, so that caves cross borders in both directions:
    /// plains with openings, the coast, the open sea, mountains, and far out.
    #[test]
    fn every_cave_block_follows_from_its_position() {
        let content = content();
        let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
        let lava = content.blocks.state("lava").unwrap();
        let mut reference = Reference {
            generator: &generator,
            known: Known::default(),
            points: HashMap::new(),
            low: HashMap::new(),
        };
        // Carved blocks: in all, in the lakes, at the surface, and next to a column border.
        let mut seen = [0_usize; 4];
        for (x, z) in [(-5, 2), (0, 0), (40, 40), (-29, -14), (70_000, -45_000)] {
            for pos in
                [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dz)| ColumnPos::new(x + dx, z + dz))
            {
                // Before anything stands on it.
                let column = generator.terrain(pos);
                let plain = generator.surface_only(pos);
                let origin = pos.section(0).origin();
                for i in 0..COLUMN_AREA as i32 {
                    let (x, z) = (i % SECTION_SIZE, i / SECTION_SIZE);
                    let (wx, wz) = (origin.x + x, origin.z + z);
                    let biome = content.biomes.get(column.biome(wx, wz)).unwrap();
                    for y in MIN_Y..MAX_Y {
                        let at = BlockPos::new(wx, y, wz);
                        let (got, before) = (column.get(at), plain.get(at));
                        // Above the ground there is nothing to carve.
                        if before.is_air() && y >= plain.height(wx, wz) {
                            assert!(got.is_air(), "{at:?}");
                            continue;
                        }
                        if reference.carved(wx, y, wz) {
                            let fill = if y < DEEP_BELOW {
                                biome.ground.deep
                            } else {
                                BlockState::AIR
                            };
                            assert_eq!(got, fill, "not carved: {at:?}");
                            seen[0] += 1;
                            seen[1] += usize::from(got == lava);
                            seen[2] += usize::from(y == plain.height(wx, wz) - 1);
                            let border = [x, z].iter().any(|&v| v == 0 || v == 31);
                            seen[3] += usize::from(border);
                        } else {
                            // Only ore may differ, which `ores` tests.
                            assert_eq!(got.is_air(), before.is_air(), "carved: {at:?}");
                            assert!(got != lava, "{at:?}");
                        }
                    }
                }
            }
        }
        let [all, lakes, surface, border] = seen;
        assert!(all > 50_000 && lakes > 1_000, "{seen:?}");
        assert!(surface > 20 && border > 5_000, "{seen:?}");
    }
}
