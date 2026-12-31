//! What moves, and what it wants.

use glam::DVec3;

use crate::{Aabb, GRAVITY};

/// The size of a body and how it moves. Creatures will have their own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    /// Along x and along z, in blocks.
    pub width: f64,
    pub height: f64,
    /// How high a ledge it walks up without a jump.
    pub step_height: f64,
    /// Blocks per second.
    pub walk_speed: f64,
    pub sprint_speed: f64,
    pub sneak_speed: f64,
    /// How high its feet get in a jump.
    pub jump_height: f64,
    /// Whether flowing water takes it along.
    pub drifts: bool,
}

impl Body {
    pub const PLAYER: Self = Self {
        width: 0.6,
        height: 1.8,
        step_height: 0.6,
        walk_speed: 4.3,
        sprint_speed: 5.6,
        sneak_speed: 1.3,
        // A little more than 1.25, so that rounding never makes it less.
        jump_height: 1.252,
        drifts: true,
    };

    /// The box of a body whose feet are centred at `feet`.
    #[inline]
    pub fn bounds(&self, feet: DVec3) -> Aabb {
        let half = self.width / 2.0;
        Aabb::new(
            DVec3::new(feet.x - half, feet.y, feet.z - half),
            DVec3::new(feet.x + half, feet.y + self.height, feet.z + half),
        )
    }

    /// Blocks per second upwards at the start of a jump.
    pub fn jump_speed(&self) -> f64 {
        (2.0 * GRAVITY * self.jump_height).sqrt()
    }
}

/// A body in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyState {
    pub body: Body,
    /// Centre of the feet.
    pub position: DVec3,
    /// Blocks per second.
    pub velocity: DVec3,
    /// Whether it stood on something after the last step.
    pub on_ground: bool,
}

impl BodyState {
    /// Standing still. Whether on something shows after the first step.
    pub fn new(body: Body, position: DVec3) -> Self {
        Self {
            body,
            position,
            velocity: DVec3::ZERO,
            on_ground: false,
        }
    }

    pub fn bounds(&self) -> Aabb {
        self.body.bounds(self.position)
    }
}

/// What the body wants to do in a step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MoveIntent {
    /// -1 back to 1 forward, as seen from `yaw`. Always level.
    pub forward: f32,
    /// -1 left to 1 right.
    pub strafe: f32,
    /// Radians, as in `MoveInput`: 0 is north, and it grows towards the east.
    pub yaw: f32,
    /// Jumps from the ground, and swims up.
    pub jump: bool,
    /// Walks slowly without falling off ledges, and dives.
    pub sneak: bool,
    pub sprint: bool,
}
