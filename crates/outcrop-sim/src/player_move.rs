//! Moves players to where their clients say they are, if they could have got there.

use std::sync::Arc;

use bevy_ecs::prelude::*;
use glam::{DVec3, Vec3};
use outcrop_content::Content;
use outcrop_physics::{Body, Voxels, is_possible_move};
use outcrop_protocol::{ClientMsg, MoveInput, ServerMsg};
use outcrop_types::GameMode;

use crate::chunks::Chunks;
use crate::persistence::WorldInfo;
use crate::session::{Client, Pose};

/// Nobody gets further from the origin than this. Block coordinates still have plenty of room
/// beyond it.
const WORLD_BORDER: f64 = 30_000_000.0;
/// A client may be this many steps on foot ahead of the server's clock: two seconds. Frames and
/// ticks drift apart, and a frame that stalls is followed by several steps at once.
const MOST_STEPS: f32 = 40.0;
/// And it gets this many more for every tick's worth of time. Somewhat more than one, so that a
/// client whose clock runs a little fast is not stopped, and no more.
const STEPS_PER_TICK: f32 = 1.25;

/// What players walk on.
#[derive(Resource)]
pub(crate) struct Blocks(pub Arc<Content>);

/// Ticks that the server was too slow to run since the last one. The clients walked on.
#[derive(Resource, Default)]
pub(crate) struct Lost(pub u64);

/// How many steps on foot a player may still take.
#[derive(Component)]
pub(crate) struct Steps(f32);

/// Believes where a flying client says it is, if flying is allowed. A walking one has to have
/// got there the way the physics go: one step at a time, at a walker's speed, through nothing.
pub(crate) fn apply(
    mut commands: Commands,
    mut players: Query<(Entity, &mut Client, &mut Pose, Option<&mut Steps>)>,
    chunks: Res<Chunks>,
    blocks: Res<Blocks>,
    info: Res<WorldInfo>,
    mut lost: ResMut<Lost>,
) {
    let world = Voxels::new(&blocks.0.blocks, |pos| {
        chunks.get(pos.column()).map(|column| column.get(pos))
    });
    let may_fly = info.0.game_mode == GameMode::Creative;
    // What the clients walked in that time arrives all at once, and may be more than the reserve.
    let extra = STEPS_PER_TICK * std::mem::take(&mut lost.0) as f32;
    for (entity, mut client, mut pose, steps) in &mut players {
        let mut left = match &steps {
            Some(steps) => (steps.0 + STEPS_PER_TICK).min(MOST_STEPS),
            None => MOST_STEPS,
        } + extra;
        let mut refused = None;
        for msg in &client.inbox {
            let ClientMsg::Move(input) = msg else {
                continue;
            };
            let believed = is_sane(input)
                && if input.flying {
                    may_fly
                } else if input.position == pose.position {
                    // Only looking around.
                    true
                } else {
                    // Only a step that is taken costs one. A client that is put back still has
                    // moves on the way, which are refused: if those cost steps too, none would
                    // be left when it takes its steps again, and it would be put back for ever.
                    let taken = left >= 1.0
                        && is_possible_move(&world, &Body::PLAYER, pose.position, input.position);
                    if taken {
                        left -= 1.0;
                    }
                    taken
                };
            if believed {
                *pose = Pose {
                    position: input.position,
                    yaw: input.yaw,
                    pitch: input.pitch,
                    flying: input.flying,
                };
                refused = None;
            } else {
                refused = Some(input.seq);
            }
        }
        match steps {
            Some(mut steps) => steps.0 = left,
            None => {
                commands.entity(entity).insert(Steps(left));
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
