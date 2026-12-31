//! Moves players to where their clients say they are, if they could have got there.

use std::sync::Arc;

use bevy_ecs::prelude::*;
use glam::{DVec3, Vec3};
use outcrop_content::Content;
use outcrop_physics::{Body, CollisionWorld, is_possible_move};
use outcrop_protocol::{MoveInput, ServerMsg};

use crate::session::{Client, Pose};
use crate::survival::Walk;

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

/// How many steps on foot a player may still take, and where those that they have taken have
/// left them.
#[derive(Component)]
pub(crate) struct Steps {
    left: f32,
    pub walk: Walk,
}

impl Default for Steps {
    fn default() -> Self {
        Self {
            left: MOST_STEPS,
            walk: Walk::default(),
        }
    }
}

/// Decides about the moves of one player in one tick. It believes where a flying client says it
/// is, if flying is allowed. A walking one has to have got there the way the physics go: one step
/// at a time, at a walker's speed, through nothing, and falling where nothing holds it.
pub(crate) struct Judge<'a> {
    steps: &'a mut Steps,
    may_fly: bool,
    /// The last move that was refused, if none was believed since.
    refused: Option<u32>,
}

impl<'a> Judge<'a> {
    /// `lost` is that of [`Lost`].
    pub fn new(steps: &'a mut Steps, lost: u64, may_fly: bool) -> Self {
        // What the client walked in lost ticks arrives all at once, and may be more than the
        // reserve.
        steps.left = (steps.left + STEPS_PER_TICK).min(MOST_STEPS) + STEPS_PER_TICK * lost as f32;
        Self {
            steps,
            may_fly,
            refused: None,
        }
    }

    /// Moves the player if the move is believed, and returns whether it is.
    pub fn takes(
        &mut self,
        input: &MoveInput,
        pose: &mut Pose,
        world: &impl CollisionWorld,
    ) -> bool {
        let believed = is_sane(input)
            && if input.flying {
                self.may_fly
            } else if input.position == pose.position {
                // Only looking around.
                true
            } else {
                // Only a step that is taken costs one. A client that is put back still has moves
                // on the way, which are refused: if those cost steps too, none would be left when
                // it takes its steps again, and it would be put back for ever.
                let taken = self.steps.left >= 1.0
                    && is_possible_move(world, &Body::PLAYER, pose.position, input.position)
                    // Whoever may fly may walk on air too.
                    && (self.may_fly
                        || self.steps.walk.takes(world, pose.position, input.position));
                if taken {
                    self.steps.left -= 1.0;
                }
                taken
            };
        if believed {
            if input.flying {
                self.steps.walk.forget_fall();
            }
            *pose = Pose {
                position: input.position,
                yaw: input.yaw,
                pitch: input.pitch,
                flying: input.flying,
            };
        }
        self.refused = (!believed).then_some(input.seq);
        believed
    }

    /// Tells the client where it is, if it believes something else.
    pub fn finish(self, client: &mut Client, pose: &Pose) {
        if let Some(seq) = self.refused {
            let up = if self.may_fly {
                0.0
            } else {
                // Or a client that was falling would start again slower than it is believed to.
                self.steps.walk.correction() as f32
            };
            // If this does not fit, the client's next move is refused again.
            let _ = client.send(ServerMsg::CorrectPosition {
                seq,
                position: pose.position,
                velocity: Vec3::new(0.0, up, 0.0),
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
