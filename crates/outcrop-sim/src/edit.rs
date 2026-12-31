//! Players break and place blocks, and everyone is told what changed.
//!
//! A client shows its edits before it asks. Here they are judged, one after the other in the
//! order they came, each by the world that the one before it left. Every edit is answered, and
//! before the answer goes what is there by then, so that a client only has to stop pretending.
//!
//! This is only about players. Whatever changes the world goes through [`Chunks::set_block`], and
//! [`send`] tells the clients of all of it alike.

use std::collections::VecDeque;

use bevy_ecs::prelude::*;
use glam::DVec3;
use outcrop_content::{BlockRegistry, Content};
use outcrop_physics::{
    Body, EYE_HEIGHT, REACH, distance_to, is_breakable, is_in_the_way, joined_around, place_at,
    placed_state,
};
use outcrop_protocol::{ClientMsg, ServerMsg};
use outcrop_types::{BlockPos, BlockState, ItemStack};

use crate::chunks::Chunks;
use crate::inventory::Carrier;
use crate::mining::{self, Dig};
use crate::session::{Client, Pose};
use crate::survival::Needs;
use crate::transport::CAPACITY;
use crate::view::View;

/// Blocks further away than a client may reach, for rounding and for what comes between: the
/// player looks from between two steps, not quite from either.
const SLACK: f64 = 1.0;
/// Edits per tick that a player can keep up. More than anyone clicks, and twice what holding both
/// buttons does.
const EDITS_PER_TICK: f32 = 1.0;
/// A client whose messages were held up may have this many at once.
const MOST_EDITS: f32 = 40.0;
/// Answers kept for a client that does not read. Beyond that the oldest are left out: an answer
/// also settles all edits before it.
const MOST_ANSWERS: usize = 256;
/// No blocks are sent while a client has this many unread messages. The rest of the channel is
/// for messages that cannot wait.
const UNREAD_BLOCKS: usize = CAPACITY / 2;

/// What a player who edits is owed, and may still do.
#[derive(Component)]
pub(crate) struct Editor {
    /// How many more edits are taken now.
    left: f32,
    /// Where the feet were before the last step on foot. A walker is drawn, and looks, from
    /// somewhere between that and where they are.
    from: DVec3,
    /// Places that the client may be wrong about, because it was refused an edit there.
    doubtful: Vec<BlockPos>,
    /// Numbers of edits and whether they were accepted, oldest first.
    answers: VecDeque<(u32, bool)>,
    /// What they are digging, outside creative mode.
    pub dig: Dig,
}

impl Editor {
    pub fn new(pose: &Pose) -> Self {
        Self {
            left: MOST_EDITS,
            from: pose.position,
            doubtful: Vec::new(),
            answers: VecDeque::new(),
            dig: Dig::default(),
        }
    }

    /// A tick has passed.
    pub fn rest(&mut self) {
        self.left = (self.left + EDITS_PER_TICK).min(MOST_EDITS);
    }

    /// The player was at `before` until now.
    pub fn moved(&mut self, before: DVec3, pose: &Pose) {
        // A flight is told as it is when they click, and may have come from anywhere.
        self.from = if pose.flying { pose.position } else { before };
    }

    /// All that the player said in this tick has been looked at, and they are at `pose`. Who
    /// has gone out of reach of what they dig has let go of it.
    pub fn settle(&mut self, pose: &Pose) {
        let eye = DVec3::Y * EYE_HEIGHT;
        let gone = |&pos: &BlockPos| !reaches(self.from + eye, pose.position + eye, pos);
        if let Some(pos) = self.dig.pos().filter(gone) {
            self.dig.over(pos);
        }
        self.dig.settle();
    }

    /// Whether the player may edit once more. Refused edits count too: refusing them is work.
    fn take(&mut self) -> bool {
        let any = self.left >= 1.0;
        if any {
            self.left -= 1.0;
        }
        any
    }

    pub(crate) fn answer(&mut self, seq: u32, accepted: bool) {
        if self.answers.len() == MOST_ANSWERS {
            self.answers.pop_front();
        }
        self.answers.push_back((seq, accepted));
    }

    pub(crate) fn doubt(&mut self, pos: BlockPos) {
        if pos.in_world() && self.doubtful.len() < MOST_ANSWERS {
            self.doubtful.push(pos);
        }
    }
}

