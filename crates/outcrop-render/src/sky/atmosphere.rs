//! The colours of the sky and of its light at one time of day. Sky, fog and terrain all go by
//! these, through the frame uniform.

use std::f32::consts::TAU;

use glam::{Vec2, Vec3};
use outcrop_types::{NIGHT_DAYLIGHT, daylight_at};

/// How far the sun's path leans towards the south, in radians.
const TILT: f32 = 0.35;

// Linear RGB.
const DAY_ZENITH: Vec3 = Vec3::new(0.13, 0.32, 0.76);
const DAY_HORIZON: Vec3 = Vec3::new(0.46, 0.66, 0.90);
const DUSK_ZENITH: Vec3 = Vec3::new(0.055, 0.095, 0.30);
const DUSK_HORIZON: Vec3 = Vec3::new(0.34, 0.27, 0.35);
const NIGHT_ZENITH: Vec3 = Vec3::new(0.0018, 0.0032, 0.011);
const NIGHT_HORIZON: Vec3 = Vec3::new(0.009, 0.015, 0.034);
/// Low over the sun at dawn and dusk.
const GLOW: Vec3 = Vec3::new(0.95, 0.33, 0.07);

/// What sky light looks like on a surface at night, on top of its lower level: cool, and bright
/// enough to find the way by. A cave without a lamp stays far darker.
const NIGHT_LIGHT: Vec3 = Vec3::new(2.0, 2.6, 4.2);
/// And how it is coloured while the sun is low.
const DAWN_LIGHT: Vec3 = Vec3::new(1.1, 0.92, 0.78);

/// The sky at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Atmosphere {
    /// Towards the sun. The moon is opposite.
    pub sun: Vec3,
    /// Along the sun's way, at right angles to it. With [`Self::axis`] it makes the frame that
    /// the stars stand still in.
    pub along: Vec3,
    /// What the sky turns about.
    pub axis: Vec3,
    pub zenith: Vec3,
    /// Away from the sun. Also the colour of fog there.
    pub horizon: Vec3,
    pub glow: Vec3,
    /// How much of [`Self::glow`] there is at the horizon below the sun, 0 to 1.
    pub glow_strength: f32,
    /// The sun's direction over the ground, of length 1.
    pub glow_towards: Vec2,
    /// See [`outcrop_types::daylight`].
    pub daylight: f32,
    /// The colour of sky light on surfaces. White by day.
    pub sky_light: Vec3,
    /// How well the stars show, 0 to 1.
    pub stars: f32,
}

impl Atmosphere {
    /// `time_of_day` as `WorldTime::day_fraction`: 0.0 sunrise, 0.25 noon.
    pub fn at(time_of_day: f32) -> Self {
        let (sin, cos) = (time_of_day.fract() * TAU).sin_cos();
        let east = Vec3::X;
        // Where the sun stands at noon.
        let noon = Vec3::new(0.0, TILT.cos(), TILT.sin());
        let sun = east * cos + noon * sin;
        let along = noon * cos - east * sin;
        let axis = east.cross(noon);

        let height = sun.y;
        let by_height = |day: Vec3, dusk: Vec3, night: Vec3| {
            if height >= 0.0 {
                dusk.lerp(day, smoothstep(0.0, 0.4, height))
            } else {
                dusk.lerp(night, smoothstep(0.0, 0.3, -height))
            }
        };
        let glow_strength = 0.9 * (1.0 - smoothstep(0.0, 0.35, height.abs()));
        let daylight = daylight_at(time_of_day);
        let by_day = (daylight - NIGHT_DAYLIGHT) / (1.0 - NIGHT_DAYLIGHT);
        Self {
            sun,
            along,
            axis,
            zenith: by_height(DAY_ZENITH, DUSK_ZENITH, NIGHT_ZENITH),
            horizon: by_height(DAY_HORIZON, DUSK_HORIZON, NIGHT_HORIZON),
            glow: GLOW,
            glow_strength,
            glow_towards: Vec2::new(sun.x, sun.z).normalize_or(Vec2::X),
            daylight,
            sky_light: NIGHT_LIGHT.lerp(Vec3::ONE, by_day)
                * Vec3::ONE.lerp(DAWN_LIGHT, glow_strength),
            stars: smoothstep(0.02, 0.25, -height),
        }
    }
}

fn smoothstep(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: f32 = 0.25;
    const MIDNIGHT: f32 = 0.75;

    #[test]
    fn the_sun_rises_in_the_east_and_stands_in_the_south_at_noon() {
        let at = |time| Atmosphere::at(time).sun;
        assert!(at(0.0).abs_diff_eq(Vec3::X, 1e-6));
        assert!(at(NOON).y > 0.9 && at(NOON).z > 0.3);
        assert!(at(0.5).abs_diff_eq(Vec3::NEG_X, 1e-6));
        assert!(at(MIDNIGHT).y < -0.9);
        for time in [0.0, 0.1, 0.4, 0.62, 0.9] {
            let sky = Atmosphere::at(time);
            let frame = [sky.sun, sky.along, sky.axis];
            for (i, a) in frame.iter().enumerate() {
                for (j, b) in frame.iter().enumerate() {
                    let expected = f32::from(u8::from(i == j));
                    assert!((a.dot(*b) - expected).abs() < 1e-6, "{time}");
                }
            }
        }
    }

    #[test]
    fn noon_leaves_the_light_alone_and_has_neither_glow_nor_stars() {
        let noon = Atmosphere::at(NOON);
        assert_eq!(noon.sky_light, Vec3::ONE);
        assert_eq!(
            (noon.daylight, noon.glow_strength, noon.stars),
            (1.0, 0.0, 0.0)
        );
        assert_eq!((noon.zenith, noon.horizon), (DAY_ZENITH, DAY_HORIZON));
        let night = Atmosphere::at(MIDNIGHT);
        assert_eq!(night.daylight, NIGHT_DAYLIGHT);
        assert_eq!((night.glow_strength, night.stars), (0.0, 1.0));
        assert_eq!(night.sky_light, NIGHT_LIGHT);
    }

    /// Ten seconds of the game, 200 ticks, or about one part in 2400 of a day.
    #[test]
    fn nothing_changes_by_leaps() {
        const STEPS: u32 = 24_000;
        let colours = |sky: Atmosphere| {
            [
                sky.zenith,
                sky.horizon,
                sky.glow * sky.glow_strength,
                sky.sky_light,
                Vec3::new(sky.daylight, sky.stars, 0.0),
            ]
        };
        let mut last = colours(Atmosphere::at(1.0 - 1.0 / STEPS as f32));
        for step in 0..STEPS {
            let now = colours(Atmosphere::at(step as f32 / STEPS as f32));
            for (i, (a, b)) in last.iter().zip(now).enumerate() {
                assert!(a.distance(b) < 0.006, "{step} {i}: {a} to {b}");
            }
            last = now;
        }
    }
}
