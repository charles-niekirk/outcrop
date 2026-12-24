//! Which blocks are solid.
//!
//! Density is above zero in the ground. It is sampled on a lattice of 4×4×4 blocks and
//! interpolated in between. Lattice points on a border belong to both columns, and are computed
//! from their world position, so both columns see the same ground there.

use outcrop_types::{COLUMN_AREA, ColumnPos, MIN_Y, SECTION_BITS, SECTION_SIZE, WORLD_HEIGHT};

use crate::climate::{ClimateNoise, Shape, Shaper};
use crate::noise::{Fractal, Seeds, lerp};

/// Blocks between lattice points.
const CELL: usize = 4;
const CELLS: usize = SECTION_SIZE as usize / CELL;
/// Lattice points along each side of a column, both borders included.
const POINTS: usize = CELLS + 1;
/// Lattice layers from `MIN_Y` to `MAX_Y`, both included.
const LAYERS: usize = WORLD_HEIGHT as usize / CELL + 1;

type Plane = [[f32; POINTS]; POINTS];

/// Which blocks of one layer are solid, in `column_index` order.
pub type SolidLayer = [bool; COLUMN_AREA];

#[derive(Debug)]
pub struct Terrain {
    climate: ClimateNoise,
    shaper: Shaper,
    rough: Fractal<3>,
}

/// The density of one column.
pub struct Density {
    /// Lattice layers that were computed, and the first of them. Everything below is solid and
    /// everything above is open.
    first: usize,
    count: usize,
    layers: [Plane; LAYERS],
}

impl Terrain {
    pub fn new(seed: u64) -> Self {
        Self {
            climate: ClimateNoise::new(seed),
            shaper: Shaper::new(),
            rough: Fractal::solid(Seeds::new(seed, 8), 84.0, 1.3),
        }
    }

    pub fn shapes<const N: usize>(&self, x: &[f64; N], z: &[f64; N]) -> [Shape; N] {
        self.climate
            .sample(x, z)
            .map(|climate| self.shaper.shape(&climate))
    }

    pub fn density(&self, pos: ColumnPos) -> Density {
        let x: [f64; POINTS] = std::array::from_fn(|i| lattice(pos.x, i));
        let z: [f64; POINTS] = std::array::from_fn(|i| lattice(pos.z, i));
        let shapes = z.map(|z| self.shapes(&x, &[z; POINTS]));

        // The noise is within -1 to 1, so outside of these heights its sign does not matter.
        let (mut low, mut high) = (f32::MAX, f32::MIN);
        for shape in shapes.as_flattened() {
            low = low.min(shape.base - shape.roughness);
            high = high.max(shape.base + shape.roughness);
        }
        // One layer more on both sides, for the case that a height lies exactly on a layer.
        let layer = |y: f32| ((y - MIN_Y as f32) / CELL as f32) as usize;
        let first = layer(low).saturating_sub(1).min(LAYERS - 1);
        let end = (layer(high) + 3).min(LAYERS);

        let mut layers = [[[0.0; POINTS]; POINTS]; LAYERS];
        let height = |i: usize| MIN_Y as f32 + (i * CELL) as f32;
        let heights = (first..end).map(|i| f64::from(height(i)));
        let computed = &mut layers[..end - first];
        self.rough.sample3(&x, heights, &z, computed);
        for (i, plane) in computed.iter_mut().enumerate() {
            let y = height(first + i);
            for (row, shapes) in plane.iter_mut().zip(&shapes) {
                for (value, shape) in row.iter_mut().zip(shapes) {
                    *value = shape.base - y + shape.roughness * *value;
                }
            }
        }
        Density {
            first,
            count: end - first,
            layers,
        }
    }
}

/// World position of a lattice point.
fn lattice(column: i32, i: usize) -> f64 {
    // `f64`, because the far border of the last column lies outside `i32`.
    f64::from(column) * f64::from(1 << SECTION_BITS) + (i * CELL) as f64
}

impl Density {
    /// Every block below this height is solid.
    pub fn solid_below(&self) -> i32 {
        MIN_Y + (self.first * CELL) as i32
    }

    /// No block at or above this height is solid.
    pub fn open_from(&self) -> i32 {
        MIN_Y + ((self.first + self.count - 1) * CELL) as i32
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
        let mut plane: Plane = [[0.0; POINTS]; POINTS];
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
mod tests {
    use super::*;
    use outcrop_types::{MAX_Y, column_index};
    use proptest::prelude::*;

    /// The slow way: one block at a time, every lattice point from its world position, nothing
    /// skipped.
    fn is_solid(terrain: &Terrain, x: i32, y: i32, z: i32) -> bool {
        let cell = |v: i32| v.div_euclid(4) * 4;
        let t = |v: i32| v.rem_euclid(4) as f32 / 4.0;
        let corner = |dx: i32, dy: i32, dz: i32| {
            let at = |v: i32, d: i32| [f64::from(cell(v)) + f64::from(d * 4)];
            let (x, y, z) = (at(x, dx), at(y, dy), at(z, dz));
            let [shape] = terrain.shapes(&x, &z);
            let mut noise = [[[0.0]]];
            terrain.rough.sample3(&x, y.into_iter(), &z, &mut noise);
            shape.base - y[0] as f32 + shape.roughness * noise[0][0][0]
        };
        let along_y = |dx, dz| lerp(corner(dx, 0, dz), corner(dx, 1, dz), t(y));
        let along_z = |dx| lerp(along_y(dx, 0), along_y(dx, 1), t(z));
        lerp(along_z(0), along_z(1), t(x)) > 0.0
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
            let terrain = Terrain::new(seed);
            let density = terrain.density(ColumnPos::new(column_x, column_z));
            let mut layer = [false; COLUMN_AREA];
            let (low, high) = (density.solid_below() - 8, density.open_from() + 8);
            for (x, y, z) in blocks {
                let y = (low + y * (high - low) / 200).clamp(MIN_Y, MAX_Y - 1);
                density.solid(y, &mut layer);
                let (world_x, world_z) = (column_x * 32 + x, column_z * 32 + z);
                prop_assert_eq!(
                    layer[column_index(x, z)],
                    is_solid(&terrain, world_x, y, world_z),
                    "{} {} {}", world_x, y, world_z
                );
            }
        }
    }

    #[test]
    fn far_corners_of_the_world_do_not_panic() {
        let terrain = Terrain::new(3);
        for x in [
            i32::MIN,
            i32::MIN >> SECTION_BITS,
            i32::MAX >> SECTION_BITS,
            i32::MAX,
        ] {
            let density = terrain.density(ColumnPos::new(x, x));
            density.solid(64, &mut [false; COLUMN_AREA]);
        }
    }
}
