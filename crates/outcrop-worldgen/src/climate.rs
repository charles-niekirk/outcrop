//! Slow 2D fields that say what kind of land a place has, and the splines that turn them into
//! the shape of the terrain. Which biome a place has follows from the same fields, see `biome`.

use outcrop_content::Relief;

use crate::noise::{Fractal, Seeds};
use crate::spline::Spline;

/// The climate at one point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Climate {
    /// -1 is the middle of an ocean, 0 the coast, 1 far inland.
    pub continentalness: f32,
    /// -1 is young and mountainous, 1 is worn flat.
    pub erosion: f32,
    /// 0 to 1, with 1 along the crests of mountain ranges.
    pub ridges: f32,
    /// Rolling ground, -1 to 1.
    pub hills: f32,
    /// Above 0 the ground breaks up into cliffs and overhangs.
    pub crags: f32,
    /// -1 is the coldest. This and humidity only decide about the biome.
    pub temperature: f32,
    /// -1 is the driest.
    pub humidity: f32,
}

/// What the terrain does at one point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// The height of the ground if it were not rough, as a world y.
    pub base: f32,
    /// How many blocks the 3D noise moves the ground up or down at most.
    pub roughness: f32,
}

#[derive(Debug)]
pub struct ClimateNoise {
    warp_x: Fractal<2>,
    warp_z: Fractal<2>,
    continents: Fractal<5>,
    erosion: Fractal<3>,
    ridges: Fractal<4>,
    hills: Fractal<3>,
    crags: Fractal<2>,
    temperature: Fractal<4>,
    humidity: Fractal<4>,
}

/// How far the domain warp moves a point, in blocks. It bends coasts and ranges.
const WARP: f64 = 70.0;

impl ClimateNoise {
    pub fn new(seed: u64) -> Self {
        // The stream numbers are part of the terrain: changing one changes the world. 8 is the
        // roughness in `density`, and 9 the patches in `surface`. 19 was picked so that seed 1, the
        // default, starts on a plain.
        Self {
            warp_x: Fractal::flat(Seeds::new(seed, 1), 380.0),
            warp_z: Fractal::flat(Seeds::new(seed, 2), 380.0),
            continents: Fractal::flat(Seeds::new(seed, 3), 1500.0),
            erosion: Fractal::flat(Seeds::new(seed, 4), 1100.0),
            ridges: Fractal::flat(Seeds::new(seed, 5), 620.0),
            hills: Fractal::flat(Seeds::new(seed, 6), 170.0),
            crags: Fractal::flat(Seeds::new(seed, 7), 420.0),
            temperature: Fractal::flat(Seeds::new(seed, 19), 1700.0),
            humidity: Fractal::flat(Seeds::new(seed, 11), 1300.0),
        }
    }

    pub fn sample<const N: usize>(&self, x: &[f64; N], z: &[f64; N]) -> [Climate; N] {
        let dx = self.warp_x.sample2(x, z);
        let dz = self.warp_z.sample2(x, z);
        let warped_x: [f64; N] = std::array::from_fn(|i| x[i] + WARP * f64::from(dx[i]));
        let warped_z: [f64; N] = std::array::from_fn(|i| z[i] + WARP * f64::from(dz[i]));
        let continentalness = self.continents.sample2(&warped_x, &warped_z);
        let erosion = self.erosion.sample2(&warped_x, &warped_z);
        let ridges = self.ridges.sample2(&warped_x, &warped_z);
        let hills = self.hills.sample2(x, z);
        let crags = self.crags.sample2(x, z);
        let temperature = self.temperature.sample2(&warped_x, &warped_z);
        let humidity = self.humidity.sample2(&warped_x, &warped_z);
        std::array::from_fn(|i| Climate {
            continentalness: continentalness[i],
            erosion: erosion[i],
            ridges: crest(ridges[i]),
            hills: hills[i],
            crags: crags[i],
            temperature: temperature[i],
            humidity: humidity[i],
        })
    }
}

