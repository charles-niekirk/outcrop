//! Digging outside creative mode, ahead of the server.
//!
//! While the button is held on a block, the server is told, and the client counts the time that
//! it takes by the same rule as the server does. Once it is over, the block is gone here and the
//! server is asked for it, which judges by its own count. Another block, another slot, another
//! item in the hand or a change of the block begin it again.

use outcrop_content::break_seconds;
use outcrop_physics::{Voxels, footing};
use outcrop_protocol::{ClientMsg, Crack};
use outcrop_types::{BlockPos, BlockState, Error, ItemId, Result};

use crate::edit::Edit;
use crate::{Action, ActionState, Client};

/// Seconds between a block that has been dug and the start of the next.
const PAUSE: f64 = 0.25;
/// Seconds between two sounds of digging.
const TAP: f64 = 0.25;
/// Stages of a crack.
const STAGES: f64 = 10.0;

/// What the player is digging, and what others are.
#[derive(Debug, Default)]
pub(crate) struct Mining {
    own: Option<Digging>,
    /// Seconds until the next block may be begun.
    pause: f64,
    /// As the server last said.
    others: Vec<Crack>,
}

#[derive(Clone, Copy, Debug)]
struct Digging {
    pos: BlockPos,
    /// What was there when it began.
    state: BlockState,
    slot: u8,
    item: Option<ItemId>,
    /// How much of it is done, from 0 to 1.
    progress: f64,
    /// Seconds that it takes as things are.
    seconds: f64,
    /// Seconds until the next sound of it.
    tap: f64,
}

impl Mining {
    pub(crate) fn hear(&mut self, mut cracks: Vec<Crack>) {
        // Where several dig one block, the one that has come furthest is seen.
        cracks.sort_unstable_by_key(|crack| (place(crack.pos), u8::MAX - crack.stage));
        cracks.dedup_by_key(|crack| crack.pos);
        self.others = cracks;
    }

    /// One crack for each block that somebody digs.
    fn cracks(&self) -> impl Iterator<Item = Crack> {
        let own = self.own.filter(|digging| digging.seconds > 0.0);
        let own = own.map(|digging| {
            let stage = (digging.progress * STAGES).clamp(0.0, STAGES - 1.0) as u8;
            let theirs = self.others.iter().find(|crack| crack.pos == digging.pos);
            Crack {
                pos: digging.pos,
                stage: theirs.map_or(stage, |theirs| theirs.stage.max(stage)),
            }
        });
        let dug = own.map(|own| own.pos);
        let others = self.others.iter().copied();
        own.into_iter()
            .chain(others.filter(move |crack| Some(crack.pos) != dug))
    }
}

fn place(pos: BlockPos) -> (i32, i32, i32) {
    (pos.x, pos.y, pos.z)
}

impl Client {
    /// How far the player has come with the block that they are digging, from 0 to 1. Always
    /// `None` in creative mode, where blocks break at once.
    pub fn digging(&self) -> Option<(BlockPos, f64)> {
        let digging = self.mining.own?;
        Some((digging.pos, digging.progress.min(1.0)))
    }

    /// The blocks that show cracks: the player's own and those of others.
    pub fn cracks(&self) -> impl Iterator<Item = outcrop_render::Crack> {
        self.mining.cracks().filter_map(|crack| {
            Some(outcrop_render::Crack {
                pos: crack.pos,
                state: self.world.block(crack.pos)?,
                stage: crack.stage,
            })
        })
    }

    /// Lets go of what the player was digging.
    pub(crate) fn stop_digging(&mut self) -> Result<()> {
        if self.mining.own.is_some() && self.tell(ClientMsg::Dig(None))? {
            self.mining.own = None;
        }
        Ok(())
    }

