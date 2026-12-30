//! Which blocks are solid.
//!
//! Density is above zero in the ground. It is sampled on a lattice of 4×4×4 blocks and
//! interpolated in between. Lattice points on a border belong to both columns, and are computed
//! from their world position, so both columns see the same ground there.

use std::sync::Arc;

use outcrop_content::Content;
use outcrop_types::{COLUMN_AREA, ColumnPos, MIN_Y, SECTION_BITS, SECTION_SIZE, WORLD_HEIGHT};

use crate::biome::{ColumnLand, Land};
use crate::climate::Shape;
use crate::floating::{self, PAD};
use crate::noise::{Fractal, Seeds, lerp};

/// Blocks between lattice points.
pub const CELL: usize = 4;
const CELLS: usize = SECTION_SIZE as usize / CELL;
/// Lattice points along each side of a column, both borders included.
pub const POINTS: usize = CELLS + 1;
/// Lattice layers from `MIN_Y` to `MAX_Y`, both included.
pub const LAYERS: usize = WORLD_HEIGHT as usize / CELL + 1;

/// One layer of `N` by `N` lattice points, by `z` and `x`.
pub type Plane<const N: usize> = [[f32; N]; N];

/// Down to this density the lattice is computed. Below the computed layers all ground is at least
/// this far from the open, whatever the column, so caves can ask how deep a point lies.
pub const KNOWN_DEPTH: f32 = 24.0;

/// Which blocks of one layer are solid, in `column_index` order.
pub type SolidLayer = [bool; COLUMN_AREA];

#[derive(Debug)]
pub struct Terrain {
    pub land: Land,
    rough: Fractal<3>,
}

/// The density of one column.
pub struct Density {
    /// Lattice layers that were computed, and the first of them. Everything below is solid and
    /// everything above is open.
    first: usize,
    count: usize,
    layers: [Plane<POINTS>; LAYERS],
}

impl Terrain {
    pub fn new(seed: u64, content: Arc<Content>) -> Self {
        Self {
            land: Land::new(seed, content),
            rough: Fractal::solid(Seeds::new(seed, 8), 84.0, 1.3),
        }
    }

    pub fn density(&self, pos: ColumnPos, land: &ColumnLand) -> Density {
        let mut layers = [[[0.0; POINTS]; POINTS]; LAYERS];
        let x = std::array::from_fn(|i| lattice(pos.x, i as i32));
        let z = std::array::from_fn(|i| lattice(pos.z, i as i32));
        let (first, count) = self.fill(&x, &z, &land.shapes, &mut layers);
        let mut density = Density {
            first,
            count,
            layers,
        };
        if floating::may_float(&density.layers[..count]) {
            self.drop_floating(pos, &mut density);
        }
        density
    }

    /// Fills the lattice between two heights and returns the first layer and how many there are.
    fn fill<const N: usize>(
        &self,
        x: &[f64; N],
        z: &[f64; N],
        shapes: &[[Shape; N]; N],
        layers: &mut [Plane<N>],
    ) -> (usize, usize) {
        // The noise is within -1 to 1, so outside of these heights its sign does not matter.
        let (mut low, mut high) = (f32::MAX, f32::MIN);
        for shape in shapes.as_flattened() {
            low = low.min(shape.base - shape.roughness);
            high = high.max(shape.base + shape.roughness);
        }
        // One layer more on both sides, for the case that a height lies exactly on a layer.
        let layer = |y: f32| ((y - MIN_Y as f32) / CELL as f32) as usize;
        let first = layer(low - KNOWN_DEPTH).saturating_sub(1).min(LAYERS - 1);
        let end = (layer(high) + 3).min(LAYERS);

        let height = |i: usize| MIN_Y as f32 + (i * CELL) as f32;
        let heights = (first..end).map(|i| f64::from(height(i)));
        let computed = &mut layers[..end - first];
        self.rough.sample3(x, heights, z, computed);
        for (i, plane) in computed.iter_mut().enumerate() {
            let y = height(first + i);
            for (row, shapes) in plane.iter_mut().zip(shapes) {
                for (value, shape) in row.iter_mut().zip(shapes) {
                    *value = shape.base - y + shape.roughness * *value;
                }
            }
        }
        (first, end - first)
    }

