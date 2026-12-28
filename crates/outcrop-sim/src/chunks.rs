//! The columns in memory, and getting them there.

use std::collections::VecDeque;
use std::sync::Arc;

use bevy_ecs::prelude::*;
use crossbeam_channel::{Receiver, Sender, unbounded};
use outcrop_jobs::{JobCounts, JobId, JobKind, JobPool};
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{BlockPos, BlockState, ColumnPos, Error, MIN_SECTION_Y, Result};
use outcrop_world::{Column, PendingFall};
use rustc_hash::FxHashMap;

use crate::blocks::{Updates, around};
use crate::persistence::{Due, READ_AGAIN_TICKS, Source, Unsaved};
use crate::rings::Ticket;
use crate::view::{UNLOAD_MARGIN, View};

/// All columns that some player's [`Ticket`] needs, and a margin around them.
#[derive(Resource)]
pub(crate) struct Chunks {
    columns: FxHashMap<ColumnPos, Slot>,
    /// Columns that came in during this tick, usually at stage `Features`, and those that turned
    /// out not to come.
    pub arrived: Vec<ColumnPos>,
    /// Columns that were dropped during this tick.
    pub left: Vec<ColumnPos>,
    /// Blocks that changed since light was last brought up to date. See [`Self::set_block`].
    pub changes: Vec<BlockChange>,
    /// The places of all blocks that changed during this tick, in order, until the clients have
    /// been told at the end of it.
    pub changed: Vec<BlockPos>,
    /// What blocks are going to do by themselves.
    pub updates: Updates,
    /// What the disk does not have yet.
    pub unsaved: Unsaved,
    /// A bit for each section that was edited, from the bottom up. See [`Self::compact_edited`].
    edited: FxHashMap<ColumnPos, u16>,
    /// Columns that could not be read, and the [`Self::clock`] at which to try again.
    again: VecDeque<(u64, ColumnPos)>,
    /// Ticks since the start.
    clock: u64,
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
        /// `None` while it is read from disk.
        job: Option<JobId>,
        request: u64,
    },
    Loaded(Arc<Column>),
    /// Generating it panicked. It would panic again, so it is not tried again until the column
    /// was out of range.
    Failed,
    /// It is on disk, but cannot be had now. Nothing takes its place, so nothing is saved over
    /// it.
    Unreadable {
        /// Of the read that is on its way, if one is.
        request: Option<u64>,
    },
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
    /// Columns to read from disk, for the I/O thread.
    reads: Vec<Read>,
}

/// Sent exactly once per request: `column` stays `None` if the job is cancelled or panics, or the
/// column is not read.
struct Answer {
    pos: ColumnPos,
    request: u64,
    column: Option<Column>,
    /// Of a read: the store could not get at the column, which may be fine.
    unreadable: bool,
}

/// A column that the I/O thread is to read.
pub(crate) struct Read {
    pub pos: ColumnPos,
    generator: Arc<dyn ColumnGenerator>,
    reply: Reply,
}

impl Read {
    /// What the store found. A read that is dropped without an answer counts as not possible.
    pub fn answer(mut self, found: Result<Option<Column>>) {
        let Some(answer) = &mut self.reply.answer else {
            return;
        };
        match found {
            Ok(mut column) => {
                // One of an older world does not say which biomes it has.
                if let Some(column) = &mut column {
                    self.generator.fill_biomes(column);
                }
                (answer.column, answer.unreadable) = (column, false);
            }
            // Nothing that can be used is there, so the terrain is made again.
            Err(Error::CorruptSave(_)) => answer.unreadable = false,
            Err(_) => {}
        }
    }
}

/// Owned by a job, or by the I/O thread. Answers when dropped, whatever happened to them.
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
    fn reply(&mut self, pos: ColumnPos, unreadable: bool) -> (Reply, u64) {
        self.requests += 1;
        let request = self.requests;
        let reply = Reply {
            answer: Some(Answer {
                pos,
                request,
                column: None,
                unreadable,
            }),
            sender: self.answers.0.clone(),
        };
        (reply, request)
    }

    fn read(&mut self, pos: ColumnPos) -> Slot {
        let request = self.read_again(pos);
        Slot::Loading { job: None, request }
    }

    /// Returns the number of the request.
    fn read_again(&mut self, pos: ColumnPos) -> u64 {
        // A read that is dropped without an answer says nothing about the column.
        let (reply, request) = self.reply(pos, true);
        let generator = Arc::clone(&self.generator);
        self.reads.push(Read {
            pos,
            generator,
            reply,
        });
        request
    }

    fn request(&mut self, pos: ColumnPos, rank: i64) -> Slot {
        let (mut reply, request) = self.reply(pos, false);
        let generator = Arc::clone(&self.generator);
        let job = self.jobs.spawn(self.kind, rank, move |token| {
            if !token.is_cancelled() {
                let column = generator.generate(pos);
                if let Some(answer) = &mut reply.answer {
                    answer.column = Some(column);
                }
            }
        });
        let job = Some(job);
        Slot::Loading { job, request }
    }
}

