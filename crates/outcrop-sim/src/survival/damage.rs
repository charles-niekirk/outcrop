//! Health, and the one way to lose it.
//!
//! Whatever hurts says so to [`Harm::damage`], for players and for whatever else will have
//! [`Health`], and [`apply`] does it in the same tick.

use bevy_ecs::prelude::*;
use glam::{DVec3, Vec3};
use outcrop_protocol::ServerMsg;
use outcrop_types::GameMode;

use crate::persistence::WorldInfo;
use crate::player_move::Steps;
use crate::session::{Client, Pose};
use crate::survival::Unready;

/// Ticks after a hit in which another one only counts by what it has more than the first.
const SAFE_TICKS: u8 = 10;
/// Blocks per second that a blow throws somebody, along the ground and up. A walker may seem no
/// faster than this.
const KNOCK_ALONG: f64 = 6.0;
const KNOCK_UP: f64 = 5.0;

/// What hurts.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum DamageSource {
    Fall,
    Drowning,
    /// A block that was touched, or stood in.
    Touch,
    Burning,
    /// Below the world.
    Void,
    /// Hunger, which never takes the last point.
    Starving,
    /// Somebody at this place, who throws back whom they hit.
    Attack {
        from: DVec3,
    },
}

/// How much of something is left, and whether it can be hit again.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct Health {
    /// Zero is dead.
    pub points: u8,
    pub most: u8,
    safe: u8,
    /// What the hit took that began the safe time.
    last: u8,
}

impl Health {
    pub fn new(points: u8, most: u8) -> Self {
        Self {
            points: points.min(most),
            most,
            safe: 0,
            last: 0,
        }
    }

    pub fn is_alive(&self) -> bool {
        self.points > 0
    }

    /// A tick has passed.
    pub fn rest(&mut self) {
        self.safe = self.safe.saturating_sub(1);
    }

    pub fn heal(&mut self, points: u8) {
        self.points = self.points.saturating_add(points).min(self.most);
    }

    /// Takes a hit, and returns whether it did anything.
    pub(super) fn hurt(&mut self, amount: u8, source: DamageSource) -> bool {
        let amount = match source {
            DamageSource::Starving => amount.min(self.points.saturating_sub(1)),
            _ => amount,
        };
        let takes = if self.safe > 0 {
            amount.saturating_sub(self.last)
        } else {
            amount
        };
        if takes == 0 || !self.is_alive() {
            return false;
        }
        if self.safe == 0 {
            self.safe = SAFE_TICKS;
        }
        self.last = amount;
        self.points = self.points.saturating_sub(takes);
        true
    }
}

/// The hits of this tick.
#[derive(Resource, Default)]
pub(crate) struct Harm(Vec<(Entity, u8, DamageSource)>);

impl Harm {
    pub fn damage(&mut self, entity: Entity, amount: u8, source: DamageSource) {
        self.0.push((entity, amount, source));
    }
}

/// How a blow from `from` throws whoever stands at `to`.
fn knockback(from: DVec3, to: DVec3) -> Vec3 {
    let way = (to - from).with_y(0.0).normalize_or_zero() * KNOCK_ALONG;
    (way + DVec3::Y * KNOCK_UP).as_vec3()
}

/// Whatever can be hurt, with what a player has besides.
type Body = (
    &'static mut Health,
    Option<(&'static mut Client, &'static Pose, &'static mut Steps)>,
    Has<Unready>,
);

/// Does what has been asked of [`Harm`]. Players take none of it in creative mode, nor before
/// they can see the world.
pub(crate) fn apply(mut harm: ResMut<Harm>, mut bodies: Query<Body>, info: Res<WorldInfo>) {
    let creative = info.0.game_mode == GameMode::Creative;
    for (entity, amount, source) in harm.0.drain(..) {
        let Ok((mut health, player, unready)) = bodies.get_mut(entity) else {
            continue;
        };
        if unready || creative && player.is_some() {
            continue;
        }
        // Nothing changes, so nothing is marked as changed.
        if !health.bypass_change_detection().hurt(amount, source) {
            continue;
        }
        health.set_changed();
        if let (DamageSource::Attack { from }, Some((mut client, pose, mut steps))) =
            (source, player)
        {
            let thrown = knockback(from, pose.position);
            // If this does not fit, they stay where they are, which does no harm.
            if client.send(ServerMsg::Knockback(thrown)).is_ok() {
                steps.walk.throw(KNOCK_UP);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_hit_soon_after_counts_by_what_it_has_more() {
        let mut health = Health::new(20, 20);
        assert!(health.hurt(3, DamageSource::Touch));
        assert!(!health.hurt(3, DamageSource::Touch));
        assert!(!health.hurt(1, DamageSource::Fall));
        assert!(health.hurt(5, DamageSource::Fall));
        assert_eq!(health.points, 15);
        for _ in 0..SAFE_TICKS {
            health.rest();
        }
        assert!(health.hurt(1, DamageSource::Touch));
        assert_eq!(health.points, 14);
    }

    #[test]
    fn hunger_leaves_one_point_and_the_dead_are_left_alone() {
        let mut health = Health::new(2, 20);
        assert!(health.hurt(5, DamageSource::Starving));
        assert_eq!(health.points, 1);
        let mut health = Health::new(1, 20);
        assert!(!health.hurt(1, DamageSource::Starving));
        assert!(health.hurt(200, DamageSource::Void));
        assert_eq!(health.points, 0);
        assert!(!Health::new(0, 20).hurt(1, DamageSource::Fall));
    }

    #[test]
    fn a_blow_throws_away_from_whoever_strikes() {
        let thrown = knockback(DVec3::new(1.0, 0.0, 0.0), DVec3::new(3.0, 1.0, 0.0));
        assert_eq!(thrown, Vec3::new(6.0, 5.0, 0.0));
        assert_eq!(knockback(DVec3::ZERO, DVec3::Y), Vec3::new(0.0, 5.0, 0.0));
    }
}