    /// Takes away rocks that hang in the air. Rarely needed, so it may look further around.
    fn drop_floating(&self, pos: ColumnPos, density: &mut Density) {
        const N: usize = POINTS + 2 * PAD;
        let point = |column: i32| move |i: i32| lattice(column, i - PAD as i32);
        let shapes = self.land.shapes::<N, { N + 8 }>(point(pos.x), point(pos.z));
        let x = std::array::from_fn(|i| point(pos.x)(i as i32));
        let z = std::array::from_fn(|i| point(pos.z)(i as i32));
        let mut around = vec![[[0.0; N]; N]; LAYERS];
        let (first, count) = self.fill(&x, &z, &shapes, &mut around);
        floating::each(&around[..count], |[x, y, z]| {
            let inside = |v: usize| v.checked_sub(PAD).filter(|&v| v < POINTS);
            let y = (first + y).checked_sub(density.first);
            if let (Some(x), Some(y), Some(z)) = (inside(x), y, inside(z)) {
                density.layers[y][z][x] = GONE;
            }
        });
    }
}

/// The density of what was taken away.
const GONE: f32 = -1.0;

/// World position of a lattice point.
pub fn lattice(column: i32, i: i32) -> f64 {
    // `f64`, because the far border of the last column lies outside `i32`.
    f64::from(column) * f64::from(1 << SECTION_BITS) + f64::from(i * CELL as i32)
}

impl Density {
    /// Every block below this height is solid.
    pub fn solid_below(&self) -> i32 {
        MIN_Y + (self.first * CELL) as i32
    }

    /// The density at a lattice point: `layer` counts from the bottom of the world. Where nothing
    /// was computed it is only as high or as low as [`KNOWN_DEPTH`] promises.
    pub fn at_point(&self, layer: usize, x: usize, z: usize) -> f32 {
        match layer.checked_sub(self.first) {
            None => KNOWN_DEPTH,
            Some(i) if i < self.count => self.layers[i][z][x],
            Some(_) => GONE,
        }
    }

    /// No block at or above this height is solid.
    pub fn open_from(&self) -> i32 {
        MIN_Y + ((self.first + self.count - 1) * CELL) as i32
    }

    /// How steep the ground is at a block of its surface, in blocks up per block along: the
    /// gradient of the density. What hangs over is as steep as can be.
    pub fn slope(&self, [x, y, z]: [usize; 3]) -> f32 {
        const STEEPEST: f32 = 100.0;
        // Of the block from the lowest computed layer up.
        let split = |v: usize| (v / CELL, (v % CELL) as f32 / CELL as f32);
        let ((x, tx), (y, ty), (z, tz)) = (split(x), split(y), split(z));
        let at = |dx: usize, dy: usize, dz: usize| self.layers[y + dy][z + dz][x + dx];
        // Along each axis the step from one side of the cell to the other, blended across.
        let along_x = |dy, dz| at(1, dy, dz) - at(0, dy, dz);
        let along_z = |dy, dx| at(dx, dy, 1) - at(dx, dy, 0);
        let along_y = |dz, dx| at(dx, 0, dz) - at(dx, 1, dz);
        let blend = |step: &dyn Fn(usize, usize) -> f32, t: f32, u: f32| {
            lerp(
                lerp(step(0, 0), step(0, 1), u),
                lerp(step(1, 0), step(1, 1), u),
                t,
            )
        };
        let (east, south) = (blend(&along_x, ty, tz), blend(&along_z, ty, tx));
        let down = blend(&along_y, tz, tx);
        let level = f32::sqrt(east * east + south * south);
        if level < STEEPEST * down {
            level / down
        } else {
            STEEPEST
        }
    }

