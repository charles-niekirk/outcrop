//! Blocks that do something by themselves: they fall, flow, spread and join.
//!
//! What a block does is named in its pack, see [`outcrop_content::Behaviour`], but for stairs,
//! which join because of their shape. Here is a type for each of these that implements
//! [`Behaviour`]. A block hears when it or one of its neighbours has changed, usually asks to be
//! woken some ticks later, and acts only then. So a change spreads step by step, and in every tick
//! there is a bounded part of it to do. What does not fit waits its turn, see [`Updates`].
//!
//! Terrain that comes out of the generator hears of nothing until something next to it changes,
//! so new land lies still, whatever hangs or stands there.

mod falling;
mod fluid;
mod join;
mod spread;
mod ticks;

use bevy_ecs::prelude::*;
use outcrop_content::{Behaviour as Named, BlockRegistry, Content, Shape};
use outcrop_types::{BlockPos, BlockState, Direction, GameMode, WorldTime};
use outcrop_world::PendingFall;

use falling::Falling;
pub(crate) use falling::send;
use join::Joins;
use spread::Dice;
pub(crate) use ticks::{Updates, around};

use crate::chunks::Chunks;
use crate::light::Lighting;
use crate::persistence::WorldInfo;
use crate::player_move::Blocks;
use crate::view::View;

/// At most this many blocks are woken in a tick.
const WOKEN_PER_TICK: usize = 4096;
/// No more blocks are woken in a tick once those that were have changed this many. Light, clients
/// and the disk have to follow every change.
const CHANGES_PER_TICK: usize = 1024;
/// The neighbours of at most this many places hear of a change in a tick. More than can change in
/// one, so that this catches up.
const TOLD_PER_TICK: usize = 8192;

/// What a block does when something happens to it. `state` is the block at `pos`, which is loaded,
/// and so are all blocks up to 32 away. Blocks act one after the other, and each sees what those
/// before it have done.
trait Behaviour {
    /// This block or one of the 6 around it has changed, or, for a fluid that flows, one of the 4
    /// above those beside it. This may only ask to be [woken](Surroundings::wake), as nothing
    /// limits how often it is called in a tick, and blocks around `pos` may not be loaded.
    fn on_neighbour_changed(&self, _world: &mut Surroundings, _pos: BlockPos, _state: BlockState) {}

    /// The block asked to be woken. It may have come here only after another one asked.
    fn on_scheduled(&self, _world: &mut Surroundings, _pos: BlockPos, _state: BlockState) {}

    /// Happens now and then, near players, if the block [acts at random](Self::acts_at_random).
    fn on_random(
        &self,
        _world: &mut Surroundings,
        _pos: BlockPos,
        _state: BlockState,
        _dice: &mut Dice,
    ) {
    }

    /// Whether `on_random` does anything.
    fn acts_at_random(&self) -> bool {
        false
    }
}

/// The one place that knows which type stands for which name.
fn acts(behaviour: &Named) -> &dyn Behaviour {
    match behaviour {
        Named::Falls => &falling::Falls,
        Named::Fluid(fluid) => fluid,
        Named::Spreads(spreads) => spreads,
    }
}

/// Whether the block does this besides what its pack names, which follows from its shape.
fn joins(blocks: &BlockRegistry, state: BlockState) -> bool {
    blocks.props(state).shape == Shape::Stairs
}

/// The world as a [`Behaviour`] sees and changes it.
struct Surroundings<'a> {
    chunks: &'a mut Chunks,
    content: &'a Content,
    blocks: &'a BlockRegistry,
    lighting: &'a Lighting,
    time: WorldTime,
    /// Whether what breaks leaves something behind.
    drops: bool,
    /// Blocks that began to fall.
    fallen: Vec<PendingFall>,
    /// How many more may.
    room: usize,
    /// How many blocks were changed.
    changes: usize,
}