/// Whether a player reaches the block from anywhere on the way between two places of the eyes.
fn reaches(from: DVec3, to: DVec3, pos: BlockPos) -> bool {
    let way = to - from;
    let middle = pos.min_corner() + 0.5;
    let share = (middle - from).dot(way) / way.length_squared();
    // Not a number if they stood still.
    let share = if share.is_finite() { share } else { 1.0 };
    let nearest = from + way * share.clamp(0.0, 1.0);
    distance_to(nearest, pos) <= REACH + SLACK
}

/// Whether the item in the hand places the block of this state. Which of the block's states it is
/// depends on where the player looked, which is the client's to say.
fn is_placeable(content: &Content, held: Option<ItemStack>, state: BlockState) -> bool {
    let blocks = &content.blocks;
    let item = held.and_then(|held| content.items.get(held.item));
    let places = item.and_then(|item| item.places);
    // A number that no block has reads as air.
    state.index() < blocks.len()
        && !state.is_air()
        && places.is_some_and(|places| blocks.block_of(places) == blocks.block_of(state))
}

/// Puts a block where a player wants it, and lets the stairs next to it join it or let go. In the
/// same tick, so that nobody ever sees them otherwise.
fn set(chunks: &mut Chunks, blocks: &BlockRegistry, pos: BlockPos, state: BlockState) -> bool {
    if chunks.set_block(pos, state).is_none() {
        return false;
    }
    let get = |pos: BlockPos| Some(chunks.get(pos.column())?.get(pos));
    for (pos, joined) in joined_around(blocks, get, pos).into_iter().flatten() {
        // Quietly: what a corner is means nothing to those around it.
        chunks.set_block_quietly(pos, joined);
    }
    true
}

/// A player who breaks and places blocks.
pub(crate) struct Builder<'a> {
    pub editor: &'a mut Editor,
    pub carrier: &'a mut Carrier,
    pub pose: &'a Pose,
    /// Mining is work.
    pub needs: &'a mut Needs,
    /// Blocks are free: none are used up, and none are left behind.
    pub creative: bool,
}

/// Does what a player asks, if it is possible. `feet` says where all players stand, this one
/// included.
pub(crate) fn apply(
    msg: &ClientMsg,
    builder: &mut Builder,
    feet: &[DVec3],
    chunks: &mut Chunks,
    content: &Content,
) {
    let Builder {
        editor,
        carrier,
        pose,
        needs,
        creative,
    } = builder;
    let blocks = &content.blocks;
    let get = |chunks: &Chunks, pos: BlockPos| Some(chunks.get(pos.column())?.get(pos));
    let eye = DVec3::Y * EYE_HEIGHT;
    // Before anything is computed with a position, which the client may have made up.
    let near = |editor: &Editor, pos| reaches(editor.from + eye, pose.position + eye, pos);
    match *msg {
        ClientMsg::BreakBlock { seq, pos } => {
            let near = near(editor, pos);
            let (held, slot) = (carrier.inventory.held(), carrier.inventory.held_slot());
            let broken = (editor.take() && near && pos.in_world())
                .then(|| get(chunks, pos))
                .flatten()
                .filter(|&there| is_breakable(blocks.props(there)))
                // Outside creative mode it takes time.
                .filter(|_| {
                    *creative || (editor.dig).take(pos, &carrier.inventory, pose, chunks, content)
                })
                .filter(|_| set(chunks, blocks, pos, BlockState::AIR));
            editor.dig.over(pos);
            if !*creative {
                if let Some(broken) = broken {
                    chunks.drop_mined(content, pos, broken, content.tools.of(held));
                    // What gives way at once is no work and wears nothing.
                    if blocks.props(broken).hardness > 0.0 {
                        needs.mined(content.food.hunger());
                        if let Some(held) = held {
                            let inventory = &mut carrier.inventory;
                            mining::wear_tool(inventory, slot, held.item, &content.tools);
                        }
                    }
                }
                // The client has counted the wear already, and hears whether that was right.
                carrier.answer(seq);
            }
            let accepted = broken.is_some();
            editor.answer(seq, accepted);
            if !accepted && near {
                editor.doubt(pos);
            }
        }
        ClientMsg::Dig(pos) => {
            // In creative mode nothing is dug, so nobody shows cracks there.
            let pos = pos.filter(|_| !*creative);
            let near = pos.is_some_and(|pos| near(editor, pos));
            (editor.dig).start(pos, near, &carrier.inventory, pose, chunks, content);
        }
        ClientMsg::PlaceBlock {
            seq,
            against,
            face,
            state,
        } => {
            let near = near(editor, against);
            let held = carrier.inventory.held();
            let into = (editor.take() && near)
                .then(|| place_at(blocks, |pos| get(chunks, pos), against, face))
                .flatten()
                .filter(|_| is_placeable(content, held, state))
                // Which corner it is follows from what is there. The client only guessed.
                .map(|pos| {
                    let state = placed_state(blocks, |pos| get(chunks, pos), pos, state);
                    (pos, state)
                })
                // Nothing would come of it but one item less.
                .filter(|&(pos, state)| get(chunks, pos) != Some(state))
                .filter(|&(pos, state)| {
                    let props = blocks.props(state);
                    let mut bodies = feet.iter().map(|feet| Body::PLAYER.bounds(*feet));
                    !bodies.any(|body| is_in_the_way(props, pos, &body))
                });
            let before = into.and_then(|(pos, _)| get(chunks, pos));
            let accepted = into.is_some_and(|(pos, state)| set(chunks, blocks, pos, state));
            if !*creative {
                // What had to give way is not lost, unless nobody could have had it.
                if let (Some((pos, _)), Some(before)) = (into.filter(|_| accepted), before)
                    && is_breakable(blocks.props(before))
                {
                    chunks.drop_loot(content, pos, before);
                }
                if let Some(held) = held.filter(|_| accepted) {
                    let slot = carrier.inventory.held_slot();
                    carrier.inventory.use_one(slot, held.item);
                }
                // Also if not: the client has used one up already and gets it back.
                carrier.answer(seq);
            }
            editor.answer(seq, accepted);
            if !accepted && near {
                editor.doubt(against);
                editor.doubt(against.step(face));
            }
        }
        _ => {}
    }
}

