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
use outcrop_content::Content;
use outcrop_physics::{
    Body, EYE_HEIGHT, REACH, distance_to, is_breakable, is_in_the_way, place_at,
};
use outcrop_protocol::{ClientMsg, ServerMsg};
use outcrop_types::{BlockPos, BlockState, ItemId};

use crate::chunks::Chunks;
use crate::player_move::Blocks;
use crate::session::{Client, Player, Pose};
use crate::transport::CAPACITY;
use crate::view::View;

/// Blocks further away than a client may reach, for what the server cannot know: the client draws
/// a walker between two steps, and the step on its way here is not the one it looked from.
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
    /// Where the feet were at the end of the last tick.
    from: DVec3,
    /// Places that the client may be wrong about, because it was refused an edit there.
    doubtful: Vec<BlockPos>,
    /// Numbers of edits and whether they were accepted, oldest first.
    answers: VecDeque<(u32, bool)>,
}

impl Editor {
    pub fn new(pose: &Pose) -> Self {
        Self {
            left: MOST_EDITS,
            from: pose.position,
            doubtful: Vec::new(),
            answers: VecDeque::new(),
        }
    }

    /// Whether the player may edit once more. Refused edits count too: refusing them is work.
    fn take(&mut self) -> bool {
        let any = self.left >= 1.0;
        if any {
            self.left -= 1.0;
        }
        any
    }

    fn answer(&mut self, seq: u32, accepted: bool) {
        if self.answers.len() == MOST_ANSWERS {
            self.answers.pop_front();
        }
        self.answers.push_back((seq, accepted));
    }

    fn doubt(&mut self, pos: BlockPos) {
        if pos.in_world() && self.doubtful.len() < MOST_ANSWERS {
            self.doubtful.push(pos);
        }
    }
}

/// Whether a player reaches the block from anywhere on the way between two places of the eyes.
/// All moves of a tick are taken in before its edits, so nobody knows any more where on that way
/// the player was.
fn reaches(from: DVec3, to: DVec3, pos: BlockPos) -> bool {
    let way = to - from;
    let middle = pos.min_corner() + 0.5;
    let share = (middle - from).dot(way) / way.length_squared();
    // Not a number if they stood still.
    let share = if share.is_finite() { share } else { 1.0 };
    let nearest = from + way * share.clamp(0.0, 1.0);
    distance_to(nearest, pos) <= REACH + SLACK
}

/// Whether a client may ask for this state: some item places its block. Which of the block's
/// states it is depends on where the player looked, which is the client's to say.
fn is_placeable(content: &Content, state: BlockState) -> bool {
    let (blocks, items) = (&content.blocks, &content.items);
    let block = blocks.block_of(state);
    // A number that no block has reads as air.
    let mut placed = (0..items.len())
        .filter_map(|i| items.get(ItemId(i as u16)))
        .filter_map(|item| item.places);
    state.index() < blocks.len()
        && !state.is_air()
        && placed.any(|places| blocks.block_of(places) == block)
}

/// Does what the players ask, if it is possible.
pub(crate) fn apply(
    mut editors: Query<(&Client, &Pose, &mut Editor)>,
    players: Query<&Pose, With<Player>>,
    mut chunks: ResMut<Chunks>,
    content: Res<Blocks>,
) {
    let content = &*content.0;
    let blocks = &content.blocks;
    let chunks = &mut *chunks;
    let get = |chunks: &Chunks, pos: BlockPos| Some(chunks.get(pos.column())?.get(pos));
    for (client, pose, mut editor) in &mut editors {
        let editor = &mut *editor;
        editor.left = (editor.left + EDITS_PER_TICK).min(MOST_EDITS);
        let eye = DVec3::Y * EYE_HEIGHT;
        let (from, to) = (editor.from + eye, pose.position + eye);
        editor.from = pose.position;
        // Before anything is computed with a position, which the client may have made up.
        let near = |pos| reaches(from, to, pos);
        for msg in &client.inbox {
            match *msg {
                ClientMsg::BreakBlock { seq, pos } => {
                    let near = near(pos);
                    let accepted = editor.take()
                        && near
                        && pos.in_world()
                        && get(chunks, pos).is_some_and(|there| is_breakable(blocks.props(there)))
                        && chunks.set_block(pos, BlockState::AIR).is_some();
                    editor.answer(seq, accepted);
                    if !accepted && near {
                        editor.doubt(pos);
                    }
                }
                ClientMsg::PlaceBlock {
                    seq,
                    against,
                    face,
                    state,
                } => {
                    let near = near(against);
                    let into = (editor.take() && near)
                        .then(|| place_at(blocks, |pos| get(chunks, pos), against, face))
                        .flatten()
                        .filter(|_| is_placeable(content, state))
                        .filter(|&pos| {
                            let props = blocks.props(state);
                            let body = |pose: &Pose| Body::PLAYER.bounds(pose.position);
                            !(players.iter()).any(|pose| is_in_the_way(props, pos, &body(pose)))
                        });
                    let accepted = into.is_some_and(|pos| chunks.set_block(pos, state).is_some());
                    editor.answer(seq, accepted);
                    if !accepted && near {
                        editor.doubt(against);
                        editor.doubt(against.step(face));
                    }
                }
                _ => {}
            }
        }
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