impl Surroundings<'_> {
    /// `None` above and below the world, and where nothing is loaded.
    fn get(&self, pos: BlockPos) -> Option<BlockState> {
        let column = self.chunks.get(pos.column()).filter(|_| pos.in_world())?;
        Some(column.get(pos))
    }

    fn set(&mut self, pos: BlockPos, state: BlockState) {
        let old = self.chunks.set_block(pos, state);
        self.changes += usize::from(old.is_some_and(|old| old != state));
    }

    /// Puts one solid block in the place of another. Nothing around it hears of that: a lake or a
    /// slope that came out of the generator must not begin to move because grass grew next to it.
    fn repaint(&mut self, pos: BlockPos, state: BlockState) {
        let old = self.chunks.set_block_quietly(pos, state);
        self.changes += usize::from(old.is_some_and(|old| old != state));
    }

    /// Has the block woken after `delay` ticks. Of those that are due in one tick, the lowest
    /// `priority` goes first.
    fn wake(&mut self, pos: BlockPos, delay: u32, priority: u8) {
        self.chunks.updates.schedule(pos, delay, priority);
    }

    /// Whether something that falls or flows can take the place of this block.
    fn gives_way(&self, state: BlockState) -> bool {
        self.blocks.props(state).replaceable
    }

    /// Lets the block at `pos` hear that something has changed.
    fn tell(&mut self, pos: BlockPos) {
        let blocks = self.blocks;
        if let Some(state) = self.get(pos) {
            if let Some(behaviour) = blocks.behaviour(state) {
                acts(behaviour).on_neighbour_changed(self, pos, state);
            }
            if joins(blocks, state) {
                Joins.on_neighbour_changed(self, pos, state);
            }
        }
    }

    fn wake_up(&mut self, pos: BlockPos) {
        let blocks = self.blocks;
        if let Some(state) = self.get(pos) {
            if let Some(behaviour) = blocks.behaviour(state) {
                acts(behaviour).on_scheduled(self, pos, state);
            }
            if joins(blocks, state) {
                Joins.on_scheduled(self, pos, state);
            }
        }
    }
}

/// Lets blocks do what they do by themselves. In this order: what falls moves, some blocks act at
/// random, those whose time has come are woken, and all hear what has changed in this tick, also
/// by the hands of players.
pub(crate) fn update(
    mut commands: Commands,
    mut chunks: ResMut<Chunks>,
    content: Res<Blocks>,
    lighting: Res<Lighting>,
    info: Res<WorldInfo>,
    views: Query<&View>,
    mut bodies: Query<(Entity, &mut Falling)>,
) {
    let chunks = &mut *chunks;
    chunks.updates.advance();
    let come = chunks.follow_columns();
    let mut world = Surroundings {
        chunks,
        content: &content.0,
        blocks: &content.0.blocks,
        lighting: &lighting,
        time: info.0.time,
        drops: info.0.game_mode != GameMode::Creative,
        fallen: come,
        room: 0,
        changes: 0,
    };
    let falling = falling::fall(&mut world, &mut commands, &mut bodies);
    world.room = falling::MOST.saturating_sub(falling + world.fallen.len());

    spread::at_random(&mut world, info.0.seed, &views);

    // What the first two have changed is not held against these, or a steady rain of sand could
    // keep water from flowing.
    world.changes = 0;
    for _ in 0..WOKEN_PER_TICK {
        if world.changes >= CHANGES_PER_TICK {
            break;
        }
        let Some(pos) = world.chunks.updates.next_due() else {
            break;
        };
        world.wake_up(pos);
    }

    for _ in 0..TOLD_PER_TICK {
        let Some(pos) = world.chunks.updates.next_changed() else {
            break;
        };
        world.tell(pos);
        for side in Direction::ALL {
            world.tell(pos.step(side));
        }
        fluid::tell_beside_below(&mut world, pos);
    }

    let fallen = std::mem::take(&mut world.fallen);
    for fall in fallen {
        commands.spawn(Falling::new(&fall));
        world.chunks.updates.falling.push(fall);
    }
}

#[cfg(test)]
mod tests;
