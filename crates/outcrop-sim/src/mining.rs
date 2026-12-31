//! Digging outside creative mode, where breaking a block takes time.
//!
//! The client says when it begins to dig, shows the block gone once its own time is over, and
//! then asks to break it. The server measures the time itself, by its ticks, and takes the break
//! only if that was long enough, with [`TOLERANCE`] ticks to spare. A block that is refused is
//! shown to them again, like any other edit that is refused.
//!
//! What another block, another slot, another item in the hand or a change of the block mean is the
//! same: it begins again.
//!
//! Others see how far somebody has come as cracks on the block.

use bevy_ecs::prelude::*;
use outcrop_content::{Content, ToolRegistry, break_seconds};
use outcrop_physics::{Voxels, footing, is_breakable};
use outcrop_protocol::{Crack, ServerMsg};
use outcrop_types::{BlockPos, BlockState, ItemId, ItemStack, TICKS_PER_SECOND};

use crate::chunks::Chunks;
use crate::edit::Editor;
use crate::inventory::{Container, Inventory};
use crate::session::{Client, Pose};
use crate::view::View;

/// How many ticks early a client may be done, for what its frames and the server's ticks leave
/// between them.
pub const TOLERANCE: f64 = 2.0;
/// Stages of a crack.
const STAGES: f64 = 10.0;

/// What a player is digging, and what they were last told of others.
#[derive(Default)]
pub(crate) struct Dig {
    digging: Option<Digging>,
    /// Ticks that the server has lost since the one before, to credit to what starts now.
    lost: u64,
    /// The cracks of others that the client knows of.
    told: Vec<Crack>,
}

#[derive(Clone, Copy)]
struct Digging {
    pos: BlockPos,
    /// What was there when they began.
    state: BlockState,
    slot: u8,
    item: Option<ItemId>,
    /// How much of it is done, from 0 to 1 and on.
    progress: f64,
    /// Seconds that it took at the last look, for the faster of two looks.
    seconds: f64,
}

/// What the block that is there says of digging it: seconds, or `None` if it cannot be dug.
fn seconds(
    content: &Content,
    chunks: &Chunks,
    state: BlockState,
    held: Option<ItemStack>,
    pose: &Pose,
) -> Option<f64> {
    let blocks = &content.blocks;
    let props = blocks.props(state);
    if !is_breakable(props) {
        return None;
    }
    let world = Voxels::new(blocks, |pos| {
        chunks.get(pos.column()).map(|column| column.get(pos))
    });
    break_seconds(
        props.hardness,
        blocks.digging(state),
        content.tools.of(held),
        footing(&world, pose.position),
    )
}

fn block(chunks: &Chunks, pos: BlockPos) -> Option<BlockState> {
    Some(chunks.get(pos.column())?.get(pos))
}

impl Dig {
    /// The player starts to dig at `pos`, or stops. `near` says whether they reach it.
    pub fn start(
        &mut self,
        pos: Option<BlockPos>,
        near: bool,
        inventory: &Inventory,
        pose: &Pose,
        chunks: &Chunks,
        content: &Content,
    ) {
        let held = inventory.held();
        self.digging = pos.filter(|pos| near && pos.in_world()).and_then(|pos| {
            let state = block(chunks, pos)?;
            let seconds = seconds(content, chunks, state, held, pose)?;
            let lost = self.lost as f64;
            Some(Digging {
                pos,
                state,
                slot: inventory.held_slot(),
                item: held.map(|held| held.item),
                progress: share(lost, seconds),
                seconds,
            })
        });
    }

