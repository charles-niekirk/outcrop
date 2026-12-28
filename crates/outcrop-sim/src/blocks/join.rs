//! Stairs that join in a corner where they meet at a right angle.
//!
//! What a player does next to stairs bends them in the same tick, see `edit.rs`. Here it follows
//! whatever else changes, and what could not be decided at once because a column was missing.

use outcrop_types::{BlockPos, BlockState};

use super::{Behaviour, Surroundings};

/// After all that moves: it only looks at what is there.
const PRIORITY: u8 = 2;

pub(super) struct Joins;

impl Joins {
    /// `None` if something next to it is not loaded.
    fn joined(world: &Surroundings, pos: BlockPos, state: BlockState) -> Option<BlockState> {
        world.blocks.joined(state, pos, |pos| world.get(pos))
    }
}

impl Behaviour for Joins {
    fn on_neighbour_changed(&self, world: &mut Surroundings, pos: BlockPos, state: BlockState) {
        if Self::joined(world, pos, state) != Some(state) {
            world.wake(pos, 1, PRIORITY);
        }
    }

    fn on_scheduled(&self, world: &mut Surroundings, pos: BlockPos, state: BlockState) {
        if let Some(joined) = Self::joined(world, pos, state) {
            // A corner is nothing to those next to it: neither other stairs, nor what falls or
            // flows.
            world.repaint(pos, joined);
        }
    }
}
