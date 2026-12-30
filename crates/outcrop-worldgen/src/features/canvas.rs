//! The blocks of one column while features are placed in it.

use std::ops::Range;
use std::sync::Arc;

use outcrop_content::{Behaviour, BlockRegistry};
use outcrop_types::{BlockState, MAX_Y, MIN_Y, SECTION_SIZE, SECTION_VOLUME, SECTIONS_PER_COLUMN};
use outcrop_world::{Light, Section};

/// How far something goes down to reach the ground.
const ROOTS: i32 = 8;

/// What a block may take the place of. It never depends on another block column, because that may
/// belong to a neighbour, where it is not known what else is placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Only of air.
    Loose,
    /// Also of leaves.
    Firm,
    /// Of all that carries nothing, water too. The block goes on downwards until something carries
    /// it, and is left out if that is too far down.
    Rooted,
    /// Of anything.
    Always,
}

/// The inside of a ruin, walls included. Nothing below its floor belongs to anyone else either.
#[derive(Clone, Debug)]
pub struct Room {
    pub x: Range<i32>,
    pub z: Range<i32>,
    /// The highest block that may be part of it.
    pub top: i32,
}

impl Room {
    /// Whether a block that is placed at `y` would be in the room, or its roots would.
    pub fn takes(&self, [x, y, z]: [i32; 3], how: How) -> bool {
        self.x.contains(&x) && self.z.contains(&z) && (y <= self.top || how == How::Rooted)
    }
}

pub struct Canvas<'a> {
    blocks: &'a BlockRegistry,
    /// Sorted.
    leaves: &'a [BlockState],
    sections: &'a mut [Arc<Section>; SECTIONS_PER_COLUMN],
    /// The sections that were changed, unpacked.
    open: [Option<Box<[BlockState; SECTION_VOLUME]>>; SECTIONS_PER_COLUMN],
    /// Of the ruins in this column. No other ruin reaches into it.
    rooms: Vec<Room>,
}

impl<'a> Canvas<'a> {
    pub fn new(
        blocks: &'a BlockRegistry,
        leaves: &'a [BlockState],
        sections: &'a mut [Arc<Section>; SECTIONS_PER_COLUMN],
    ) -> Self {
        Self {
            blocks,
            leaves,
            sections,
            open: std::array::from_fn(|_| None),
            rooms: Vec::new(),
        }
    }

    /// Air above and below the world. `x` and `z` are within the column.
    fn get(&self, [x, y, z]: [i32; 3]) -> BlockState {
        let Some((section, index)) = place([x, y, z]) else {
            return BlockState::AIR;
        };
        match &self.open[section] {
            Some(blocks) => blocks[index],
            None => {
                let at = outcrop_types::LocalPos::from_index(index);
                at.map_or(BlockState::AIR, |at| self.sections[section].get(at))
            }
        }
    }

    fn set(&mut self, at: [i32; 3], state: BlockState) {
        let Some((section, index)) = place(at) else {
            return;
        };
        let blocks = self.open[section].get_or_insert_with(|| {
            let mut blocks = Box::new([BlockState::AIR; SECTION_VOLUME]);
            self.sections[section].copy_to(&mut blocks);
            blocks
        });
        blocks[index] = state;
        // Grass under something that keeps light off would die as soon as a player comes near.
        if self.blocks.props(state).light_filter == Light::MAX {
            let below = [at[0], at[1] - 1, at[2]];
            if let Some(Behaviour::Spreads(spreads)) = self.blocks.behaviour(self.get(below)) {
                self.set(below, spreads.over);
            }
        }
    }

    /// From now on `put_outside` leaves this place alone.
    pub fn keep_free(&mut self, room: Room) {
        self.rooms.push(room);
    }

    /// The same as `put`, but not inside a ruin.
    pub fn put_outside(&mut self, at: [i32; 3], how: How, state: BlockState) {
        if !self.rooms.iter().any(|room| room.takes(at, how)) {
            self.put(at, how, state);
        }
    }

    /// Does nothing outside the column.
    pub fn put(&mut self, [x, y, z]: [i32; 3], how: How, state: BlockState) {
        let inside = 0..SECTION_SIZE;
        if !(inside.contains(&x) && inside.contains(&z)) {
            return;
        }
        let before = self.get([x, y, z]);
        let free = match how {
            How::Loose => before.is_air(),
            How::Firm => self.gives_way(before),
            How::Rooted => !self.carries(before),
            How::Always => true,
        };
        if !free {
            return;
        }
        let lowest = match how {
            How::Rooted => {
                let mut below = (y - ROOTS - 1..y).rev();
                let Some(ground) = below.find(|&y| self.carries(self.get([x, y, z]))) else {
                    return;
                };
                ground + 1
            }
            _ => y,
        };
        for y in lowest..=y {
            self.set([x, y, z], state);
        }
    }

    /// Blocks on top of each other, if the ground is still what they grow on, and as many as there
    /// is room for.
    pub fn stack(&mut self, at: [i32; 3], state: BlockState, height: i32, on: &[BlockState]) {
        let [x, y, z] = at;
        if !on.contains(&self.get([x, y - 1, z])) {
            return;
        }
        for y in y..y + height {
            if !self.get([x, y, z]).is_air() {
                return;
            }
            self.set([x, y, z], state);
        }
    }

    fn gives_way(&self, state: BlockState) -> bool {
        state.is_air() || self.leaves.binary_search(&state).is_ok()
    }

    /// Whether a boulder may lie on it: not on water, nor on leaves.
    fn carries(&self, state: BlockState) -> bool {
        self.blocks.props(state).collision && !self.gives_way(state)
    }

    /// Puts the sections back that were changed. Returns whether there are any.
    pub fn finish(self) -> bool {
        let mut any = false;
        for (section, blocks) in self.sections.iter_mut().zip(&self.open) {
            if let Some(blocks) = blocks {
                *section = Arc::new(Section::from_blocks(blocks));
                any = true;
            }
        }
        any
    }
}

/// The section, and the index in it.
fn place([x, y, z]: [i32; 3]) -> Option<(usize, usize)> {
    if !(MIN_Y..MAX_Y).contains(&y) {
        return None;
    }
    let above = (y - MIN_Y) as usize;
    let size = SECTION_SIZE as usize;
    Some((
        above / size,
        (above % size * size + z as usize) * size + x as usize,
    ))
}
