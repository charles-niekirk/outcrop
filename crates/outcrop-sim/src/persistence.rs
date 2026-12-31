//! The world's metadata, what is not on disk yet, and the I/O thread that alone touches the
//! [`WorldStore`].
//!
//! Columns are saved if their blocks were changed, and only then: the others come out of the
//! generator again. Changed light does not count, as light is not saved. Every [`SAVE_TICKS`],
//! when a column is dropped and when the server stops, snapshots go to the I/O thread, which
//! writes them while the world goes on. [`Unsaved`] keeps track of what the disk has.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;

use bevy_ecs::prelude::*;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use outcrop_protocol::{PlayerData, PlayerVitals, WorldMeta, WorldStore};
use outcrop_types::{ColumnPos, Error, GameMode, Result, TICKS_PER_SECOND};
use outcrop_world::Column;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::chunks::{Chunks, Read};
use crate::inventory::{Carrier, Hands, Viewing};
use crate::player_move::Blocks;
use crate::session::{Joining, Leaving, Player, Pose};
use crate::survival::{self, Living};

/// How often changes are written while the server runs: every 30 seconds.
const SAVE_TICKS: u32 = 30 * TICKS_PER_SECOND;

/// Where items are not free, dropped columns are kept until the next save, but no more than this
/// many. Only those with changes count.
const MOST_LEFT: usize = 64;

/// World-wide facts.
#[derive(Resource)]
pub(crate) struct WorldInfo(pub WorldMeta);

/// Which columns differ from what is on disk, and where to get a column from.
#[derive(Default)]
pub(crate) struct Unsaved {
    /// Those for which the disk may not have the latest blocks, and no others.
    columns: FxHashMap<ColumnPos, Change>,
    /// Dropped with changes that have not been handed over.
    leaving: Vec<ColumnPos>,
    /// The columns that the disk has.
    on_disk: FxHashSet<ColumnPos>,
}

#[derive(Default)]
struct Change {
    /// Changed since it was last handed to the I/O thread, or that write failed.
    dirty: bool,
    /// How many writes of it have not been answered.
    writing: u32,
    /// The column itself, while it is not loaded.
    kept: Option<Arc<Column>>,
}

/// Where a column that is asked for comes from.
pub(crate) enum Source {
    /// It was dropped before the disk had it.
    Memory(Arc<Column>),
    Disk,
    Generator,
}

/// How long before what could not be read is asked for again: 5 s.
pub(crate) const READ_AGAIN_TICKS: u64 = 100;

/// Which changes to write.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Due {
    /// Those of columns that were just dropped.
    Left,
    /// All that have not been handed over.
    Changed,
    /// Also those that have been and are not known to be on disk. Before closing.
    Everything,
}

impl Unsaved {
    pub fn new(on_disk: impl IntoIterator<Item = ColumnPos>) -> Self {
        Self {
            on_disk: on_disk.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Blocks of a loaded column have changed.
    pub fn edited(&mut self, pos: ColumnPos) {
        self.columns.entry(pos).or_default().dirty = true;
    }

    /// A loaded column is about to be dropped.
    pub fn unload(&mut self, column: &Arc<Column>) {
        if let Some(change) = self.columns.get_mut(&column.pos) {
            change.kept = Some(Arc::clone(column));
            if change.dirty {
                self.leaving.push(column.pos);
            }
        }
    }

    /// A column is to be loaded. One from memory counts as loaded from now on.
    pub fn source(&mut self, pos: ColumnPos) -> Source {
        match self.columns.get_mut(&pos).and_then(|c| c.kept.take()) {
            Some(column) => Source::Memory(column),
            None if self.on_disk.contains(&pos) => Source::Disk,
            None => Source::Generator,
        }
    }

    /// The snapshots to write now. `loaded` finds a column in memory. Every batch has to be
    /// answered with [`written`](Self::written), in the order in which they were made.
    pub fn batch<'a>(
        &mut self,
        due: Due,
        loaded: impl Fn(ColumnPos) -> Option<&'a Arc<Column>>,
    ) -> Vec<Arc<Column>> {
        let mut batch = Vec::new();
        let mut take = |pos: ColumnPos, change: &mut Change| {
            let wanted = change.dirty || (due == Due::Everything && change.writing > 0);
            let column = change.kept.as_ref().or_else(|| loaded(pos));
            if let Some(column) = column.filter(|_| wanted) {
                batch.push(Arc::clone(column));
                change.dirty = false;
                change.writing += 1;
            }
        };
        if due == Due::Left {
            for pos in self.leaving.drain(..) {
                if let Some(change) = self.columns.get_mut(&pos) {
                    take(pos, change);
                }
            }
        } else {
            self.leaving.clear();
            for (&pos, change) in &mut self.columns {
                take(pos, change);
            }
        }
        batch
    }

    /// How many columns were dropped with changes since the last batch.
    pub fn left(&self) -> usize {
        self.leaving.len()
    }

    /// A batch was written, or could not be.
    pub fn written(&mut self, batch: &[Arc<Column>], ok: bool) {
        for column in batch {
            let pos = column.pos;
            if ok {
                self.on_disk.insert(pos);
            }
            if let Some(change) = self.columns.get_mut(&pos) {
                change.writing = change.writing.saturating_sub(1);
                // Whatever it looks like by now is to be written again.
                change.dirty |= !ok;
                if !change.dirty && change.writing == 0 {
                    self.columns.remove(&pos);
                }
            }
        }
    }

    /// Gives up on all changes, for a world that is not kept.
    pub fn forget(&mut self) {
        self.columns.clear();
        self.leaving.clear();
    }
}

enum Request {
    /// What belongs together: see [`WorldStore::save_together`].
    Save {
        meta: WorldMeta,
        players: Vec<(String, PlayerData)>,
        columns: Vec<Arc<Column>>,
    },
    /// Columns that were dropped, ahead of the next save.
    SaveColumns(Vec<Arc<Column>>),
    /// Boxed, as it has a column in it.
    LoadColumn(Box<Read>),
    LoadPlayer(Entity, String),
}

/// What the I/O thread has to say, apart from columns, which go to [`Chunks`] directly.
enum Answer {
    Written {
        columns: Vec<Arc<Column>>,
        players: Vec<(String, PlayerData)>,
        ok: bool,
    },
    Player(Entity, Option<Box<PlayerData>>),
    /// A player cannot be read now.
    Unreadable(Entity, String),
}

/// What the store held when it was opened.
#[derive(Default)]
pub(crate) struct Found {
    pub meta: Option<WorldMeta>,
    pub columns: Vec<ColumnPos>,
}

/// The I/O thread, if the world is kept anywhere. Dropping this also waits until everything is
/// written and the store is closed, so that the world can be opened again at once.
#[derive(Resource, Default)]
pub(crate) struct Storage {
    io: Option<Io>,
    /// Players to look up at the end of the tick, so that no answer comes in the tick that asks.
    wanted: Vec<(Entity, String)>,
    /// Players that were looked up, for [`Self::take_player`].
    players: FxHashMap<Entity, Option<PlayerData>>,
    /// Those who have left and may not be on disk yet. Part of every save until they are.
    left: FxHashMap<String, PlayerData>,
    /// Players that could not be read, and the [`Self::clock`] at which to try again.
    again: VecDeque<(u64, Entity, String)>,
    /// Ticks since the start.
    clock: u64,
    /// Ticks since everything was last saved.
    ticks: u32,
}

struct Io {
    requests: Sender<Request>,
    answers: Receiver<Answer>,
    /// Requests that the thread is not done with.
    open: Arc<AtomicUsize>,
    /// Set when the server stops: what has not been read by then is not wanted any more.
    closing: Arc<AtomicBool>,
    thread: JoinHandle<Result<()>>,
}

impl Storage {
    /// Starts the thread and waits until it has read what is needed to begin. A `meta` of `None`
    /// is a new world.
    pub fn open(store: Option<Box<dyn WorldStore>>) -> Result<(Self, Found)> {
        let Some(mut store) = store else {
            return Ok((Self::default(), Found::default()));
        };
        let (requests, incoming) = unbounded();
        let (outgoing, answers) = unbounded();
        let (loaded, found) = bounded(1);
        let open = Arc::<AtomicUsize>::default();
        let closing = Arc::<AtomicBool>::default();
        let (counted, stop) = (Arc::clone(&open), Arc::clone(&closing));
        let thread = std::thread::Builder::new()
            .name("server-io".into())
            .spawn(move || {
                let found = store.load_meta().and_then(|meta| {
                    let columns = store.saved_columns()?;
                    Ok(Found { meta, columns })
                });
                let failed = found.is_err();
                // The receiver waits for exactly this.
                let _ = loaded.send(found);
                if failed {
                    return Ok(());
                }
                serve(&mut *store, &incoming, &outgoing, &counted, &stop)
            })
            .map_err(|source| Error::Io {
                path: "the I/O thread".into(),
                source,
            })?;
        // Before looking at the result: an error also has to wait until the store is closed.
        let mut storage = Self::default();
        storage.io = Some(Io {
            requests,
            answers,
            open,
            closing,
            thread,
        });
        let found = found.recv().unwrap_or_else(|_| Err(panicked()))?;
        Ok((storage, found))
    }