    /// Finds the solid blocks of the layer at `y`.
    pub fn solid(&self, y: i32, out: &mut SolidLayer) {
        if y < self.solid_below() || y >= self.open_from() {
            out.fill(y < self.solid_below());
            return;
        }
        let above = (y - self.solid_below()) as usize;
        let t = (above % CELL) as f32 / CELL as f32;
        let (low, high) = (&self.layers[above / CELL], &self.layers[above / CELL + 1]);
        let mut plane = [[0.0; POINTS]; POINTS];
        for ((row, low), high) in plane.iter_mut().zip(low).zip(high) {
            for i in 0..POINTS {
                row[i] = lerp(low[i], high[i], t);
            }
        }
        let rows = out.as_chunks_mut::<{ SECTION_SIZE as usize }>().0;
        for (z, solid) in rows.iter_mut().enumerate() {
            let t = (z % CELL) as f32 / CELL as f32;
            let (near, far) = (&plane[z / CELL], &plane[z / CELL + 1]);
            let row: [f32; POINTS] = std::array::from_fn(|i| lerp(near[i], far[i], t));
            for (cell, solid) in solid.as_chunks_mut::<CELL>().0.iter_mut().enumerate() {
                let (west, east) = (row[cell], row[cell + 1]);
                for (x, solid) in solid.iter_mut().enumerate() {
                    *solid = lerp(west, east, x as f32 / CELL as f32) > 0.0;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use outcrop_types::{MAX_Y, column_index};
    use proptest::prelude::*;
    use std::collections::{HashMap, HashSet};
    use std::path::Path;

    pub fn content() -> Arc<Content> {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Content::load(&[pack]).unwrap()
    }

    /// What was found out about lattice points, which are given by their numbers from the origin of
    /// the world. Only to save time.
    #[derive(Default)]
    pub struct Known {
        values: HashMap<[i32; 3], f32>,
        floats: HashMap<[i32; 3], bool>,
    }

    /// One lattice point by itself.
    fn value(terrain: &Terrain, known: &mut Known, point: [i32; 3]) -> f32 {
        let make = || compute(terrain, point);
        *known.values.entry(point).or_insert_with(make)
    }

    fn compute(terrain: &Terrain, [x, y, z]: [i32; 3]) -> f32 {
        let at = |v: i32| move |i: i32| f64::from(v + i) * 4.0;
        let [[shape]] = terrain.land.shapes::<1, 9>(at(x), at(z));
        let mut noise = [[[0.0_f32; 1]; 1]; 1];
        let height = std::iter::once(f64::from(y) * 4.0);
        terrain
            .rough
            .sample3(&[at(x)(0)], height, &[at(z)(0)], &mut noise);
        shape.base - (y * 4) as f32 + shape.roughness * noise[0][0][0]
    }

    /// The same, but without the rocks that float.
    pub fn density_at(terrain: &Terrain, known: &mut Known, point: [i32; 3]) -> f32 {
        let value = value(terrain, known, point);
        if value > 0.0 && floats(terrain, known, point) {
            GONE
        } else {
            value
        }
    }

    /// The slow way: one block at a time, every lattice point from its world position, nothing
    /// skipped.
    fn is_solid(terrain: &Terrain, known: &mut Known, x: i32, y: i32, z: i32) -> bool {
        let cell = |v: i32| v.div_euclid(4);
        let t = |v: i32| v.rem_euclid(4) as f32 / 4.0;
        let mut corner = |dx: i32, dy: i32, dz: i32| {
            let point = [cell(x) + dx, cell(y) + dy, cell(z) + dz];
            density_at(terrain, known, point)
        };
        let mut along_y = |dx, dz| lerp(corner(dx, 0, dz), corner(dx, 1, dz), t(y));
        let mut along_z = |dx| lerp(along_y(dx, 0), along_y(dx, 1), t(z));
        lerp(along_z(0), along_z(1), t(x)) > 0.0
    }

    /// Whether a point of rock belongs to a piece that is small and touches nothing.
    fn floats(terrain: &Terrain, known: &mut Known, point: [i32; 3]) -> bool {
        if let Some(&floats) = known.floats.get(&point) {
            return floats;
        }
        let (mut piece, mut seen) = (vec![point], HashSet::from([point]));
        let mut next = 0;
        let mut floats = true;
        while floats && let Some(&at) = piece.get(next) {
            next += 1;
            for i in 0..27 {
                let near = [at[0] + i % 3 - 1, at[1] + i / 9 - 1, at[2] + i / 3 % 3 - 1];
                if value(terrain, known, near) > 0.0 && seen.insert(near) {
                    piece.push(near);
                }
            }
            floats = [0, 2].into_iter().all(|axis| {
                let along = || piece.iter().map(|at| at[axis]);
                along().max().unwrap() - along().min().unwrap() < PAD as i32
            });
        }
        known.floats.insert(point, floats);
        floats
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        /// Also shows that borders match: the reference does not know about columns.
        #[test]
        fn matches_the_slow_reference(
            seed in any::<u64>(),
            column_x in prop_oneof![-40..40, -2_000_000..2_000_000],
            column_z in prop_oneof![-40..40, -2_000_000..2_000_000],
            blocks in prop::collection::vec((0..32, 0_i32..200, 0..32), 64),
        ) {
            let terrain = Terrain::new(seed, content());
            let pos = ColumnPos::new(column_x, column_z);
            let density = terrain.density(pos, &terrain.land.column(pos));
            let mut layer = [false; COLUMN_AREA];
            let mut known = Known::default();
            let (low, high) = (density.solid_below() - 8, density.open_from() + 8);
            for (x, y, z) in blocks {
                let y = (low + y * (high - low) / 200).clamp(MIN_Y, MAX_Y - 1);
                density.solid(y, &mut layer);
                let (world_x, world_z) = (column_x * 32 + x, column_z * 32 + z);
                prop_assert_eq!(
                    layer[column_index(x, z)],
                    is_solid(&terrain, &mut known, world_x, y, world_z),
                    "{} {} {}", world_x, y, world_z
                );
            }
        }
    }

    /// With the rocks that float still there.
    fn undropped(terrain: &Terrain, pos: ColumnPos) -> Density {
        let mut layers = [[[0.0; POINTS]; POINTS]; LAYERS];
        let [x, z] = [pos.x, pos.z].map(|v| std::array::from_fn(|i| lattice(v, i as i32)));
        let shapes = terrain.land.column(pos).shapes;
        let (first, count) = terrain.fill(&x, &z, &shapes, &mut layers);
        Density {
            first,
            count,
            layers,
        }
    }

    /// Seed 1 has a rock in the air here, across the border of two columns. If the terrain changes,
    /// look for another one: few places have any, so neither the hashes nor the test above need to
    /// come across one.
    #[test]
    fn a_rock_that_floats_across_a_border_is_gone_on_both_sides() {
        const WEST: ColumnPos = ColumnPos::new(42, 35);
        let terrain = Terrain::new(1, content());
        let mut known = Known::default();
        // The blocks that each column loses at the border.
        let [west, east] = [(WEST, 31), (WEST.offset(1, 0), 0)].map(|(pos, border)| {
            let before = undropped(&terrain, pos);
            let after = terrain.density(pos, &terrain.land.column(pos));
            assert_eq!((after.first, after.count), (before.first, before.count));
            // The rock is gone as a whole, and nothing else has changed.
            let mut gone = 0;
            for y in 0..before.count {
                for (z, x) in (0..POINTS).flat_map(|z| (0..POINTS).map(move |x| (z, x))) {
                    let was = before.layers[y][z][x];
                    let point = [
                        pos.x * CELLS as i32 + x as i32,
                        MIN_Y / CELL as i32 + (before.first + y) as i32,
                        pos.z * CELLS as i32 + z as i32,
                    ];
                    let floats = was > 0.0 && floats(&terrain, &mut known, point);
                    gone += usize::from(floats);
                    let expected = if floats { GONE } else { was };
                    assert_eq!(after.layers[y][z][x], expected, "{pos:?} {x} {y} {z}");
                }
            }
            assert!(gone > 0, "no rock floats in {pos:?} any more");

            let mut lost = HashSet::new();
            let (mut was, mut is) = ([false; COLUMN_AREA], [false; COLUMN_AREA]);
            for y in before.solid_below()..before.open_from() {
                before.solid(y, &mut was);
                after.solid(y, &mut is);
                assert!(
                    was.iter().zip(&is).all(|(was, is)| was >= is),
                    "more at {y}"
                );
                let border = (0..SECTION_SIZE).map(|z| (z, column_index(border, z)));
                lost.extend(
                    border
                        .filter(|&(_, i)| was[i] && !is[i])
                        .map(|(z, _)| (y, z)),
                );
            }
            lost
        });
        assert!(
            !west.is_disjoint(&east),
            "it does not cross: {west:?} {east:?}"
        );
    }

    #[test]
    fn far_corners_of_the_world_do_not_panic() {
        let terrain = Terrain::new(3, content());
        for x in [
            i32::MIN,
            i32::MIN >> SECTION_BITS,
            i32::MAX >> SECTION_BITS,
            i32::MAX,
        ] {
            let pos = ColumnPos::new(x, x);
            let density = terrain.density(pos, &terrain.land.column(pos));
            density.solid(64, &mut [false; COLUMN_AREA]);
        }
    }
}