/// Tells everyone about the blocks that changed in this tick, as they are now, and then answers
/// edits.
pub(crate) fn send(
    mut chunks: ResMut<Chunks>,
    mut players: Query<(&mut Client, &mut View, &mut Editor)>,
) {
    let mut changed = std::mem::take(&mut chunks.changed);
    let order = |pos: &BlockPos| {
        let section = pos.section();
        (section.x, section.z, section.y, pos.local().index())
    };
    changed.sort_unstable_by_key(order);
    changed.dedup();
    for (mut client, mut view, mut editor) in &mut players {
        let (client, view, editor) = (&mut *client, &mut *view, &mut *editor);
        for places in changed.chunk_by(|a, b| a.section() == b.section()) {
            tell(client, view, &chunks, places);
        }
        for pos in editor.doubtful.drain(..) {
            tell(client, view, &chunks, &[pos]);
        }
        // The client believes what it was sent once it has the answer, so that has to be right.
        while view.outdated.is_empty()
            && let Some(&(seq, accepted)) = editor.answers.front()
            && (client.send(ServerMsg::EditResult { seq, accepted })).is_ok()
        {
            editor.answers.pop_front();
        }
    }
    changed.clear();
    chunks.changed = changed;
}

/// Says what is at these places, which all lie in one section, if the client has that.
fn tell(client: &mut Client, view: &mut View, chunks: &Chunks, places: &[BlockPos]) {
    let Some(first) = places.first() else { return };
    let section = first.section();
    if !view.has(section.column()) || view.outdated.contains(&section.column()) {
        return;
    }
    let Some(column) = chunks.get(section.column()) else {
        return;
    };
    let sent = client.unread() < UNREAD_BLOCKS && {
        let blocks = places.iter().map(|&pos| (pos.local(), column.get(pos)));
        let blocks = blocks.collect();
        (client.send(ServerMsg::BlocksChanged { section, blocks })).is_ok()
    };
    if !sent {
        // Remembering every block for a client that does not read could take any amount of
        // memory.
        view.outdated.insert(section.column());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_reaches_from_anywhere_they_have_been_in_the_tick() {
        let pos = BlockPos::new(0, 64, 0);
        let at = |x: f64| DVec3::new(x, 64.5, 0.5);
        assert!(reaches(at(7.0), at(7.0), pos));
        assert!(!reaches(at(7.1), at(7.1), pos));
        // Fast past it, and away from it.
        assert!(reaches(at(-20.0), at(20.0), pos));
        assert!(reaches(at(7.0), at(12.0), pos));
        assert!(!reaches(at(8.0), at(12.0), pos));
        for far in [i32::MIN, i32::MAX] {
            assert!(!reaches(at(0.0), at(1.0), BlockPos::new(far, far, far)));
        }
    }
}
