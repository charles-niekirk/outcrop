//! How loud something is from where it is heard, and to which side.

use glam::DVec3;

use crate::{Listener, Loop, SoundId};

/// Up to here a sound is as loud as it gets.
pub const NEAR: f64 = 2.0;
/// How far to one side a sound is put at most, of 1 for a single ear.
const SIDE: f64 = 0.8;

/// How many blocks away a sound is heard at all.
pub fn reach(id: SoundId) -> f64 {
    match id {
        SoundId::Step(_) => 16.0,
        SoundId::Break(_) | SoundId::Place(_) | SoundId::Splash => 24.0,
        SoundId::Drip => 20.0,
        // Not in the world.
        SoundId::Click => 16.0,
    }
}

pub fn loop_reach(which: Loop) -> f64 {
    match which {
        Loop::Water => 14.0,
        Loop::Cave => 16.0,
    }
}

/// The share of its loudness that a sound has at `distance`: all of it up to [`NEAR`], none of it
/// from `reach` on, and smoothly less in between, most steeply close by.
pub fn falloff(distance: f64, reach: f64) -> f32 {
    let left = ((reach - distance) / (reach - NEAR)).clamp(0.0, 1.0);
    (left * left) as f32
}

/// Of a sound at a place, or in the ears with `None`. Zero for what is no number.
pub fn distance_gain(listener: &Listener, at: Option<DVec3>, reach: f64) -> f32 {
    let Some(at) = at else {
        return 1.0;
    };
    // In `f64`, so that it is as exact far from the start of the world as near it.
    let distance = at.distance(listener.position);
    if distance.is_finite() {
        falloff(distance, reach)
    } else {
        0.0
    }
}

/// From -1 for the left ear alone to 1 for the right, as kira counts it. Nothing that is close
/// to the middle of the head is put far to a side.
pub fn panning(listener: &Listener, at: Option<DVec3>) -> f32 {
    let Some(at) = at else {
        return 0.0;
    };
    let away = at - listener.position;
    let (sin, cos) = f64::from(listener.yaw).sin_cos();
    // Looking to -Z, the right is +X; looking to +X, it is +Z.
    let right = away.x * cos + away.z * sin;
    let pan = SIDE * right / away.length().max(NEAR);
    if pan.is_finite() { pan as f32 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::{FRAC_PI_2, PI};

    use outcrop_content::Material;
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn full_nearby_nothing_far_away_and_ever_less_in_between() {
        let reach = 16.0;
        assert_eq!(falloff(0.0, reach), 1.0);
        assert_eq!(falloff(NEAR, reach), 1.0);
        assert_eq!(falloff(reach, reach), 0.0);
        assert_eq!(falloff(1.0e9, reach), 0.0);
        assert!((falloff(9.0, reach) - 0.25).abs() < 1.0e-6);
        let mut before = 1.0;
        for i in 1..200 {
            let now = falloff(f64::from(i) * 0.1, reach);
            assert!(now <= before, "louder at {i}");
            // No step that could be heard.
            assert!(before - now < 0.02, "a jump at {i}");
            before = now;
        }
    }

    #[test]
    fn distance_is_taken_before_the_numbers_get_coarse() {
        let far = DVec3::new(30_000_000.0, 64.0, -30_000_000.0);
        let listener = Listener {
            position: far,
            yaw: 0.0,
        };
        let id = SoundId::Break(Material::Stone);
        let at = |x| Some(far + DVec3::X * x);
        assert_eq!(distance_gain(&listener, at(1.0), reach(id)), 1.0);
        assert!((distance_gain(&listener, at(13.0), reach(id)) - 0.25).abs() < 1.0e-6);
        assert!(panning(&listener, at(3.0)) > 0.7);
        assert_eq!(distance_gain(&listener, None, reach(id)), 1.0);
    }

    #[test]
    fn what_is_east_is_right_of_who_looks_north() {
        let looking = |yaw| Listener {
            position: DVec3::ZERO,
            yaw,
        };
        let east = Some(DVec3::new(5.0, 0.0, 0.0));
        let south = Some(DVec3::new(0.0, 0.0, 5.0));
        assert!((panning(&looking(0.0), east) - SIDE as f32).abs() < 1.0e-6);
        assert!((panning(&looking(PI), east) + SIDE as f32).abs() < 1.0e-6);
        // Looking east, the south is on the right, and the east straight ahead.
        assert!((panning(&looking(FRAC_PI_2), south) - SIDE as f32).abs() < 1.0e-6);
        assert!(panning(&looking(FRAC_PI_2), east).abs() < 1.0e-6);
        // Own feet are in the middle.
        assert_eq!(
            panning(&looking(1.0), Some(DVec3::new(0.0, -1.6, 0.0))),
            0.0
        );
        assert!(panning(&looking(0.0), Some(DVec3::new(0.3, -1.6, 0.0))) < 0.2);
        assert_eq!(panning(&looking(0.0), None), 0.0);
    }

    proptest! {
        #[test]
        fn gain_and_panning_stay_in_range(
            x in -1.0e12f64..1.0e12, y in -1.0e3f64..1.0e3, z in -40.0f64..40.0,
            yaw in -10.0f32..10.0,
        ) {
            let listener = Listener { position: DVec3::ZERO, yaw };
            let at = Some(DVec3::new(x, y, z));
            prop_assert!((0.0..=1.0).contains(&distance_gain(&listener, at, 24.0)));
            prop_assert!(panning(&listener, at).abs() <= SIDE as f32 + 1.0e-6);
        }
    }

    #[test]
    fn what_is_no_number_is_not_heard() {
        let listener = Listener::default();
        let nowhere = Some(DVec3::new(f64::NAN, 0.0, 0.0));
        assert_eq!(distance_gain(&listener, nowhere, 16.0), 0.0);
        assert_eq!(panning(&listener, nowhere), 0.0);
    }
}