    /// Whether anything is kept.
    pub fn keeps(&self) -> bool {
        self.io.is_some()
    }

    /// Whether the thread is at work. Not if it panicked, though requests are open for ever then.
    pub fn is_working(&self) -> bool {
        let working = |io: &Io| io.open.load(Ordering::Acquire) > 0 && !io.thread.is_finished();
        self.io.as_ref().is_some_and(working)
    }

    /// Whether the thread is at work, or answers wait to be taken in. Those to reads of columns
    /// wait in [`Chunks`].
    pub fn is_busy(&self) -> bool {
        // In this order: once the thread is done, all its answers are there to be seen.
        self.is_working() || self.io.as_ref().is_some_and(|io| !io.answers.is_empty())
    }

    pub fn save_meta(&self, meta: &WorldMeta) {
        self.send(Request::Save {
            meta: meta.clone(),
            players: Vec::new(),
            columns: Vec::new(),
        });
    }

    /// Keeps a player who is about to be gone, for the saves to come.
    fn player_left(&mut self, name: &str, pose: &Pose, carrier: &Carrier, body: PlayerVitals) {
        if self.keeps() {
            self.left
                .insert(name.to_owned(), player_data(pose, carrier, body));
        }
    }

    /// A player of this name is here again, and is saved with those who are.
    pub fn joined(&mut self, name: &str) {
        self.left.remove(name);
    }

    /// Asks for what was saved of a player. The answer comes in a later tick.
    pub fn load_player(&mut self, entity: Entity, name: &str) {
        match self.left.get(name) {
            // The disk may not have this yet.
            Some(&data) => {
                self.players.insert(entity, Some(data));
            }
            None => self.wanted.push((entity, name.to_owned())),
        }
    }

    /// The answer to [`load_player`](Self::load_player), once. `Some(None)` for a new player.
    pub fn take_player(&mut self, entity: Entity) -> Option<Option<PlayerData>> {
        self.players.remove(&entity)
    }

    fn send(&self, request: Request) {
        if let Some(io) = &self.io {
            io.open.fetch_add(1, Ordering::AcqRel);
            // Fails only if the thread panicked, which `close` reports.
            let _ = io.requests.send(request);
        }
    }

    /// Writes all that differs from the disk.
    pub fn save_all<'a>(
        &mut self,
        due: Due,
        meta: &WorldMeta,
        players: impl IntoIterator<Item = (&'a Player, &'a Pose, &'a Carrier, PlayerVitals)>,
        chunks: &mut Chunks,
    ) {
        self.ticks = 0;
        // With the periodic save, so that snapshots are small and memory does not stay as wide as
        // the widest it has been. Not when closing, which has to be quick.
        if due == Due::Changed {
            chunks.compact_edited();
        }
        if !self.keeps() {
            chunks.unsaved.forget();
            return;
        }
        if due == Due::Everything
            && let Some(io) = &self.io
        {
            io.closing.store(true, Ordering::Release);
        }
        let mut saved: Vec<(String, PlayerData)> = players
            .into_iter()
            .map(|(player, pose, carrier, body)| {
                let data = player_data(pose, carrier, body);
                (player.name.clone(), data)
            })
            .collect();
        let here = saved.len();
        for (name, &data) in &self.left {
            if !saved[..here].iter().any(|(other, _)| other == name) {
                saved.push((name.clone(), data));
            }
        }
        self.send(Request::Save {
            meta: meta.clone(),
            players: saved,
            columns: chunks.batch(due),
        });
    }

    fn save_left(&self, chunks: &mut Chunks) {
        let batch = chunks.batch(Due::Left);
        if !batch.is_empty() {
            self.send(Request::SaveColumns(batch));
        }
    }

    /// Waits until everything is written. Returns an error if the last write failed: after
    /// [`Self::save_all`] with [`Due::Everything`] that is the write of all that was not on disk,
    /// whatever failed before it.
    pub fn close(mut self) -> Result<()> {
        self.join()
    }

