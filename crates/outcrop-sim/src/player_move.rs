//! Moves players to where their clients say they are.

use bevy_ecs::prelude::*;
use glam::{DVec3, Vec3};
use outcrop_protocol::{ClientMsg, MoveInput, ServerMsg};

use crate::session::{Client, Pose};

/// Nobody gets further from the origin than this. Block coordinates still have plenty of room
/// beyond it.
const WORLD_BORDER: f64 = 30_000_000.0;

/// Believes any position that makes sense. Until the server checks collisions (PR-202) this is
/// all it can do.
pub(crate) fn apply(mut players: Query<(&mut Client, &mut Pose)>) {
    for (mut client, mut pose) in &mut players {
        let mut refused = None;
        for msg in &client.inbox {
            let ClientMsg::Move(input) = msg else {
                continue;
            };
            if is_sane(input) {
                *pose = Pose {
                    position: input.position,
                    yaw: input.yaw,
                    pitch: input.pitch,
                };
                refused = None;
            } else {
                refused = Some(input.seq);
            }
        }
        if let Some(seq) = refused {
            // If this does not fit, the client's next move is refused again.
            let _ = client.send(ServerMsg::CorrectPosition {
                seq,
                position: pose.position,
                velocity: Vec3::ZERO,
            });
        }
    }
}

fn is_sane(input: &MoveInput) -> bool {
    is_possible(input.position) && input.yaw.is_finite() && input.pitch.is_finite()
}

/// Whether a player can be there at all. Everything that computes with positions relies on it.
pub(crate) fn is_possible(position: DVec3) -> bool {
    !position.is_nan() && position.abs().max_element() <= WORLD_BORDER
}