impl Chunks {
    pub fn new(jobs: Arc<JobPool>, generator: Arc<dyn ColumnGenerator>, unsaved: Unsaved) -> Self {
        Self {
            columns: FxHashMap::default(),
            arrived: Vec::new(),
            left: Vec::new(),
            changes: Vec::new(),
            changed: Vec::new(),
            updates: Updates::default(),
            unsaved,
            edited: FxHashMap::default(),
            again: VecDeque::new(),
            clock: 0,
            tickets: Vec::new(),
            moved: false,
            loader: Loader {
                kind: generate_kind(&jobs),
                jobs,
                generator,
                requests: 0,
                answers: unbounded(),
                reads: Vec::new(),
            },
            new_tickets: Vec::new(),
            ranks: Vec::new(),
        }
    }

    /// `None` if the column is not loaded.
    pub fn get(&self, pos: ColumnPos) -> Option<&Arc<Column>> {
        match self.columns.get(&pos)? {
            Slot::Loaded(column) => Some(column),
            _ => None,
        }
    }

    /// Clients and jobs hold snapshots of the column: edit it through `Arc::make_mut`.
    pub fn get_mut(&mut self, pos: ColumnPos) -> Option<&mut Arc<Column>> {
        match self.columns.get_mut(&pos)? {
            Slot::Loaded(column) => Some(column),
            _ => None,
        }
    }

    /// Whether the column could not be generated.
    pub fn has_failed(&self, pos: ColumnPos) -> bool {
        let slot = self.columns.get(&pos);
        matches!(slot, Some(Slot::Failed | Slot::Unreadable { .. }))
    }

    /// Changes a block and returns the one that was there, or `None` if its column is not loaded
    /// or there is no such place in the world. Every change of a loaded block has to go through
    /// here: heights, light, saving and what clients see follow in the same tick, and whatever
    /// its neighbours do about it begins, see [`Self::updates`].
    pub fn set_block(&mut self, pos: BlockPos, new: BlockState) -> Option<BlockState> {
        let old = self.set_block_quietly(pos, new);
        if old.is_some_and(|old| old != new) {
            self.updates.changed(pos);
        }
        old
    }

    /// The same for a block that is to its neighbours what the old one was: they do nothing about
    /// it.
    pub fn set_block_quietly(&mut self, pos: BlockPos, new: BlockState) -> Option<BlockState> {
        if !pos.in_world() {
            return None;
        }
        let column = self.get_mut(pos.column())?;
        let old = column.get(pos);
        if old != new {
            Arc::make_mut(column).set(pos, new);
            self.changes.push(BlockChange { pos, old, new });
            self.changed.push(pos);
            self.unsaved.edited(pos.column());
            let section = pos.section().y - MIN_SECTION_Y;
            *self.edited.entry(pos.column()).or_default() |= 1 << section;
        }
        Some(old)
    }

    /// Editing widens the storage of a section and never narrows it again, which this does for
    /// all sections that were edited since the last call.
    pub fn compact_edited(&mut self) {
        for (pos, sections) in self.edited.drain() {
            let Some(Slot::Loaded(column)) = self.columns.get_mut(&pos) else {
                continue;
            };
            let column = Arc::make_mut(column);
            for (i, section) in column.sections.iter_mut().enumerate() {
                if sections & (1 << i) != 0 {
                    Arc::make_mut(section).compact();
                }
            }
        }
    }

    /// The snapshots to save now. See [`Unsaved::batch`].
    pub fn batch(&mut self, due: Due) -> Vec<Arc<Column>> {
        let Self {
            columns,
            updates,
            unsaved,
            ..
        } = self;
        let loaded = |pos| match columns.get(&pos)? {
            Slot::Loaded(column) => Some(column),
            _ => None,
        };
        if due != Due::Left {
            updates.each_unsaved(|pos| unsaved.edited(pos));
        }
        let mut batch = unsaved.batch(due, loaded);
        // Those that are not loaded have it with them already.
        for column in batch.iter_mut().filter(|c| loaded(c.pos).is_some()) {
            let pending = updates.pending(column.pos);
            updates.saved(column.pos, pending.is_some());
            if let Some(pending) = pending {
                Arc::make_mut(column).pending = Some(Arc::new(pending));
            }
        }
        batch
    }

