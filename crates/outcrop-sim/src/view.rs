//! What each client sees: which columns it has, gets and gives up.

use std::sync::Arc;

use bevy_ecs::prelude::*;
use outcrop_protocol::{ClientMsg, FallingBlock, ServerMsg};
use outcrop_types::{BlockPos, ColumnPos, SectionPos};
use outcrop_world::ColumnStage;
use rustc_hash::FxHashSet;

use crate::chunks::Chunks;
use crate::rings::Ticket;
use crate::session::{Client, Pose};
use crate::transport::CAPACITY;

/// Largest view distance in columns. The server treats a wish for more as a wish for this.
pub const MAX_VIEW_DISTANCE: u8 = 32;

/// Columns come at the view distance and go when they are this much further away.
pub const UNLOAD_MARGIN: i32 = 2;

/// At most this many columns go to one client per tick. Encoding one takes about 15 µs in the
/// serialized transport, and a view radius of 16 fills up in 13 ticks.
pub const COLUMNS_PER_TICK: usize = 64;

/// No columns are sent while the client has this many unread messages. Bounds what a client that
/// does not read can hold on to.
const UNREAD_COLUMNS: usize = 2 * COLUMNS_PER_TICK;

/// The same for unloading, which costs next to nothing. The rest of the channel is for messages
/// that cannot wait.
const UNREAD_UNLOADS: usize = CAPACITY / 2;

/// The columns of one player. Follows the player around.
#[derive(Component)]
pub(crate) struct View {
    radius: i32,
    /// `None` until the first tick.
    ticket: Option<Ticket>,
    /// What the client has.
    sent: FxHashSet<ColumnPos>,
    /// Within the view distance but not sent, nearest first.
    missing: Vec<ColumnPos>,
    /// Sent, but now too far away.
    leaving: Vec<ColumnPos>,
    /// Sections of columns it has whose light has changed since. Kept by [`crate::light::send`].
    pub stale_light: Vec<SectionPos>,
    /// Columns it has that are not as they were sent, and nothing will tell it how. They are sent
    /// again as a whole.
    pub outdated: FxHashSet<ColumnPos>,
    /// Whether the client was last told of blocks that fall. Kept by [`crate::blocks::send`].
    pub sees_falling: bool,
    /// The last two lists of what falls. The client has the newer one until it gets the next.
    pub falling: [Option<Arc<Vec<FallingBlock>>>; 2],
}

impl View {
    pub fn new(distance: u8) -> Self {
        Self {
            radius: clamp(distance),
            ticket: None,
            sent: FxHashSet::default(),
            missing: Vec::new(),
            leaving: Vec::new(),
            stale_light: Vec::new(),
            outdated: FxHashSet::default(),
            sees_falling: false,
            falling: [None, None],
        }
    }

    /// Whether the client has the column.
    pub fn has(&self, pos: ColumnPos) -> bool {
        self.sent.contains(&pos)
    }

    pub fn ticket(&self) -> Option<Ticket> {
        self.ticket
    }

    fn move_to(&mut self, center: ColumnPos) {
        let ticket = Ticket::new(center, self.radius);
        if self.ticket == Some(ticket) {
            return;
        }
        self.ticket = Some(ticket);
        // Both lists follow from what was really sent, so whatever could not be sent yet is
        // neither lost nor sent twice.
        let sent = &self.sent;
        self.missing.clear();
        self.missing
            .extend(ticket.columns().filter(|pos| !sent.contains(pos)));
        self.leaving.clear();
        let far = |pos: &&ColumnPos| !ticket.covers(**pos, UNLOAD_MARGIN);
        self.leaving.extend(sent.iter().filter(far));
    }
}

fn clamp(distance: u8) -> i32 {
    i32::from(distance.min(MAX_VIEW_DISTANCE))
}

/// Moves each view to its player, and applies changes of the view distance.
pub(crate) fn follow(mut players: Query<(&Client, &Pose, &mut View)>) {
    for (client, pose, mut view) in &mut players {
        for msg in &client.inbox {
            if let ClientMsg::SetViewDistance(distance) = msg {
                view.radius = clamp(*distance);
            }
        }
        view.move_to(BlockPos::containing(pose.position).column());
    }
}

/// Sends new columns, nearest first, and takes back old ones, as fast as the client reads.
pub(crate) fn stream_columns(chunks: Res<Chunks>, mut players: Query<(&mut Client, &mut View)>) {
    for (mut client, mut view) in &mut players {
        let View {
            sent,
            missing,
            leaving,
            outdated,
            ..
        } = &mut *view;
        leaving.retain(|&pos| {
            let gone = client.unread() < UNREAD_UNLOADS
                && client.send(ServerMsg::ColumnUnloaded(pos)).is_ok();
            if gone {
                sent.remove(&pos);
                outdated.remove(&pos);
            }
            !gone
        });

        let mut room = UNREAD_COLUMNS.saturating_sub(client.unread());
        room = room.min(COLUMNS_PER_TICK);
        if room == 0 {
            continue;
        }
        // Whether the column still has to be sent.
        let mut send = |pos| {
            if room == 0 {
                return true;
            }
            let lit = chunks.get(pos).filter(|c| c.stage == ColumnStage::Lit);
            let Some(column) = lit else {
                return true;
            };
            if client
                .send(ServerMsg::ColumnLoaded(column.clone()))
                .is_err()
            {
                room = 0;
                return true;
            }
            room -= 1;
            false
        };
        outdated.retain(|&pos| send(pos));
        missing.retain(|&pos| {
            let waits = send(pos);
            if !waits {
                sent.insert(pos);
            }
            waits
        });
    }
}