    /// `ticks` have passed. Before anything that the player says in this one is looked at.
    pub fn advance(
        &mut self,
        ticks: u64,
        inventory: &Inventory,
        pose: &Pose,
        chunks: &Chunks,
        content: &Content,
    ) {
        self.lost = ticks.saturating_sub(1);
        let Some(digging) = &mut self.digging else {
            return;
        };
        let held = inventory.held();
        let item = held.map(|held| held.item);
        let Some(state) = block(chunks, digging.pos) else {
            self.digging = None;
            return;
        };
        let Some(now) = seconds(content, chunks, state, held, pose) else {
            self.digging = None;
            return;
        };
        if (state, inventory.held_slot(), item) != (digging.state, digging.slot, digging.item) {
            // It begins again.
            *digging = Digging {
                pos: digging.pos,
                state,
                slot: inventory.held_slot(),
                item,
                progress: 0.0,
                seconds: now,
            };
            return;
        }
        // The faster of the two looks, as a jump or a dive begins and ends between ticks, and
        // the client may have seen it otherwise.
        let fastest = now.min(digging.seconds);
        digging.progress += share(ticks as f64, fastest);
        digging.seconds = now;
    }

    /// Whether this player has been digging the block at `pos` long enough to break it now.
    pub fn is_done(
        &self,
        pos: BlockPos,
        inventory: &Inventory,
        pose: &Pose,
        chunks: &Chunks,
        content: &Content,
    ) -> bool {
        let held = inventory.held();
        let item = held.map(|held| held.item);
        let Some(digging) = self.digging.filter(|digging| {
            digging.pos == pos && (digging.slot, digging.item) == (inventory.held_slot(), item)
        }) else {
            return false;
        };
        let there = block(chunks, pos).filter(|&there| there == digging.state);
        there
            .and_then(|state| seconds(content, chunks, state, held, pose))
            .is_some_and(|now| {
                let fastest = now.min(digging.seconds);
                digging.progress + share(TOLERANCE, fastest) >= 1.0 - 1e-9
            })
    }

    /// The block at `pos` has been broken, or not.
    pub fn over(&mut self, pos: BlockPos) {
        self.digging.take_if(|digging| digging.pos == pos);
    }

    /// The cracks that this player makes, if their digging takes any time at all.
    fn crack(&self) -> Option<Crack> {
        let digging = self.digging.filter(|digging| digging.seconds > 0.0)?;
        // Below the whole, as it is not gone yet.
        let stage = (digging.progress * STAGES).clamp(0.0, STAGES - 1.0);
        Some(Crack {
            pos: digging.pos,
            stage: stage as u8,
        })
    }
}

/// What share of a dig that takes `seconds` so many ticks are. Infinite for one that takes none.
fn share(ticks: f64, seconds: f64) -> f64 {
    let whole = seconds * f64::from(TICKS_PER_SECOND);
    if whole > 0.0 {
        ticks / whole
    } else if ticks > 0.0 {
        f64::INFINITY
    } else {
        0.0
    }
}

/// Takes a use off the tool in a slot, if it is one, and the tool with it once it has none left.
/// Returns whether anything changed.
///
/// The server and the client both go by this.
pub fn wear_tool(inventory: &mut Inventory, slot: u8, item: ItemId, tools: &ToolRegistry) -> bool {
    let at = usize::from(slot);
    let Some(mut there) = inventory.get(at).filter(|there| there.item == item) else {
        return false;
    };
    let Some(tool) = tools.get(item) else {
        return false;
    };
    there.damage = there.damage.saturating_add(1);
    inventory.set(at, (there.damage < tool.uses).then_some(there));
    true
}

/// Tells everyone how far the others have come where they can see it, if that has changed.
pub(crate) fn send(
    mut players: Query<(Entity, &mut Client, &View, &mut Editor)>,
    // Reused: all cracks there are, and those for one player.
    mut all: Local<Vec<(Entity, Crack)>>,
    mut theirs: Local<Vec<Crack>>,
) {
    all.clear();
    for (entity, _, _, editor) in &players {
        all.extend(editor.dig.crack().map(|crack| (entity, crack)));
    }
    for (entity, mut client, view, mut editor) in &mut players {
        theirs.clear();
        theirs.extend(
            all.iter()
                .filter(|(digger, crack)| *digger != entity && view.has(crack.pos.column()))
                .map(|(_, crack)| *crack),
        );
        if *theirs != editor.dig.told && client.send(ServerMsg::Cracks(theirs.clone())).is_ok() {
            editor.dig.told.clone_from(&theirs);
        }
    }
}