    fn join(&mut self) -> Result<()> {
        let Some(Io {
            requests,
            closing,
            thread,
            ..
        }) = self.io.take()
        else {
            return Ok(());
        };
        closing.store(true, Ordering::Release);
        drop(requests);
        thread.join().unwrap_or_else(|_| Err(panicked()))
    }
}

impl Drop for Storage {
    fn drop(&mut self) {
        if let Err(error) = self.join() {
            tracing::error!("the world was not closed properly: {error}");
        }
    }
}

/// The I/O thread. Goes on after an error, since later requests may still work, and returns the
/// outcome of the last write.
fn serve(
    store: &mut dyn WorldStore,
    requests: &Receiver<Request>,
    answers: &Sender<Answer>,
    open: &AtomicUsize,
    closing: &AtomicBool,
) -> Result<()> {
    let mut last = Ok(());
    // Columns of saves that failed. The next save may be on its way already, with players who
    // have what was taken out of these, so they go with that one. The server hears of the failure
    // and sends them once more, which does no harm.
    let mut owed: Vec<Arc<Column>> = Vec::new();
    for request in requests {
        // Answers to a server that is gone already go nowhere.
        match request {
            Request::Save {
                meta,
                players,
                columns,
            } => {
                owed.retain(|old| !columns.iter().any(|column| column.pos == old.pos));
                owed.extend(columns.iter().cloned());
                last = store.save_together(&meta, &players, &owed);
                report(&last);
                if last.is_ok() {
                    owed.clear();
                }
                let _ = answers.send(Answer::Written {
                    columns,
                    players,
                    ok: last.is_ok(),
                });
            }
            Request::SaveColumns(columns) => {
                last = store.save_columns(&columns);
                report(&last);
                // Not older ones after these.
                owed.retain(|old| !columns.iter().any(|column| column.pos == old.pos));
                if last.is_err() {
                    owed.extend(columns.iter().cloned());
                }
                let _ = answers.send(Answer::Written {
                    columns,
                    players: Vec::new(),
                    ok: last.is_ok(),
                });
            }
            Request::LoadColumn(read) => {
                if !closing.load(Ordering::Acquire) {
                    let pos = read.pos;
                    let found = store.load_column(pos);
                    if let Err(error) = &found {
                        tracing::error!(?pos, "a column cannot be read: {error}");
                    }
                    read.answer(found);
                }
            }
            Request::LoadPlayer(entity, name) => {
                let answer = match store.load_player(&name) {
                    Ok(player) => Answer::Player(entity, player.map(Box::new)),
                    Err(error) => {
                        tracing::error!(name, "a player cannot be read: {error}");
                        match error {
                            // Nothing that can be used is there, so they start afresh. The store
                            // keeps what it could not read.
                            Error::CorruptSave(_) => Answer::Player(entity, None),
                            _ => Answer::Unreadable(entity, name),
                        }
                    }
                };
                let _ = answers.send(answer);
            }
        }
        // Only now, so that whoever sees nothing open finds all answers.
        open.fetch_sub(1, Ordering::AcqRel);
    }
    last
}

fn report(written: &Result<()>) {
    if let Err(error) = written {
        tracing::error!("saving failed: {error}");
    }
}

fn player_data(pose: &Pose, carrier: &Carrier, body: PlayerVitals) -> PlayerData {
    let mut data = PlayerData::new(pose.position, pose.yaw, pose.pitch);
    data.flying = pose.flying;
    data.items = *carrier.inventory.items();
    data.held = carrier.inventory.held_slot();
    data.vitals = body;
    data
}

/// Takes in what the I/O thread has done. Runs first in a tick.
pub(crate) fn receive(mut storage: ResMut<Storage>, mut chunks: ResMut<Chunks>) {
    let storage = &mut *storage;
    let Some(io) = &storage.io else { return };
    for answer in io.answers.try_iter() {
        match answer {
            Answer::Written {
                columns,
                players,
                ok,
            } => {
                chunks.unsaved.written(&columns, ok);
                if ok {
                    for (name, data) in players {
                        if storage.left.get(&name) == Some(&data) {
                            storage.left.remove(&name);
                        }
                    }
                }
            }
            Answer::Player(entity, player) => {
                storage.players.insert(entity, player.map(|player| *player));
            }
            Answer::Unreadable(entity, name) => {
                let at = storage.clock + READ_AGAIN_TICKS;
                storage.again.push_back((at, entity, name));
            }
        }
    }
}

/// A player with all that is saved of them, and whether they are on their way out.
type Leaver = (
    Entity,
    &'static Player,
    &'static Pose,
    &'static mut Carrier,
    &'static mut Viewing,
    Has<Leaving>,
    Living,
);

/// Saves what is due, sees players off, and hands the reads of this tick to the I/O thread. Runs
/// last in a tick, when everything that changes the world has run.
pub(crate) fn save(
    mut commands: Commands,
    mut storage: ResMut<Storage>,
    mut chunks: ResMut<Chunks>,
    info: Res<WorldInfo>,
    content: Res<Blocks>,
    mut players: Query<Leaver>,
    joining: Query<(), With<Joining>>,
) {
    let mut left = false;
    for (entity, player, pose, mut carrier, mut viewing, leaving, body) in &mut players {
        if leaving {
            // Nobody is left to do it.
            let mut hands = Hands {
                carrier: &mut carrier,
                viewing: &mut viewing,
                pose,
                creative: false,
            };
            hands.close(&mut chunks, &content.0.items);
            storage.player_left(&player.name, pose, &carrier, survival::saved(body, pose));
            commands.entity(entity).despawn();
            left = true;
        }
    }
    storage.ticks += 1;
    storage.clock += 1;
    let save_all = |storage: &mut Storage, chunks: &mut Chunks| {
        let players = players.iter().filter(|(.., leaving, _)| !leaving);
        let players = players.map(|(_, player, pose, carrier, _, _, body)| {
            (player, pose, carrier, survival::saved(body, pose))
        });
        storage.save_all(Due::Changed, &info.0, players, chunks);
    };
    // Someone who leaves is saved with all the blocks, so that what is kept of them is never
    // newer than the world around them.
    if storage.ticks >= SAVE_TICKS || (left && storage.keeps()) {
        save_all(&mut storage, &mut chunks);
    } else if !storage.keeps() {
        chunks.unsaved.forget();
    } else if info.0.game_mode != GameMode::Creative {
        // What was in such a column may be in a pocket by now, or the other way round. So either
        // the disk gets both, or it gets neither and the column waits for the next save.
        if chunks.unsaved.left() > MOST_LEFT {
            save_all(&mut storage, &mut chunks);
        }
    } else if chunks.unsaved.left() > 0 {
        storage.save_left(&mut chunks);
    }
    for read in chunks.reads() {
        storage.send(Request::LoadColumn(Box::new(read)));
    }
    let now = storage.clock;
    while let Some((_, entity, name)) = storage.again.pop_front_if(|(at, ..)| *at <= now) {
        // They may have given up.
        if joining.contains(entity) {
            storage.load_player(entity, &name);
        }
    }
    let mut wanted = std::mem::take(&mut storage.wanted);
    for (entity, name) in wanted.drain(..) {
        // They may have left in this very tick, and the disk may fail.
        if let Some(&data) = storage.left.get(&name) {
            storage.players.insert(entity, Some(data));
        } else {
            storage.send(Request::LoadPlayer(entity, name));
        }
    }
    storage.wanted = wanted;
}

fn panicked() -> Error {
    Error::Storage("the I/O thread panicked".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashMap, VecDeque};
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Mutex, OnceLock, mpsc};
    use std::time::{Duration, Instant};

    use glam::{DVec3, Vec3};
    use outcrop_content::Content;
    use outcrop_jobs::JobPool;
    use outcrop_protocol::{
        ClientMsg, ClientTransport, ColumnGenerator, MoveInput, PROTOCOL_VERSION, ServerMsg,
    };
    use outcrop_save::RedbStore;
    use outcrop_save::testing::{self, Faults};
    use outcrop_types::{
        BiomeId, BlockPos, BlockState, Direction, ItemId, ItemStack, LocalPos, WorldTime,
    };
    use outcrop_world::{ColumnStage, PendingItem, Section};
    use proptest::prelude::*;

    use crate::{ServerConfig, Sim, TransportKind};

    const BOTH: [TransportKind; 2] = [TransportKind::Local, TransportKind::Serialized];
    /// Turns a hang into a failure.
    const LONG: Duration = Duration::from_secs(30);

