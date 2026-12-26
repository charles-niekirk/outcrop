//! The columns in memory, and getting them there.

use std::sync::Arc;

use bevy_ecs::prelude::*;
use crossbeam_channel::{Receiver, Sender, unbounded};
use outcrop_jobs::{JobCounts, JobId, JobKind, JobPool};
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{BlockPos, BlockState, ColumnPos};
use outcrop_world::Column;
use rustc_hash::FxHashMap;

use crate::rings::Ticket;
use crate::view::{UNLOAD_MARGIN, View};

/// All columns that some player's [`Ticket`] needs, and a margin around them.
#[derive(Resource)]
pub(crate) struct Chunks {
    columns: FxHashMap<ColumnPos, Slot>,
    /// Columns that came in during this tick, usually at stage `Features`, and those that could
    /// not be generated.
    pub arrived: Vec<ColumnPos>,
    /// Columns that were dropped during this tick.
    pub left: Vec<ColumnPos>,
    /// Blocks that changed since light was last brought up to date. See [`Self::set_block`].
    pub changes: Vec<BlockChange>,
    tickets: Vec<Ticket>,
    /// Whether the tickets, and with them the [ranks](Self::rank), are new since light was last
    /// brought up to date.
    pub moved: bool,
    loader: Loader,
    /// Reused by [`update_tickets`].
    new_tickets: Vec<Ticket>,
    ranks: Vec<(JobId, i64)>,
}

/// A block that is not what it was.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BlockChange {
    pub pos: BlockPos,
    pub old: BlockState,
    pub new: BlockState,
}

enum Slot {
    Loading {
        job: JobId,
        request: u64,
    },
    Loaded(Arc<Column>),
    /// Generating it panicked. It would panic again, so it is not tried again until the column
    /// was out of range.
    Failed,
}

/// Has columns made by the job pool.
struct Loader {
    jobs: Arc<JobPool>,
    kind: JobKind,
    generator: Arc<dyn ColumnGenerator>,
    /// Counts requests. A column can be cancelled and asked for again while the first job still
    /// runs; the number tells the answers apart.
    requests: u64,
    /// Unbounded so that no worker waits, but never holds more than one answer per request.
    answers: (Sender<Answer>, Receiver<Answer>),
}

/// Sent exactly once per request: `column` stays `None` if the job is cancelled or panics.
struct Answer {
    pos: ColumnPos,
    request: u64,
    column: Option<Column>,
}

/// Owned by a job. Answers when dropped, whatever happened to the job.
struct Reply {
    answer: Option<Answer>,
    sender: Sender<Answer>,
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(answer) = self.answer.take() {
            // Fails when the server has stopped. Then nobody waits for it.
            let _ = self.sender.send(answer);
        }
    }
}

/// The kind of job that makes terrain. Leaves one worker free for others.
pub(crate) fn generate_kind(jobs: &JobPool) -> JobKind {
    jobs.kind("generate", jobs.threads().saturating_sub(1))
}

impl Loader {
    fn request(&mut self, pos: ColumnPos, rank: i64) -> Slot {
        self.requests += 1;
        let request = self.requests;
        let mut reply = Reply {
            answer: Some(Answer {
                pos,
                request,
                column: None,
            }),
            sender: self.answers.0.clone(),
        };
        let generator = Arc::clone(&self.generator);
        let job = self.jobs.spawn(self.kind, rank, move |token| {
            if !token.is_cancelled() {
                let column = generator.generate(pos);
                if let Some(answer) = &mut reply.answer {
                    answer.column = Some(column);
                }
            }
        });
        Slot::Loading { job, request }
    }
}

impl Chunks {
    pub fn new(jobs: Arc<JobPool>, generator: Arc<dyn ColumnGenerator>) -> Self {
        Self {
            columns: FxHashMap::default(),
            arrived: Vec::new(),
            left: Vec::new(),
            changes: Vec::new(),
            tickets: Vec::new(),
            moved: false,
            loader: Loader {
                kind: generate_kind(&jobs),
                jobs,
                generator,
                requests: 0,
                answers: unbounded(),
            },
            new_tickets: Vec::new(),
            ranks: Vec::new(),
        }
    }

    /// `None` if the column is not loaded.
    pub fn get(&self, pos: ColumnPos) -> Option<&Arc<Column>> {
        match self.columns.get(&pos)? {
            Slot::Loaded(column) => Some(column),
            Slot::Loading { .. } | Slot::Failed => None,
        }
    }

