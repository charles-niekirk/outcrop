//! Flying without a body, until there are physics (PR-202).

use glam::DVec3;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::{Action, ActionState, Axis};

/// How far the eyes are above the feet, in blocks.
pub const EYE_HEIGHT: f64 = 1.62;

/// Blocks per second.
const SPEED: f64 = 24.0;
const SPRINT_SPEED: f64 = 96.0;
/// Per second. The difference to the wanted speed falls to about a third in 1 / 7 s.
const RESPONSE: f64 = 7.0;

/// Where the player is and looks, and how fast they fly.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fly {
    /// Of the feet, in blocks.
    pub position: DVec3,
    /// Blocks per second.
    pub velocity: DVec3,
    /// Radians, as in `MoveInput`. Between -π and π.
    pub yaw: f32,
    /// Radians.
    pub pitch: f32,
}

impl Fly {
    /// Moves on by `dt` seconds. Forward is where the player looks, but always level.
    pub fn update(&mut self, actions: &ActionState, dt: f64) {
        self.look(
            self.yaw + actions.axis(Axis::Turn),
            self.pitch + actions.axis(Axis::Tilt),
        );
        let (sin, cos) = f64::from(self.yaw).sin_cos();
        let [advance, strafe, climb] =
            [Axis::Advance, Axis::Strafe, Axis::Climb].map(|axis| f64::from(actions.axis(axis)));
        let level = DVec3::new(sin, 0.0, -cos) * advance + DVec3::new(cos, 0.0, sin) * strafe;
        let speed = if actions.held(Action::Sprint) {
            SPRINT_SPEED
        } else {
            SPEED
        };
        let wanted = (level + DVec3::Y * climb).clamp_length_max(1.0) * speed;

        // The exact solution, so that the way does not depend on the frame rate.
        let excess = self.velocity - wanted;
        let left = (-RESPONSE * dt).exp();
        self.position += wanted * dt + excess * ((1.0 - left) / RESPONSE);
        self.velocity = wanted + excess * left;
        // Otherwise it would creep on for ever.
        if wanted == DVec3::ZERO && self.velocity.length_squared() < 1.0e-4 {
            self.velocity = DVec3::ZERO;
        }
    }

    pub fn look(&mut self, yaw: f32, pitch: f32) {
        self.yaw = if yaw.abs() > PI {
            (yaw + PI).rem_euclid(TAU) - PI
        } else {
            yaw
        };
        self.pitch = pitch.clamp(-FRAC_PI_2, FRAC_PI_2);
    }

    /// Puts the player somewhere, standing still.
    pub fn teleport(&mut self, position: DVec3) {
        self.position = position;
        self.velocity = DVec3::ZERO;
    }

    pub fn eye(&self) -> DVec3 {
        self.position + DVec3::Y * EYE_HEIGHT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flying(actions: &[Action], yaw: f32, seconds: f64, frames: u32) -> Fly {
        let mut state = ActionState::default();
        actions.iter().for_each(|action| state.press(*action));
        let mut fly = Fly::default();
        fly.look(yaw, 0.0);
        for _ in 0..frames {
            fly.update(&state, seconds / f64::from(frames));
        }
        fly
    }

    #[test]
    fn directions_follow_the_conventions() {
        let near = |a: DVec3, b: DVec3| assert!((a - b).length() < 1.0e-4, "{a} {b}");
        let way = |actions: &[Action], yaw| flying(actions, yaw, 1.0, 10).position.normalize();
        near(way(&[Action::MoveForward], 0.0), DVec3::NEG_Z);
        near(way(&[Action::MoveForward], FRAC_PI_2), DVec3::X);
        near(way(&[Action::MoveRight], 0.0), DVec3::X);
        near(way(&[Action::MoveLeft], FRAC_PI_2), DVec3::NEG_Z);
        near(way(&[Action::MoveBack], 0.0), DVec3::Z);
        near(way(&[Action::Rise], 1.0), DVec3::Y);
        near(way(&[Action::Sink], 1.0), DVec3::NEG_Y);
    }

    #[test]
    fn speeds_up_to_the_limit_also_diagonally() {
        for (actions, limit) in [
            (vec![Action::MoveForward], SPEED),
            (vec![Action::MoveForward, Action::MoveRight], SPEED),
            (
                vec![Action::MoveForward, Action::Rise, Action::Sprint],
                SPRINT_SPEED,
            ),
        ] {
            let early = flying(&actions, 0.3, 0.1, 5).velocity.length();
            assert!(early > 0.2 * limit && early < 0.8 * limit, "{early}");
            let late = flying(&actions, 0.3, 3.0, 5).velocity.length();
            assert!((late - limit).abs() < 1.0e-3, "{late}");
        }
    }

    #[test]
    fn the_frame_rate_does_not_matter() {
        let slow = flying(&[Action::MoveForward], 0.7, 2.0, 7);
        let fast = flying(&[Action::MoveForward], 0.7, 2.0, 500);
        assert!((slow.position - fast.position).length() < 1.0e-6);
    }

    #[test]
    fn comes_to_a_full_stop() {
        let mut fly = flying(&[Action::MoveForward, Action::Sprint], 0.0, 2.0, 100);
        for _ in 0..300 {
            fly.update(&ActionState::default(), 0.01);
        }
        assert_eq!(fly.velocity, DVec3::ZERO);
    }

    #[test]
    fn looking_stops_straight_up_and_goes_round() {
        let mut fly = Fly::default();
        let mut actions = ActionState::default();
        actions.look(4.0, 9.0);
        fly.update(&actions, 0.01);
        assert!((fly.yaw - (4.0 - TAU)).abs() < 1.0e-6);
        assert_eq!(fly.pitch, FRAC_PI_2);
    }
}