    // A reference for `Unsaved`: a disk, a queue of writes, and what each column should hold.

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Edit(usize),
        Unload(usize),
        Load(usize),
        Save(bool),
        Answer(bool),
    }

    fn steps() -> impl Strategy<Value = Vec<Step>> {
        let step = prop_oneof![
            (0..4_usize).prop_map(Step::Edit),
            (0..4_usize).prop_map(Step::Unload),
            (0..4_usize).prop_map(Step::Load),
            any::<bool>().prop_map(Step::Save),
            any::<bool>().prop_map(Step::Answer),
        ];
        prop::collection::vec(step, 0..60)
    }

    fn pos(i: usize) -> ColumnPos {
        ColumnPos::new(i as i32, 0)
    }

    /// A column that says how often it was edited.
    fn version(column: &Column) -> u32 {
        column.height(column.pos.x * 32, 0) as u32
    }

    fn with_version(i: usize, version: u32) -> Arc<Column> {
        let mut column = Column::empty(pos(i));
        column.heights_mut()[0] = version as i16;
        Arc::new(column)
    }

    #[derive(Default)]
    struct Model {
        unsaved: Unsaved,
        /// Edits of each column so far.
        truth: [u32; 4],
        loaded: HashMap<ColumnPos, Arc<Column>>,
        disk: HashMap<ColumnPos, u32>,
        /// Writes that the I/O thread has not answered, oldest first.
        queue: VecDeque<Vec<Arc<Column>>>,
    }

    impl Model {
        fn save(&mut self, due: Due) {
            let loaded = &self.loaded;
            let batch = self.unsaved.batch(due, |pos| loaded.get(&pos));
            if !batch.is_empty() {
                self.queue.push_back(batch);
            }
        }

        fn answer(&mut self, ok: bool) {
            let Some(batch) = self.queue.pop_front() else {
                return;
            };
            if ok {
                for column in &batch {
                    self.disk.insert(column.pos, version(column));
                }
            }
            self.unsaved.written(&batch, ok);
        }

        fn run(&mut self, step: Step) {
            match step {
                Step::Edit(i) => {
                    if self.loaded.contains_key(&pos(i)) {
                        self.truth[i] += 1;
                        self.loaded.insert(pos(i), with_version(i, self.truth[i]));
                        self.unsaved.edited(pos(i));
                    }
                }
                Step::Unload(i) => {
                    if let Some(column) = self.loaded.remove(&pos(i)) {
                        self.unsaved.unload(&column);
                    }
                }
                Step::Load(i) => {
                    if self.loaded.contains_key(&pos(i)) {
                        return;
                    }
                    let column = match self.unsaved.source(pos(i)) {
                        Source::Memory(column) => column,
                        Source::Disk => {
                            // A read comes after all writes that are queued.
                            let queued = self.queue.iter().flatten().any(|c| c.pos == pos(i));
                            assert!(!queued, "read while being written");
                            with_version(i, self.disk[&pos(i)])
                        }
                        Source::Generator => {
                            assert!(!self.disk.contains_key(&pos(i)));
                            with_version(i, 0)
                        }
                    };
                    assert_eq!(version(&column), self.truth[i], "column {i} lost edits");
                    self.loaded.insert(pos(i), column);
                }
                Step::Save(all) => self.save(if all { Due::Changed } else { Due::Left }),
                Step::Answer(ok) => self.answer(ok),
            }
        }
    }

    proptest! {
        /// Whatever happens, no edit is lost: a column that is loaded again has all of them, and
        /// after the last save the disk has them too.
        #[test]
        fn no_edit_is_lost(steps in steps()) {
            let mut model = Model::default();
            for step in steps {
                model.run(step);
            }
            // As `stop` does: everything once more, after which all writes work.
            model.save(Due::Everything);
            while !model.queue.is_empty() {
                model.answer(true);
            }
            for i in 0..4 {
                if model.truth[i] > 0 {
                    prop_assert_eq!(model.disk.get(&pos(i)), Some(&model.truth[i]));
                }
            }
            prop_assert!(model.unsaved.columns.is_empty());
        }
    }

    // The server with a world on disk.

    fn content() -> Arc<Content> {
        static CONTENT: OnceLock<Arc<Content>> = OnceLock::new();
        let load = || {
            let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
            Content::load(&[pack]).unwrap()
        };
        Arc::clone(CONTENT.get_or_init(load))
    }

    fn state(name: &str) -> BlockState {
        content().blocks.state(name).unwrap()
    }

    /// Flat rock.
    struct Flat;

    impl ColumnGenerator for Flat {
        fn generate(&self, pos: ColumnPos) -> Column {
            let mut column = Column::empty(pos);
            column.sections[..6].fill(Arc::new(Section::uniform(state("stone"))));
            column.recompute_heights(|state| !state.is_air());
            column.stage = ColumnStage::Features;
            column
        }

        fn fill_biomes(&self, column: &mut Column) {
            for biome in column.biomes_mut() {
                if *biome == BiomeId::UNKNOWN {
                    *biome = BiomeId(2);
                }
            }
        }

        fn spawn_point(&self) -> BlockPos {
            BlockPos::new(0, 64, 0)
        }

        fn version(&self) -> u32 {
            1
        }
    }

    /// A place in the column of the origin, and one in a column next to it.
    const HERE: BlockPos = BlockPos::new(3, 80, 4);
    const THERE: BlockPos = BlockPos::new(40, -20, -9);

    fn sim(transport: TransportKind, store: impl WorldStore + 'static) -> Sim {
        let jobs = Arc::new(JobPool::new(2).unwrap());
        let mut config = ServerConfig::new(1, content(), Arc::new(Flat), jobs);
        config.transport = transport;
        config.store = Some(Box::new(store));
        Sim::new(config).unwrap()
    }

    /// The real store, which does not wait for the disk. These tests are about what the server
    /// gives the store and gets back, and open a world hundreds of times: waiting took most of
    /// their time, and on some systems more than [`LONG`]. That a write is on the disk when the
    /// call returns is for the tests of `outcrop-save`.
    fn open(dir: &Path) -> RedbStore {
        faulty(dir).0
    }

    struct Player {
        transport: Box<dyn ClientTransport>,
        /// Where the server put the player, and the time it said.
        welcome: Option<(DVec3, f32, WorldTime)>,
        /// Whether the server said to take off again.
        flying: bool,
        columns: BTreeMap<(i32, i32), Arc<Column>>,
        seq: u32,
    }

    impl Player {
        fn join(sim: &mut Sim) -> Self {
            let mut transport = sim.connect();
            transport
                .send(ClientMsg::Hello {
                    protocol: PROTOCOL_VERSION,
                    name: "tester".into(),
                    view_distance: 2,
                })
                .unwrap();
            Self {
                transport,
                welcome: None,
                flying: false,
                columns: BTreeMap::new(),
                seq: 0,
            }
        }

        fn move_to(&mut self, position: DVec3, yaw: f32) {
            self.seq += 1;
            let input = MoveInput {
                seq: self.seq,
                position,
                velocity: Vec3::ZERO,
                yaw,
                pitch: 0.25,
                on_ground: false,
                sneaking: false,
                flying: true,
            };
            self.transport.send(ClientMsg::Move(input)).unwrap();
        }

        fn read(&mut self) {
            while let Ok(Some(msg)) = self.transport.try_recv() {
                match msg {
                    ServerMsg::Welcome {
                        position,
                        yaw,
                        time,
                        ..
                    } => self.welcome = Some((position, yaw, time)),
                    ServerMsg::SetFlying(flying) => self.flying = flying,
                    ServerMsg::ColumnLoaded(column) => {
                        self.columns.insert((column.pos.x, column.pos.z), column);
                    }
                    ServerMsg::ColumnUnloaded(pos) => {
                        self.columns.remove(&(pos.x, pos.z));
                    }
                    ServerMsg::BlocksChanged { section, blocks } => {
                        let column = self.columns.get_mut(&(section.x, section.z)).unwrap();
                        for (local, state) in blocks {
                            Arc::make_mut(column).set(section.block(local), state);
                        }
                    }
                    _ => {}
                }
            }
        }

        fn block(&self, pos: BlockPos) -> Option<BlockState> {
            let column = pos.column();
            self.columns.get(&(column.x, column.z)).map(|c| c.get(pos))
        }
    }

    /// Ticks until the condition holds.
    fn tick_until(sim: &mut Sim, player: &mut Player, mut done: impl FnMut(&Sim, &Player) -> bool) {
        let start = Instant::now();
        loop {
            sim.tick();
            player.read();
            if done(sim, player) {
                return;
            }
            assert!(start.elapsed() < LONG, "still waiting");
            // Not as fast as it can: every 600th tick saves, which would pile up.
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Ticks until the player has the columns around, with both places in them.
    fn settle(sim: &mut Sim, player: &mut Player) {
        tick_until(sim, player, |sim, player| {
            !sim.is_busy() && player.block(HERE).is_some() && player.block(THERE).is_some()
        });
    }

    fn set_block(sim: &mut Sim, pos: BlockPos, state: BlockState) {
        let mut chunks = sim.world_mut().resource_mut::<Chunks>();
        assert!(chunks.set_block(pos, state).is_some(), "not loaded");
    }

    /// Makes the next tick one that saves everything.
    fn save_next_tick(sim: &mut Sim) {
        sim.world_mut().resource_mut::<Storage>().ticks = SAVE_TICKS - 1;
    }

    #[test]
    fn edits_time_and_the_player_survive_a_restart() {
        for transport in BOTH {
            let dir = tempfile::tempdir().unwrap();
            let mut first = sim(transport, open(dir.path()));
            let mut player = Player::join(&mut first);
            settle(&mut first, &mut player);
            let spawn = DVec3::new(0.5, 64.0, 0.5);
            // Time passes while the player's data is read, which takes as long as it takes.
            let (position, yaw, time) = player.welcome.expect("welcomed");
            assert_eq!((position, yaw), (spawn, 0.0));
            assert!(time <= first.time(), "{time:?}");
            set_block(&mut first, HERE, state("planks"));
            set_block(&mut first, THERE, state("log[axis=x]"));
            first.world_mut().resource_mut::<WorldInfo>().0.time = WorldTime(12_345);
            // The last move and the goodbye are still on their way when the server stops.
            let position = DVec3::new(9.25, 90.0, -3.5);
            player.move_to(position, 1.5);
            player.transport.send(ClientMsg::Goodbye).unwrap();
            drop(player);
            first.stop().unwrap();
            // Stopping ticks once more.
            let kept = WorldTime(12_346);
            assert_eq!(open(dir.path()).load_meta().unwrap().unwrap().time, kept);

            let mut second = sim(transport, open(dir.path()));
            let mut player = Player::join(&mut second);
            settle(&mut second, &mut player);
            let (at, yaw, time) = player.welcome.expect("welcomed");
            assert_eq!((at, yaw), (position, 1.5));
            assert!((kept..=second.time()).contains(&time), "{time:?}");
            // The last move was one in the air.
            assert!(player.flying);
            assert_eq!(player.block(HERE), Some(state("planks")));
            assert_eq!(player.block(THERE), Some(state("log[axis=x]")));
            assert_eq!(
                player.block(BlockPos::new(HERE.x, HERE.y + 1, HERE.z)),
                Some(BlockState::AIR)
            );
            second.stop().unwrap();
            // Only what was changed is kept.
            let saved = open(dir.path()).saved_columns().unwrap();
            assert_eq!(saved.len(), 2, "{saved:?}");
        }
    }

    /// Worlds from before there were biomes do not say which they have.
    #[test]
    fn columns_without_biomes_get_those_of_the_generator() {
        for transport in BOTH {
            let dir = tempfile::tempdir().unwrap();
            let mut old = Flat.generate(HERE.column());
            old.set(HERE, state("planks"));
            old.biomes_mut().fill(BiomeId::UNKNOWN);
            old.biomes_mut()[5] = BiomeId(1);
            open(dir.path()).save_columns(&[Arc::new(old)]).unwrap();

            let mut sim = sim(transport, open(dir.path()));
            let mut player = Player::join(&mut sim);
            settle(&mut sim, &mut player);
            assert_eq!(player.block(HERE), Some(state("planks")));
            let biomes = player.columns[&(0, 0)].biomes();
            assert_eq!(biomes[5], BiomeId(1));
            let others = biomes.iter().enumerate().filter(|(i, _)| *i != 5);
            assert!(others.into_iter().all(|(_, &biome)| biome == BiomeId(2)));
            sim.stop().unwrap();
        }
    }

    #[test]
    fn a_dropped_column_is_saved_and_comes_back() {
        for transport in BOTH {
            let dir = tempfile::tempdir().unwrap();
            let mut sim = sim(transport, open(dir.path()));
            let mut player = Player::join(&mut sim);
            settle(&mut sim, &mut player);
            set_block(&mut sim, HERE, state("bricks"));
            // Far away, and back before anything can be known to be written, then again.
            let away = DVec3::new(2000.0, 90.0, 0.0);
            let home = DVec3::new(0.5, 70.0, 0.5);
            player.move_to(away, 0.0);
            sim.tick();
            player.move_to(home, 0.0);
            settle(&mut sim, &mut player);
            assert_eq!(player.block(HERE), Some(state("bricks")));
            player.move_to(away, 0.0);
            tick_until(&mut sim, &mut player, |sim, player| {
                !sim.is_busy() && player.block(HERE).is_none()
            });
            assert!(
                sim.world_mut()
                    .resource::<Chunks>()
                    .unsaved
                    .columns
                    .is_empty()
            );
            player.move_to(home, 0.0);
            settle(&mut sim, &mut player);
            assert_eq!(player.block(HERE), Some(state("bricks")));
            sim.stop().unwrap();
        }
    }

    /// An item can go from a column to a player and back. If the game crashed after one of them was
    /// written and before the other, it would be there twice, or not at all.
    #[test]
    fn where_items_count_columns_are_only_written_with_the_players() {
        for mode in [GameMode::Creative, GameMode::Survival] {
            let dir = tempfile::tempdir().unwrap();
            let mut sim = sim(TransportKind::Local, open(dir.path()));
            sim.world_mut().resource_mut::<WorldInfo>().0.game_mode = mode;
            let mut player = Player::join(&mut sim);
            settle(&mut sim, &mut player);
            set_block(&mut sim, HERE, state("bricks"));
            save_next_tick(&mut sim);
            let unsaved = |sim: &mut Sim| {
                let unsaved = &sim.world_mut().resource::<Chunks>().unsaved;
                (unsaved.left(), unsaved.columns.len())
            };
            tick_until(&mut sim, &mut player, |_, _| true);
            set_block(&mut sim, HERE, state("planks"));
            // Nobody gets there so fast on foot.
            let world = sim.world_mut();
            let mut poses = world.query::<&mut Pose>();
            poses.single_mut(world).unwrap().position = DVec3::new(2000.0, 90.0, 0.0);
            tick_until(&mut sim, &mut player, |sim, player| {
                !sim.is_busy() && player.block(HERE).is_none()
            });
            // As long as it takes to be sure that nothing is on its way to the disk.
            (0..50).for_each(|_| sim.tick());
            if mode == GameMode::Survival {
                assert_eq!(unsaved(&mut sim), (1, 1));
                save_next_tick(&mut sim);
            }
            tick_until(&mut sim, &mut player, |_, _| true);
            let start = Instant::now();
            while unsaved(&mut sim) != (0, 0) {
                assert!(start.elapsed() < LONG, "{mode:?}: {:?}", unsaved(&mut sim));
                sim.tick();
            }
            sim.stop().unwrap();
            let mut store = open(dir.path());
            let column = store.load_column(HERE.column()).unwrap().unwrap();
            assert_eq!(column.get(HERE), state("planks"));
        }
    }

    /// The players of the second save may have what was taken out of a column of the first.
    #[test]
    fn a_save_that_fails_goes_with_the_one_behind_it() {
        let dir = tempfile::tempdir().unwrap();
        let (store, saving, go_on) = slow(dir.path());
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        set_block(&mut sim, HERE, state("clay"));
        save_next_tick(&mut sim);
        sim.tick();
        assert_eq!(saving.recv_timeout(LONG).unwrap().len(), 1);
        // The next one is on its way before anybody knows how the first ends.
        set_block(&mut sim, THERE, state("bricks"));
        save_next_tick(&mut sim);
        sim.tick();
        go_on.send(false).unwrap();
        let mut both = saving.recv_timeout(LONG).unwrap();
        both.sort_by_key(|column| column.pos != HERE.column());
        assert_eq!(both.len(), 2);
        assert_eq!(both[0].get(HERE), state("clay"));
        assert_eq!(both[1].get(THERE), state("bricks"));
        go_on.send(true).unwrap();
        tick_until(&mut sim, &mut player, |sim, _| !sim.is_busy());
        // Whatever comes now passes.
        drop(go_on);
        save_next_tick(&mut sim);
        sim.tick();
        tick_until(&mut sim, &mut player, |sim, _| !sim.is_busy());
        assert_eq!(unsaved(&mut sim), 0);
        sim.stop().unwrap();
    }

    /// The disk has nothing of them, as it fails, but the server does.
    #[test]
    fn who_comes_back_in_the_tick_they_leave_has_what_they_had() {
        let dir = tempfile::tempdir().unwrap();
        let (store, faults) = faulty(dir.path());
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        faults.fail_writes(true);
        let position = DVec3::new(6.5, 90.0, 7.5);
        player.move_to(position, 0.5);
        player.transport.send(ClientMsg::Goodbye).unwrap();
        let mut again = Player::join(&mut sim);
        settle(&mut sim, &mut again);
        assert_eq!(again.welcome.map(|w| (w.0, w.1)), Some((position, 0.5)));
        faults.fail_writes(false);
        sim.stop().unwrap();
    }

    #[test]
    fn items_that_nothing_is_known_about_wait_on_the_ground() {
        let dir = tempfile::tempdir().unwrap();
        let mut sim = sim(TransportKind::Local, open(dir.path()));
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        let coal = content().items.id("coal").unwrap();
        let [strange, known] = [ItemId(60_000), coal].map(|item| PendingItem {
            stack: ItemStack::new(item, 3).unwrap(),
            position: HERE.min_corner(),
            velocity: DVec3::ZERO,
            left: 5,
        });
        let mut chunks = sim.world_mut().resource_mut::<Chunks>();
        chunks.updates.items.load(&[strange, known]);
        (0..10).for_each(|_| sim.tick());
        assert_eq!(sim.dropped(), [strange.stack]);
    }

    /// Every block in the 3×3 columns around the origin that is not as the generator makes it.
    fn changed_blocks(player: &Player) -> Vec<(BlockPos, String)> {
        let mut changed = Vec::new();
        for (x, z) in (0..9).map(|i| (i % 3 - 1, i / 3 - 1)) {
            let column = &player.columns[&(x, z)];
            let before = Flat.generate(column.pos);
            for i in 0..column.sections.len() {
                if column.sections[i] == before.sections[i] {
                    continue;
                }
                let section = column.pos.section(i);
                for local in (0..outcrop_types::SECTION_VOLUME).filter_map(LocalPos::from_index) {
                    let pos = section.block(local);
                    let now = column.get(pos);
                    if now != before.get(pos) {
                        changed.push((pos, content().blocks.name(now)));
                    }
                }
            }
        }
        changed
    }

    /// Ticks until no block has anything left to do.
    fn rest(sim: &mut Sim, player: &mut Player) {
        settle(sim, player);
        tick_until(sim, player, |sim, _| {
            let chunks = sim.world.resource::<Chunks>();
            chunks.updates.waiting() == 0 && chunks.updates.falling.is_empty()
        });
        sim.tick();
        player.read();
    }

    /// Two blocks that begin to fall, and water that begins to flow.
    fn begin(sim: &mut Sim) {
        // High enough to be in the air for a second and a half.
        let high = BlockPos::new(HERE.x, 90, HERE.z);
        set_block(sim, high, state("sand"));
        set_block(sim, high.step(Direction::Up), state("gravel"));
        // On the border of two columns.
        set_block(sim, BlockPos::new(31, 64, 9), state("water"));
    }

    /// Lets sand fall and water flow, and calls `interrupt` in one tick after the other of that.
    /// Whenever it is, all has to go on as if nothing had happened.
    fn interrupted(
        transport: TransportKind,
        dir: &Path,
        ticks: Option<u32>,
        mut interrupt: impl FnMut(Sim, Player) -> (Sim, Player),
    ) -> Vec<(BlockPos, String)> {
        let mut sim = sim(transport, open(dir));
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        begin(&mut sim);
        if let Some(ticks) = ticks {
            for _ in 0..ticks {
                sim.tick();
            }
            (sim, player) = interrupt(sim, player);
        }
        rest(&mut sim, &mut player);
        let changed = changed_blocks(&player);
        sim.stop().unwrap();
        // It is all done, and the disk knows.
        let mut store = open(dir);
        for pos in store.saved_columns().unwrap() {
            let column = store.load_column(pos).unwrap().unwrap();
            assert_eq!(column.pending, None, "{pos:?}");
        }
        changed
    }

    #[test]
    fn what_blocks_were_about_to_do_survives_a_restart() {
        for transport in BOTH {
            let dir = tempfile::tempdir().unwrap();
            let expected = interrupted(transport, dir.path(), None, |sim, player| (sim, player));
            let sand: Vec<_> = (expected.iter())
                .filter(|(_, name)| name == "sand" || name == "gravel")
                .map(|(pos, name)| (pos.y, &name[..]))
                .collect();
            assert_eq!(sand, [(64, "sand"), (65, "gravel")]);
            assert!(expected.len() > 80, "the water has flowed");
            for ticks in [0, 1, 2, 3, 4, 9, 20, 29, 30, 31, 32, 33, 34, 35, 36] {
                let dir = tempfile::tempdir().unwrap();
                let changed = interrupted(transport, dir.path(), Some(ticks), |sim, player| {
                    drop(player);
                    sim.stop().unwrap();
                    let mut sim = self::sim(transport, open(dir.path()));
                    let player = Player::join(&mut sim);
                    (sim, player)
                });
                assert!(changed == expected, "after {ticks} ticks: {changed:?}");
            }
        }
    }

    #[test]
    fn what_blocks_were_about_to_do_waits_in_a_dropped_column() {
        for transport in BOTH {
            let dir = tempfile::tempdir().unwrap();
            let expected = interrupted(transport, dir.path(), None, |sim, player| (sim, player));
            for ticks in [0, 1, 2, 3, 9, 30, 33] {
                for back_at_once in [true, false] {
                    let dir = tempfile::tempdir().unwrap();
                    let go = |mut sim: Sim, mut player: Player| {
                        player.move_to(DVec3::new(2000.0, 90.0, 0.0), 0.0);
                        sim.tick();
                        if !back_at_once {
                            tick_until(&mut sim, &mut player, |sim, player| {
                                !sim.is_busy() && player.block(HERE).is_none()
                            });
                        }
                        player.move_to(DVec3::new(0.5, 70.0, 0.5), 0.0);
                        (sim, player)
                    };
                    let changed = interrupted(transport, dir.path(), Some(ticks), go);
                    assert!(changed == expected, "after {ticks} ticks: {changed:?}");
                }
            }
        }
    }

    /// The periodic save in the middle of it takes nothing away and adds nothing.
    #[test]
    fn a_save_disturbs_nothing_that_blocks_are_about_to_do() {
        let transport = TransportKind::Local;
        let dir = tempfile::tempdir().unwrap();
        let expected = interrupted(transport, dir.path(), None, |sim, player| (sim, player));
        for ticks in [1, 12, 31] {
            let dir = tempfile::tempdir().unwrap();
            let save = |mut sim: Sim, player: Player| {
                save_next_tick(&mut sim);
                (sim, player)
            };
            let changed = interrupted(transport, dir.path(), Some(ticks), save);
            assert!(changed == expected, "after {ticks} ticks: {changed:?}");
        }
    }

    /// Neither a periodic save that fails, nor a dropped column that cannot be written and comes
    /// back, nor one that is written only when the server stops loses what is going on.
    #[test]
    fn what_blocks_were_about_to_do_survives_writes_that_fail() {
        for transport in BOTH {
            let dir = tempfile::tempdir().unwrap();
            let expected = interrupted(transport, dir.path(), None, |sim, player| (sim, player));
            for ticks in [1, 3, 12, 30, 33] {
                for leaves in [false, true] {
                    let dir = tempfile::tempdir().unwrap();
                    let (store, faults) = faulty(dir.path());
                    let mut sim = sim(transport, store);
                    let mut player = Player::join(&mut sim);
                    settle(&mut sim, &mut player);
                    begin(&mut sim);
                    for _ in 0..ticks {
                        sim.tick();
                    }
                    faults.fail_writes(true);
                    if leaves {
                        player.move_to(DVec3::new(2000.0, 90.0, 0.0), 0.0);
                        tick_until(&mut sim, &mut player, |sim, player| {
                            !sim.is_busy() && player.block(HERE).is_none()
                        });
                        assert!(unsaved(&mut sim) > 0);
                        player.move_to(DVec3::new(0.5, 70.0, 0.5), 0.0);
                        settle(&mut sim, &mut player);
                    } else {
                        save_next_tick(&mut sim);
                        sim.tick();
                        let_work(&sim);
                        sim.tick();
                        assert!(unsaved(&mut sim) > 0);
                    }
                    // Nothing of it is on the disk so far.
                    faults.fail_writes(false);
                    drop(player);
                    sim.stop().unwrap();

                    let mut sim = self::sim(transport, open(dir.path()));
                    let mut player = Player::join(&mut sim);
                    rest(&mut sim, &mut player);
                    let changed = changed_blocks(&player);
                    assert!(
                        changed == expected,
                        "after {ticks} ticks, {leaves}: {changed:?}"
                    );
                    sim.stop().unwrap();
                }
            }
        }
    }

    /// Nothing is around the outermost columns, so what happens in them has to wait.
    #[test]
    fn blocks_at_the_edge_of_what_is_loaded_wait_for_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let mut sim = sim(TransportKind::Local, open(dir.path()));
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        let edge = BlockPos::new(3 * 32 + 5, 70, 5);
        set_block(&mut sim, edge, state("sand"));
        for _ in 0..100 {
            sim.tick();
        }
        let block = |sim: &Sim, pos: BlockPos| {
            let chunks = sim.world.resource::<Chunks>();
            chunks.get(pos.column()).map(|column| column.get(pos))
        };
        assert_eq!(block(&sim, edge), Some(state("sand")));
        let (loaded, _) = sim.columns();
        player.move_to(DVec3::new(40.0, 90.0, 0.5), 0.0);
        let ground = BlockPos::new(edge.x, 64, edge.z);
        tick_until(&mut sim, &mut player, |sim, _| {
            block(sim, ground) == Some(state("sand"))
        });
        assert_eq!(block(&sim, edge), Some(BlockState::AIR));
        // It got there because the player did, and not by loading anything itself.
        assert!(sim.columns().0 <= loaded + 20);
    }

    /// A store that says what it was asked to save, waits to be let go on, and fails if told to.
    struct Slow {
        store: RedbStore,
        saving: mpsc::Sender<Vec<Arc<Column>>>,
        go_on: mpsc::Receiver<bool>,
    }

    impl WorldStore for Slow {
        fn load_meta(&mut self) -> Result<Option<WorldMeta>> {
            self.store.load_meta()
        }

        fn save_meta(&mut self, meta: &WorldMeta) -> Result<()> {
            self.store.save_meta(meta)
        }

        fn load_column(&mut self, pos: ColumnPos) -> Result<Option<Column>> {
            self.store.load_column(pos)
        }

        fn save_columns(&mut self, columns: &[Arc<Column>]) -> Result<()> {
            self.saving.send(columns.to_vec()).unwrap();
            // Without a word once the test is over, or has failed.
            if self.go_on.recv_timeout(LONG).unwrap_or(true) {
                self.store.save_columns(columns)
            } else {
                Err(Error::Storage("the disk is full".into()))
            }
        }
    }

    fn slow(dir: &Path) -> (Slow, mpsc::Receiver<Vec<Arc<Column>>>, mpsc::Sender<bool>) {
        let (saving, saved) = mpsc::channel();
        let (go_on, waiting) = mpsc::channel();
        let store = Slow {
            store: open(dir),
            saving,
            go_on: waiting,
        };
        (store, saved, go_on)
    }

    #[test]
    fn a_column_changed_while_it_is_saved_stays_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let (store, saving, go_on) = slow(dir.path());
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        set_block(&mut sim, HERE, state("clay"));
        save_next_tick(&mut sim);
        sim.tick();
        let batch = saving.recv_timeout(LONG).unwrap();
        assert_eq!(batch.len(), 1);

        // The I/O thread is in the middle of writing, and the world goes on.
        set_block(&mut sim, HERE, state("bricks"));
        for _ in 0..3 {
            sim.tick();
        }
        // The snapshot is as it was.
        assert_eq!(batch[0].get(HERE), state("clay"));
        go_on.send(true).unwrap();
        tick_until(&mut sim, &mut player, |sim, _| !sim.is_busy());
        save_next_tick(&mut sim);
        sim.tick();
        let batch = saving.recv_timeout(LONG).unwrap();
        assert_eq!(batch[0].get(HERE), state("bricks"));
        go_on.send(true).unwrap();
        tick_until(&mut sim, &mut player, |sim, _| !sim.is_busy());

        // Nothing is left to write.
        save_next_tick(&mut sim);
        sim.tick();
        sim.stop().unwrap();
        assert!(saving.try_recv().is_err());
    }

    /// Waits without a tick, as a stepped game does.
    fn let_work(sim: &Sim) {
        let start = Instant::now();
        while sim.is_working() {
            assert!(start.elapsed() < LONG, "still at work");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn the_server_is_busy_until_it_has_taken_in_the_answers() {
        let dir = tempfile::tempdir().unwrap();
        let (store, saving, go_on) = slow(dir.path());
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        // The player is looked up.
        sim.tick();
        let_work(&sim);
        assert!(sim.world_mut().resource::<Storage>().is_busy());
        settle(&mut sim, &mut player);

        // A write.
        set_block(&mut sim, HERE, state("clay"));
        save_next_tick(&mut sim);
        sim.tick();
        saving.recv_timeout(LONG).unwrap();
        assert!(sim.is_working() && sim.is_busy());
        go_on.send(true).unwrap();
        let_work(&sim);
        assert!(sim.is_busy());
        assert_eq!(unsaved(&mut sim), 1);
        sim.tick();
        assert!(!sim.is_busy());
        assert_eq!(unsaved(&mut sim), 0);

        // A column that is read again, and those around it that are made again.
        player.move_to(DVec3::new(2000.0, 90.0, 0.0), 0.0);
        tick_until(&mut sim, &mut player, |sim, player| {
            !sim.is_busy() && player.block(HERE).is_none()
        });
        player.move_to(DVec3::new(0.5, 90.0, 0.5), 0.0);
        sim.tick();
        let_work(&sim);
        assert!(sim.world_mut().resource::<Chunks>().is_busy());
        settle(&mut sim, &mut player);
        assert_eq!(player.block(HERE), Some(state("clay")));
        sim.stop().unwrap();
    }

    /// A store that panics when it is to save columns.
    struct Panics(RedbStore);

    impl WorldStore for Panics {
        fn load_meta(&mut self) -> Result<Option<WorldMeta>> {
            self.0.load_meta()
        }

        fn save_meta(&mut self, meta: &WorldMeta) -> Result<()> {
            self.0.save_meta(meta)
        }

        fn load_column(&mut self, pos: ColumnPos) -> Result<Option<Column>> {
            self.0.load_column(pos)
        }

        fn save_columns(&mut self, _: &[Arc<Column>]) -> Result<()> {
            panic!("a test made this store panic");
        }
    }

    #[test]
    fn nobody_waits_for_an_io_thread_that_panicked() {
        let dir = tempfile::tempdir().unwrap();
        let mut sim = sim(TransportKind::Local, Panics(open(dir.path())));
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        set_block(&mut sim, HERE, state("clay"));
        // The second time it is gone already.
        for _ in 0..2 {
            save_next_tick(&mut sim);
            sim.tick();
            let_work(&sim);
            sim.tick();
            assert!(!sim.is_busy());
        }
        let message = sim.stop().unwrap_err().to_string();
        assert!(message.contains("panicked"), "{message}");
    }

    #[test]
    fn a_write_that_fails_is_tried_again_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (store, saving, go_on) = slow(dir.path());
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        set_block(&mut sim, HERE, state("ice"));
        // Dropped, so that the write happens at once, and fails.
        player.move_to(DVec3::new(2000.0, 90.0, 0.0), 0.0);
        go_on.send(false).unwrap();
        tick_until(&mut sim, &mut player, |sim, player| {
            !sim.is_busy() && player.block(HERE).is_none()
        });
        saving.recv_timeout(LONG).unwrap();
        // Not in every tick, though.
        assert!(saving.try_recv().is_err());

        // Back before it could be written: the column in memory, not the one on disk.
        player.move_to(DVec3::new(0.5, 70.0, 0.5), 0.0);
        settle(&mut sim, &mut player);
        assert_eq!(player.block(HERE), Some(state("ice")));
        go_on.send(true).unwrap();
        // All is on the disk in the end.
        sim.stop().unwrap();
        let loaded = open(dir.path())
            .load_column(HERE.column())
            .unwrap()
            .unwrap();
        assert_eq!(loaded.get(HERE), state("ice"));
    }

    /// [`open`], on a disk that fails when told to.
    fn faulty(dir: &Path) -> (RedbStore, Faults) {
        let faults = Faults::default();
        let store = testing::open_unflushed(dir, &content(), &faults).unwrap();
        (store, faults)
    }

    /// Saves everything, and waits until the disk has answered.
    fn save_now(sim: &mut Sim, player: &mut Player) {
        save_next_tick(sim);
        sim.tick();
        tick_until(sim, player, |sim, _| !sim.is_busy());
    }

    fn unsaved(sim: &mut Sim) -> usize {
        sim.world_mut().resource::<Chunks>().unsaved.columns.len()
    }

    #[test]
    fn a_disk_that_fails_for_a_while_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (store, faults) = faulty(dir.path());
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        set_block(&mut sim, HERE, state("ice"));
        faults.fail_writes(true);
        for _ in 0..3 {
            save_now(&mut sim, &mut player);
            assert_eq!(unsaved(&mut sim), 1);
        }
        faults.fail_writes(false);
        save_now(&mut sim, &mut player);
        assert_eq!(unsaved(&mut sim), 0);
        set_block(&mut sim, THERE, state("clay"));
        sim.stop().unwrap();

        let mut store = open(dir.path());
        let mut block = |at: BlockPos| store.load_column(at.column()).unwrap().unwrap().get(at);
        assert_eq!(block(HERE), state("ice"));
        assert_eq!(block(THERE), state("clay"));
    }

    #[test]
    fn stopping_says_so_if_the_last_save_fails() {
        let dir = tempfile::tempdir().unwrap();
        let (store, faults) = faulty(dir.path());
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        set_block(&mut sim, HERE, state("ice"));
        faults.fail_writes(true);
        let message = sim.stop().unwrap_err().to_string();
        assert!(message.contains("made this write fail"), "{message}");
    }

    #[test]
    fn a_player_who_leaves_while_saving_fails_is_not_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let (store, faults) = faulty(dir.path());
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        let position = DVec3::new(6.5, 90.0, 7.5);
        faults.fail_writes(true);
        player.move_to(position, 0.5);
        player.transport.send(ClientMsg::Goodbye).unwrap();
        for _ in 0..2 {
            sim.tick();
        }
        tick_until(&mut sim, &mut player, |sim, _| !sim.is_busy());

        // Back at once, and the disk has nothing of them.
        let mut again = Player::join(&mut sim);
        settle(&mut sim, &mut again);
        assert_eq!(again.welcome.map(|w| (w.0, w.1)), Some((position, 0.5)));
        again.transport.send(ClientMsg::Goodbye).unwrap();
        for _ in 0..2 {
            sim.tick();
        }
        tick_until(&mut sim, &mut again, |sim, _| !sim.is_busy());
        faults.fail_writes(false);
        // The next save takes them along, though they are gone.
        save_now(&mut sim, &mut again);
        assert!(sim.world_mut().resource::<Storage>().left.is_empty());
        sim.stop().unwrap();
        let saved = open(dir.path()).load_player("tester").unwrap().unwrap();
        assert_eq!((saved.position, saved.yaw), (position, 0.5));
        assert!(saved.flying);
    }

    /// The real store, which cannot get at what it has while `broken`.
    struct Unreadable {
        store: RedbStore,
        broken: Arc<AtomicBool>,
        /// What was saved meanwhile.
        written: Arc<Mutex<(Vec<ColumnPos>, usize)>>,
    }

    impl WorldStore for Unreadable {
        fn load_meta(&mut self) -> Result<Option<WorldMeta>> {
            self.store.load_meta()
        }

        fn save_meta(&mut self, meta: &WorldMeta) -> Result<()> {
            self.store.save_meta(meta)
        }

        fn load_column(&mut self, pos: ColumnPos) -> Result<Option<Column>> {
            if self.broken.load(Ordering::SeqCst) {
                // What the server must not take for a column that it may replace.
                return Err(Error::SaveTooNew {
                    found: 2,
                    supported: 1,
                });
            }
            self.store.load_column(pos)
        }

        fn save_columns(&mut self, columns: &[Arc<Column>]) -> Result<()> {
            if self.broken.load(Ordering::SeqCst) {
                let written = &mut self.written.lock().unwrap().0;
                written.extend(columns.iter().map(|c| c.pos));
            }
            self.store.save_columns(columns)
        }

        fn saved_columns(&mut self) -> Result<Vec<ColumnPos>> {
            self.store.saved_columns()
        }

        fn load_player(&mut self, name: &str) -> Result<Option<PlayerData>> {
            if self.broken.load(Ordering::SeqCst) {
                return Err(Error::Storage("the disk does not answer".into()));
            }
            self.store.load_player(name)
        }

        fn save_player(&mut self, name: &str, player: &PlayerData) -> Result<()> {
            if self.broken.load(Ordering::SeqCst) {
                self.written.lock().unwrap().1 += 1;
            }
            self.store.save_player(name, player)
        }
    }

    #[test]
    fn what_cannot_be_read_now_is_waited_for_and_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let position = DVec3::new(6.5, 90.0, 7.5);
        let mut first = sim(TransportKind::Local, open(dir.path()));
        let mut player = Player::join(&mut first);
        settle(&mut first, &mut player);
        set_block(&mut first, HERE, state("planks"));
        player.move_to(position, 0.5);
        first.stop().unwrap();

        let broken = Arc::new(AtomicBool::new(true));
        let written = Arc::<Mutex<(Vec<ColumnPos>, usize)>>::default();
        let store = Unreadable {
            store: open(dir.path()),
            broken: Arc::clone(&broken),
            written: Arc::clone(&written),
        };
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        // Long enough for both to be asked for again, and again.
        for _ in 0..3 * READ_AGAIN_TICKS {
            sim.tick();
            player.read();
        }
        assert_eq!(player.welcome, None);
        save_now(&mut sim, &mut player);
        assert_eq!(*written.lock().unwrap(), (Vec::new(), 0));
        broken.store(false, Ordering::SeqCst);
        settle(&mut sim, &mut player);
        assert_eq!(player.welcome.map(|w| (w.0, w.1)), Some((position, 0.5)));
        assert_eq!(player.block(HERE), Some(state("planks")));

        // And a column while the player is there: the rest of the world goes on around it.
        let away = DVec3::new(2000.0, 90.0, 0.0);
        player.move_to(away, 0.0);
        tick_until(&mut sim, &mut player, |sim, player| {
            !sim.is_busy() && player.block(HERE).is_none()
        });
        broken.store(true, Ordering::SeqCst);
        player.move_to(position, 0.0);
        tick_until(&mut sim, &mut player, |sim, player| {
            !sim.is_busy() && player.block(THERE).is_some()
        });
        assert_eq!(player.block(HERE), None);
        let mut chunks = sim.world_mut().resource_mut::<Chunks>();
        assert!(chunks.set_block(HERE, state("clay")).is_none());
        save_now(&mut sim, &mut player);
        assert_eq!(written.lock().unwrap().0, []);
        broken.store(false, Ordering::SeqCst);
        tick_until(&mut sim, &mut player, |_, player| {
            player.block(HERE).is_some()
        });
        assert_eq!(player.block(HERE), Some(state("planks")));
        sim.stop().unwrap();
    }

    #[test]
    fn edited_sections_shrink_again_with_the_periodic_save() {
        let dir = tempfile::tempdir().unwrap();
        let mut sim = sim(TransportKind::Local, open(dir.path()));
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        let bytes = |sim: &mut Sim| {
            let chunks = sim.world_mut().resource::<Chunks>();
            let column = chunks.get(HERE.column()).unwrap();
            let sections = column.sections.iter();
            sections.map(|section| section.heap_bytes()).sum::<usize>()
        };
        let before = bytes(&mut sim);
        let was = player.block(HERE).unwrap();
        set_block(&mut sim, HERE, state("planks"));
        set_block(&mut sim, HERE, was);
        assert!(bytes(&mut sim) > before);
        save_next_tick(&mut sim);
        sim.tick();
        assert_eq!(bytes(&mut sim), before);
        sim.stop().unwrap();
    }

    #[test]
    fn a_column_that_cannot_be_read_is_made_again() {
        /// Has a column that it cannot read.
        struct Damaged {
            asked: Arc<Mutex<Vec<ColumnPos>>>,
        }

        impl WorldStore for Damaged {
            fn load_meta(&mut self) -> Result<Option<WorldMeta>> {
                Ok(None)
            }

            fn save_meta(&mut self, _: &WorldMeta) -> Result<()> {
                Ok(())
            }

            fn load_column(&mut self, pos: ColumnPos) -> Result<Option<Column>> {
                self.asked.lock().unwrap().push(pos);
                Err(Error::CorruptSave("on purpose".into()))
            }

            fn save_columns(&mut self, _: &[Arc<Column>]) -> Result<()> {
                Ok(())
            }

            fn saved_columns(&mut self) -> Result<Vec<ColumnPos>> {
                Ok(vec![HERE.column()])
            }
        }

        let asked = Arc::<Mutex<Vec<ColumnPos>>>::default();
        let store = Damaged {
            asked: Arc::clone(&asked),
        };
        let mut sim = sim(TransportKind::Local, store);
        let mut player = Player::join(&mut sim);
        settle(&mut sim, &mut player);
        assert_eq!(player.block(HERE), Some(BlockState::AIR));
        assert_eq!(*asked.lock().unwrap(), [HERE.column()]);
        sim.stop().unwrap();
    }
}
