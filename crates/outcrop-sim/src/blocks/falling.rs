//! Sand, gravel and whatever else falls.
//!
//! A block that loses its hold leaves the grid and becomes a [`Falling`], an entity with a
//! body, until it lands and is a block again. It falls straight down, so it stays in its column,
//! and is put away and saved with that.

use std::sync::Arc;

use bevy_ecs::prelude::*;
use glam::DVec3;
use outcrop_physics::{Body, BodyState, MoveIntent, Voxels, step};
use outcrop_protocol::{FallingBlock, ServerMsg};
use outcrop_types::{BlockPos, BlockState, Direction, TICK_SECONDS};
use outcrop_world::PendingFall;

use super::{Behaviour, Surroundings};
use crate::session::Client;
use crate::view::View;

/// How long a block hangs in the air before it falls. Long enough to see a pile give way from the
/// bottom up.
const DELAY: u32 = 2;
/// Before fluids, so that sand is out of the way of the water next to it.
const PRIORITY: u8 = 0;
/// No more blocks fall at once. The others stay where they are until some have landed.
pub(super) const MOST: usize = 1024;
/// How long one of the others waits before it tries again.
const TRY_AGAIN: u32 = 10;
/// Nobody hears of falling blocks while they have this many unread messages. Every tick says all
/// there is to say, so nothing is missed but the way down.
const UNREAD: usize = 64;

/// A little smaller than a block, so that it does not touch the sides of a shaft.
const BODY: Body = Body {
    width: 0.98,
    height: 0.98,
    step_height: 0.0,
    walk_speed: 0.0,
    sprint_speed: 0.0,
    sneak_speed: 0.0,
    jump_height: 0.0,
    drifts: false,
};

/// Falls when what is below gives way.
pub(super) struct Falls;

impl Falls {
    fn is_held(world: &Surroundings, pos: BlockPos) -> bool {
        // The bottom of the world holds.
        let below = world.get(pos.step(Direction::Down));
        !below.is_some_and(|below| world.gives_way(below))
    }
}

impl Behaviour for Falls {
    fn on_neighbour_changed(&self, world: &mut Surroundings, pos: BlockPos, _: BlockState) {
        if !Self::is_held(world, pos) {
            world.wake(pos, DELAY, PRIORITY);
        }
    }

    fn on_scheduled(&self, world: &mut Surroundings, pos: BlockPos, state: BlockState) {
        if Self::is_held(world, pos) {
            return;
        }
        if world.room == 0 {
            world.wake(pos, TRY_AGAIN, PRIORITY);
            return;
        }
        world.room -= 1;
        world.set(pos, BlockState::AIR);
        world.fallen.push(PendingFall {
            state,
            position: pos.min_corner() + DVec3::new(0.5, 0.0, 0.5),
            speed: 0.0,
        });
    }
}

/// A block on its way down.
#[derive(Component)]
pub(crate) struct Falling {
    pub state: BlockState,
    pub body: BodyState,
    /// Where it was a tick ago.
    pub from: DVec3,
    /// It is a block again, or broken. It stays for a tick, so that it is seen to arrive, but it
    /// is not in the world any more.
    pub landed: bool,
}

impl Falling {
    pub fn new(fall: &PendingFall) -> Self {
        let mut body = BodyState::new(BODY, fall.position);
        body.velocity.y = fall.speed;
        Self {
            state: fall.state,
            body,
            from: fall.position,
            landed: false,
        }
    }
}

/// Moves all falling blocks on, the lowest first, and puts those that land back into the world.
/// Returns how many still fall.
pub(super) fn fall(
    world: &mut Surroundings,
    commands: &mut Commands,
    bodies: &mut Query<(Entity, &mut Falling)>,
) -> usize {
    world.chunks.updates.falling.clear();
    let mut order = std::mem::take(&mut world.chunks.updates.order);
    order.extend(
        bodies
            .iter()
            .map(|(entity, falling)| (falling.body.position, entity)),
    );
    // Two blocks fall in one place only if they are at different heights: the second one starts
    // where the first one did, a while later.
    order.sort_unstable_by(|(a, _), (b, _)| {
        (a.y.total_cmp(&b.y))
            .then(a.z.total_cmp(&b.z))
            .then(a.x.total_cmp(&b.x))
    });
    for (_, entity) in order.drain(..) {
        let Ok((_, mut falling)) = bodies.get_mut(entity) else {
            continue;
        };
        let column = BlockPos::containing(falling.body.position).column();
        // A column that was dropped has taken along what fell in it.
        if falling.landed || world.chunks.get(column).is_none() {
            commands.entity(entity).despawn();
            continue;
        }
        falling.from = falling.body.position;
        let voxels = Voxels::new(world.blocks, |pos| world.get(pos));
        step(
            &mut falling.body,
            &MoveIntent::default(),
            &voxels,
            TICK_SECONDS,
        );
        if falling.body.on_ground {
            falling.landed = true;
            land(world, &falling);
        } else {
            world.chunks.updates.falling.push(PendingFall {
                state: falling.state,
                position: falling.body.position,
                speed: falling.body.velocity.y,
            });
        }
    }
    world.chunks.updates.order = order;
    world.chunks.updates.falling.len()
}

/// Makes it a block again. It takes the lowest place that gives way, above whatever solid has got
/// there first, so that nothing is lost where two land on each other. In something that neither
/// gives way nor holds, such as a torch, it breaks, and lies there as an item.
fn land(world: &mut Surroundings, falling: &Falling) {
    // A bit higher than the feet, which can be a hair below the floor.
    let mut place = BlockPos::containing(falling.body.position + DVec3::Y * 0.25);
    while let Some(there) = world.get(place) {
        if world.gives_way(there) {
            world.set(place, falling.state);
            return;
        }
        if !world.blocks.props(there).collision {
            if world.drops {
                world.chunks.drop_loot(world.content, place, falling.state);
            }
            return;
        }
        place = place.step(Direction::Up);
    }
}

/// Tells everyone what falls where they can see it.
pub(crate) fn send(bodies: Query<&Falling>, mut players: Query<(&mut Client, &mut View)>) {
    for (mut client, mut view) in &mut players {
        // Most of the time there is nothing to say.
        if (bodies.is_empty() && !view.sees_falling) || client.unread() >= UNREAD {
            continue;
        }
        // The older of the two lists, unless the client still has that too.
        view.falling.swap(0, 1);
        let mut list = view.falling[0].take().unwrap_or_default();
        if Arc::get_mut(&mut list).is_none() {
            list = Arc::default();
        }
        let seen = Arc::make_mut(&mut list);
        seen.clear();
        seen.extend(
            (bodies.iter())
                .filter(|falling| view.has(BlockPos::containing(falling.body.position).column()))
                .map(|falling| FallingBlock {
                    state: falling.state,
                    position: falling.body.position,
                    moved: (falling.body.position - falling.from).as_vec3(),
                }),
        );
        // Once more when there are none left.
        let any = !seen.is_empty();
        if any || view.sees_falling {
            let msg = ServerMsg::FallingBlocks(Arc::clone(&list));
            if client.send(msg).is_ok() {
                view.sees_falling = any;
            }
        }
        view.falling[0] = Some(list);
    }
}