    /// Clients and jobs hold snapshots of the column: edit it through `Arc::make_mut`.
    pub fn get_mut(&mut self, pos: ColumnPos) -> Option<&mut Arc<Column>> {
        match self.columns.get_mut(&pos)? {
            Slot::Loaded(column) => Some(column),
            Slot::Loading { .. } | Slot::Failed => None,
        }
    }

    /// Whether the column could not be generated.
    pub fn has_failed(&self, pos: ColumnPos) -> bool {
        matches!(self.columns.get(&pos), Some(Slot::Failed))
    }

    /// Changes a block and returns the one that was there, or `None` if its column is not loaded
    /// or there is no such place in the world. Every change of a loaded block has to go through
    /// here: heights, light, and the light of clients follow in the same tick.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "blocks can be edited from PR-203 on")
    )]
    pub fn set_block(&mut self, pos: BlockPos, new: BlockState) -> Option<BlockState> {
        if !pos.in_world() {
            return None;
        }
        let column = self.get_mut(pos.column())?;
        let old = column.get(pos);
        if old != new {
            Arc::make_mut(column).set(pos, new);
            self.changes.push(BlockChange { pos, old, new });
        }
        Some(old)
    }

    /// See [`rank`].
    pub fn rank(&self, pos: ColumnPos) -> i64 {
        rank(&self.tickets, pos)
    }

    /// Whether columns are being made, or answers wait to be taken in.
    pub fn is_busy(&self) -> bool {
        self.loader.jobs.counts(self.loader.kind) != JobCounts::default()
    }

    /// How many columns are loaded, and how many are on their way.
    pub fn counts(&self) -> (usize, usize) {
        let count = |f: fn(&Slot) -> bool| self.columns.values().filter(|slot| f(slot)).count();
        (
            count(|slot| matches!(slot, Slot::Loaded(_))),
            count(|slot| matches!(slot, Slot::Loading { .. })),
        )
    }
}

impl Drop for Chunks {
    /// The pool goes on without this server, so it must not keep its jobs.
    fn drop(&mut self) {
        for slot in self.columns.values() {
            if let Slot::Loading { job, .. } = slot {
                self.loader.jobs.cancel(*job);
            }
        }
    }
}

/// Squared distance to the nearest player: near columns are made first.
fn rank(tickets: &[Ticket], pos: ColumnPos) -> i64 {
    let distances = tickets.iter().map(|t| pos.distance_squared(t.center));
    distances.min().unwrap_or(i64::MAX)
}

/// Asks for columns that came into range of a player, and drops those that are out of range of
/// all. Does nothing while no player crosses a column border.
pub(crate) fn update_tickets(mut chunks: ResMut<Chunks>, views: Query<&View>) {
    let Chunks {
        columns,
        tickets,
        loader,
        new_tickets,
        ranks,
        left,
        moved,
        ..
    } = &mut *chunks;
    new_tickets.clear();
    new_tickets.extend(views.iter().filter_map(View::ticket));
    if new_tickets == tickets {
        return;
    }
    std::mem::swap(tickets, new_tickets);
    *moved = true;

    // The margin keeps a player who walks to and fro across a border from loading the same
    // columns again and again.
    ranks.clear();
    columns.retain(|&pos, slot| {
        let keep = tickets.iter().any(|t| t.needs(pos, UNLOAD_MARGIN));
        match slot {
            Slot::Loading { job, .. } if keep => ranks.push((*job, rank(tickets, pos))),
            Slot::Loading { job, .. } => {
                loader.jobs.cancel(*job);
            }
            Slot::Loaded(_) if !keep => left.push(pos),
            Slot::Loaded(_) | Slot::Failed => {}
        }
        keep
    });
    loader.jobs.rerank(ranks);

    for ticket in tickets.iter() {
        for pos in ticket.needed() {
            let slot = columns.entry(pos);
            slot.or_insert_with(|| loader.request(pos, rank(tickets, pos)));
        }
    }
}

/// Takes in what the workers have finished.
pub(crate) fn collect(mut chunks: ResMut<Chunks>) {
    let chunks = &mut *chunks;
    for answer in chunks.loader.answers.1.try_iter() {
        // Only the answer to the latest request counts. A cancelled one has no slot, or one
        // with a new number.
        let slot = chunks.columns.get_mut(&answer.pos);
        let Some(slot) = slot.filter(
            |slot| matches!(slot, Slot::Loading { request, .. } if *request == answer.request),
        ) else {
            continue;
        };
        chunks.arrived.push(answer.pos);
        *slot = match answer.column {
            Some(column) => Slot::Loaded(Arc::new(column)),
            None => {
                tracing::error!(pos = ?answer.pos, "a column could not be generated");
                Slot::Failed
            }
        };
    }
}