    /// Finds out in which columns blocks can act by themselves, now that others have come and
    /// gone. Returns the blocks that were falling in those that have come.
    pub fn follow_columns(&mut self) -> Vec<PendingFall> {
        let mut falling = Vec::new();
        for &pos in &self.left {
            around(pos).for_each(|near| self.updates.deactivate(near));
        }
        for &pos in &self.arrived {
            if let Some(Slot::Loaded(column)) = self.columns.get_mut(&pos) {
                let pending = match &column.pending {
                    Some(_) => Arc::make_mut(column).pending.take(),
                    None => None,
                };
                self.updates.load(pos, pending.as_deref());
                falling.extend(pending.iter().flat_map(|pending| &pending.falling));
            }
        }
        for near in self.arrived.iter().copied().flat_map(around) {
            if !self.updates.is_active(near) && around(near).all(|pos| self.get(pos).is_some()) {
                self.updates.activate(near);
            }
        }
        falling
    }

    /// The columns that are to be read from disk, each once.
    pub fn reads(&mut self) -> impl Iterator<Item = Read> {
        self.loader.reads.drain(..)
    }

    /// See [`rank`].
    pub fn rank(&self, pos: ColumnPos) -> i64 {
        rank(&self.tickets, pos)
    }

    /// Whether columns are being made.
    pub fn is_working(&self) -> bool {
        self.loader.jobs.counts(self.loader.kind) != JobCounts::default()
    }

    /// Whether columns are being made, or answers wait to be taken in, also those of the I/O
    /// thread.
    pub fn is_busy(&self) -> bool {
        self.is_working() || !self.loader.answers.1.is_empty()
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
            if let Slot::Loading { job: Some(job), .. } = slot {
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
        arrived,
        updates,
        unsaved,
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
            Slot::Loading { job: Some(job), .. } if keep => {
                ranks.push((*job, rank(tickets, pos)));
            }
            Slot::Loading { job: Some(job), .. } => {
                loader.jobs.cancel(*job);
            }
            Slot::Loaded(column) if !keep => {
                if updates.is_unsaved(pos) {
                    unsaved.edited(pos);
                    let pending = updates.pending(pos).map(Arc::new);
                    if pending.is_some() {
                        Arc::make_mut(column).pending = pending;
                    }
                }
                updates.put_away(pos);
                unsaved.unload(column);
                left.push(pos);
            }
            Slot::Loading { job: None, .. }
            | Slot::Loaded(_)
            | Slot::Failed
            | Slot::Unreadable { .. } => {}
        }
        keep
    });
    loader.jobs.rerank(ranks);

    for ticket in tickets.iter() {
        for pos in ticket.needed() {
            let slot = columns.entry(pos);
            slot.or_insert_with(|| match unsaved.source(pos) {
                Source::Memory(column) => {
                    arrived.push(pos);
                    Slot::Loaded(column)
                }
                Source::Disk => loader.read(pos),
                Source::Generator => loader.request(pos, rank(tickets, pos)),
            });
        }
    }
}

/// Takes in what the workers and the disk have finished.
pub(crate) fn collect(mut chunks: ResMut<Chunks>) {
    let chunks = &mut *chunks;
    chunks.clock += 1;
    let now = chunks.clock;
    while let Some((_, pos)) = chunks.again.pop_front_if(|(at, _)| *at <= now) {
        // It may be gone by now, or be asked for already.
        if let Some(slot @ Slot::Unreadable { request: None }) = chunks.columns.get_mut(&pos) {
            *slot = Slot::Unreadable {
                request: Some(chunks.loader.read_again(pos)),
            };
        }
    }
    while let Ok(answer) = chunks.loader.answers.1.try_recv() {
        // Only the answer to the latest request counts. A cancelled one has no slot, or one
        // with a new number.
        let Some(slot) = chunks.columns.get_mut(&answer.pos) else {
            continue;
        };
        let (read, first) = match slot {
            Slot::Loading { job, request } if *request == answer.request => (job.is_none(), true),
            Slot::Unreadable { request } if *request == Some(answer.request) => (true, false),
            _ => continue,
        };
        *slot = match answer.column {
            Some(column) => Slot::Loaded(Arc::new(column)),
            // It stays unloaded, and is asked for again.
            None if read && answer.unreadable => {
                *slot = Slot::Unreadable { request: None };
                let at = now + READ_AGAIN_TICKS;
                chunks.again.push_back((at, answer.pos));
                // Its neighbours need not wait for it, and are told so once.
                if first {
                    chunks.arrived.push(answer.pos);
                }
                continue;
            }
            // Its bytes are bad. Make the terrain again, so that there is no hole in the world.
            // The store keeps what it could not read.
            None if read => {
                let rank = rank(&chunks.tickets, answer.pos);
                *slot = chunks.loader.request(answer.pos, rank);
                continue;
            }
            None => {
                tracing::error!(pos = ?answer.pos, "a column could not be generated");
                Slot::Failed
            }
        };
        chunks.arrived.push(answer.pos);
    }
}