/// Folds noise so that the lines where it crosses zero become crests.
fn crest(noise: f32) -> f32 {
    let slope = 1.0 - noise.abs().min(1.0);
    slope * slope
}

#[derive(Debug)]
pub struct Shaper {
    /// Continentalness to the height of flat land or sea floor.
    land: Spline<8>,
    /// Continentalness to how much of the mountains is there, 0 to 1.
    inland: Spline<2>,
    /// Erosion to the height of the crests above the land.
    mountains: Spline<5>,
    /// Erosion to the height of the hills.
    hills: Spline<4>,
    /// Erosion to roughness where there are crags.
    rough: Spline<4>,
    /// Crags to the share of that roughness, 0 to 1.
    broken: Spline<2>,
}

/// Roughness everywhere, so that no slope is perfectly smooth.
const LEAST_ROUGHNESS: f32 = 2.0;
/// More of it on mountains, per block of their height.
const MOUNTAIN_ROUGHNESS: f32 = 0.06;

impl Shaper {
    pub fn new() -> Self {
        Self {
            land: Spline::new([
                (-0.9, 8.0),
                (-0.5, 26.0),
                (-0.22, 46.0),
                (-0.1, 60.0),
                (0.0, 67.0),
                (0.15, 71.0),
                (0.5, 84.0),
                (0.9, 104.0),
            ]),
            inland: Spline::new([(-0.12, 0.0), (0.3, 1.0)]),
            mountains: Spline::new([
                (-0.7, 165.0),
                (-0.35, 110.0),
                (-0.05, 38.0),
                (0.2, 8.0),
                (0.6, 0.0),
            ]),
            hills: Spline::new([(-0.6, 16.0), (-0.1, 13.0), (0.25, 6.0), (0.7, 3.0)]),
            rough: Spline::new([(-0.6, 66.0), (-0.1, 47.0), (0.25, 26.0), (0.7, 6.0)]),
            broken: Spline::new([(0.05, 0.0), (0.45, 1.0)]),
        }
    }

    /// The shape of the land. `relief` is how much of the hills and crags the biomes there leave.
    /// It may only take away, so that the splines alone say how high and how rough land can get.
    pub fn shape(&self, climate: &Climate, relief: &Relief) -> Shape {
        let inland = self.inland.at(climate.continentalness);
        let mountains = self.mountains.at(climate.erosion) * climate.ridges * inland;
        let hills = self.hills.at(climate.erosion) * climate.hills * relief.hills;
        let broken = self.broken.at(climate.crags) * relief.crags;
        Shape {
            base: self.land.at(climate.continentalness) + mountains + hills,
            // The sea floor stays calm, or it would break the surface everywhere.
            roughness: LEAST_ROUGHNESS
                + MOUNTAIN_ROUGHNESS * mountains
                + broken * self.rough.at(climate.erosion) * (0.15 + 0.85 * inland),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use outcrop_types::{MAX_Y, MIN_Y};

    /// The extremes of the splines, all at once, stay inside the world.
    #[test]
    fn terrain_fits_the_world() {
        let shaper = Shaper::new();
        let rough =
            LEAST_ROUGHNESS + MOUNTAIN_ROUGHNESS * shaper.mountains.max() + shaper.rough.max();
        let hills = shaper.hills.max();
        let top = shaper.land.max() + shaper.mountains.max() + hills + rough;
        assert!(top < MAX_Y as f32 - 16.0, "{top}");
        let bottom = shaper.land.at(-1.0) - hills - rough;
        assert!(bottom > MIN_Y as f32 + 32.0, "{bottom}");
    }

    #[test]
    fn crests_are_where_the_noise_crosses_zero() {
        assert_eq!(crest(0.0), 1.0);
        assert_eq!(crest(1.0), 0.0);
        assert_eq!(crest(-0.5), crest(0.5));
        assert!(crest(0.1) > crest(0.2));
    }
}