    /// Digs as the actions say. Call in every frame.
    pub(crate) fn dig(&mut self, actions: &ActionState, dt: f64) -> Result<()> {
        if self.items.is_creative() {
            return self.stop_digging();
        }
        self.mining.pause -= dt;
        if actions.pressed(Action::Break) {
            self.mining.pause = 0.0;
        }
        // Not without the press: a click is over within a frame, and breaks what takes no time.
        let wanted = actions.held(Action::Break) || actions.pressed(Action::Break);
        let aimed = wanted.then(|| self.target()).flatten();
        let aimed = aimed.and_then(|hit| {
            let edit = Edit::breaking(&self.world, &self.content.blocks, &hit)?;
            Some((edit, self.world.block(hit.pos)?))
        });
        let Some((edit, state)) = aimed else {
            return self.stop_digging();
        };
        if self.mining.pause > 0.0 {
            return self.stop_digging();
        }

        let held = self.items.held();
        let (slot, item) = (self.items.own().held_slot(), held.map(|held| held.item));
        let blocks = &self.content.blocks;
        let props = blocks.props(state);
        let digging = blocks.digging(state);
        let tool = self.content.tools.of(held);
        let world = Voxels::new(blocks, |pos| self.world.block(pos));
        let footing = footing(&world, self.player.position);
        let Some(seconds) = break_seconds(props.hardness, digging, tool, footing) else {
            return self.stop_digging();
        };
        let hard = props.hardness > 0.0;

        let is_same = self.mining.own.is_some_and(|own| {
            (own.pos, own.state, own.slot, own.item) == (edit.pos, state, slot, item)
        });
        if !is_same {
            // The server judges the reach and the footing by where it believes the player to be.
            self.send_move()?;
            if !self.tell(ClientMsg::Dig(Some(edit.pos)))? {
                return Ok(());
            }
            self.mining.own = Some(Digging {
                pos: edit.pos,
                state,
                slot,
                item,
                progress: 0.0,
                seconds,
                tap: 0.0,
            });
        }
        let Some(own) = &mut self.mining.own else {
            return Ok(());
        };
        own.seconds = seconds;
        // Done by the time that has passed before this frame, which is what the server has seen.
        if own.progress < 1.0 - 1e-9 && seconds > 0.0 {
            // The time of the frame in which it begins passed before it began.
            if is_same {
                own.progress += dt / seconds;
            }
            own.tap -= dt;
            if own.tap <= 0.0 {
                own.tap = TAP;
                self.noises.dig(&self.content.blocks, edit.pos, state);
            }
            return Ok(());
        }

        self.send_move()?;
        let seq = self.edits.next();
        match self.transport.send(edit.message(seq)) {
            Ok(()) => {
                (self.noises).note(&self.content.blocks, edit.pos, Some(state), edit.state);
                (self.edits).predict(&mut self.world, &self.content.blocks, &edit);
                if hard {
                    self.items.wear(seq, &self.content);
                }
                self.mining.own = None;
                self.mining.pause = PAUSE;
            }
            // What the server never hears of is not shown either. See `send_move`.
            Err(Error::Full | Error::Disconnected) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_that_several_dig_shows_the_crack_of_who_is_furthest() {
        let [here, there] = [BlockPos::new(1, 2, 3), BlockPos::new(1, 2, 4)];
        let crack = |pos, stage| Crack { pos, stage };
        let mut mining = Mining::default();
        mining.hear(vec![crack(here, 2), crack(there, 1), crack(here, 7)]);
        let mut all: Vec<_> = mining.cracks().collect();
        all.sort_by_key(|crack| place(crack.pos));
        assert_eq!(all, [crack(here, 7), crack(there, 1)]);

        // The player's own counts too, behind the others or ahead of them.
        let state = BlockState::AIR;
        for (progress, stage) in [(0.3, 7), (0.95, 9)] {
            mining.own = Some(Digging {
                pos: here,
                state,
                slot: 0,
                item: None,
                progress,
                seconds: 1.0,
                tap: 0.0,
            });
            let all: Vec<_> = mining.cracks().collect();
            assert_eq!(all, [crack(here, stage), crack(there, 1)]);
        }
    }
}
