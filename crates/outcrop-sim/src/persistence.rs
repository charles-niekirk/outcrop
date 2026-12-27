//! The world's metadata, what is not on disk yet, and the I/O thread that alone touches the
//! [`WorldStore`].
//!
//! Columns are saved if their blocks were changed, and only then: the others come out of the
//! generator again. Changed light does not count, as light is not saved. Every [`SAVE_TICKS`],
//! when a column is dropped and when the server stops, snapshots go to the I/O thread, which
//! writes them while the world goes on. [`Unsaved`] keeps track of what the disk has.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;

use bevy_ecs::prelude::*;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use outcrop_protocol::{PlayerData, WorldMeta, WorldStore};
use outcrop_types::{ColumnPos, Error, Result, TICKS_PER_SECOND};
use outcrop_world::Column;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::chunks::{Chunks, Read};
use crate::session::{Leaving, Player, Pose};

/// How often changes are written while the server runs: every 30 seconds.
const SAVE_TICKS: u32 = 30 * TICKS_PER_SECOND;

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

    pub fn has_left(&self) -> bool {
        !self.leaving.is_empty()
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
    SaveMeta(WorldMeta),
    SavePlayer(String, PlayerData),
    SaveColumns(Vec<Arc<Column>>),
    /// Boxed, as it has a column in it.
    LoadColumn(Box<Read>),
    LoadPlayer(Entity, String),
}

/// What the I/O thread has to say, apart from columns, which go to [`Chunks`] directly.
enum Answer {
    Written(Vec<Arc<Column>>, bool),
    Player(Entity, Option<PlayerData>),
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

    /// Whether the thread is at work, or answers wait to be taken in.
    pub fn is_busy(&self) -> bool {
        let busy = |io: &Io| io.open.load(Ordering::Acquire) > 0;
        self.io.as_ref().is_some_and(busy)
    }

    pub fn save_meta(&self, meta: &WorldMeta) {
        self.send(Request::SaveMeta(meta.clone()));
    }

    fn save_player(&self, name: &str, pose: &Pose) {
        let data = PlayerData::new(pose.position, pose.yaw, pose.pitch);
        self.send(Request::SavePlayer(name.to_owned(), data));
    }

    /// Asks for what was saved of a player. The answer comes in a later tick.
    pub fn load_player(&mut self, entity: Entity, name: &str) {
        self.wanted.push((entity, name.to_owned()));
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
        players: impl IntoIterator<Item = (&'a Player, &'a Pose)>,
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
        self.save_meta(meta);
        for (player, pose) in players {
            self.save_player(&player.name, pose);
        }
        self.save_columns(chunks, due);
    }

    fn save_columns(&self, chunks: &mut Chunks, due: Due) {
        let batch = chunks.batch(due);
        if !batch.is_empty() {
            self.send(Request::SaveColumns(batch));
        }
    }

    /// Waits until everything is written. Returns the first error of the whole session.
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

/// The I/O thread. Goes on after an error, since later requests may still work, and reports the
/// first failed write at the end.
fn serve(
    store: &mut dyn WorldStore,
    requests: &Receiver<Request>,
    answers: &Sender<Answer>,
    open: &AtomicUsize,
    closing: &AtomicBool,
) -> Result<()> {
    let mut result = Ok(());
    for request in requests {
        let written = match request {
            Request::SaveMeta(meta) => store.save_meta(&meta),
            Request::SavePlayer(name, data) => store.save_player(&name, &data),
            Request::SaveColumns(batch) => {
                let written = store.save_columns(&batch);
                // The server may be gone already.
                let _ = answers.send(Answer::Written(batch, written.is_ok()));
                written
            }
            Request::LoadColumn(read) => {
                if !closing.load(Ordering::Acquire) {
                    let pos = read.pos;
                    let column = store.load_column(pos).unwrap_or_else(|error| {
                        tracing::error!(?pos, "a column cannot be read: {error}");
                        None
                    });
                    read.answer(column);
                }
                Ok(())
            }
            Request::LoadPlayer(entity, name) => {
                let player = store.load_player(&name).unwrap_or_else(|error| {
                    tracing::error!(name, "a player cannot be read: {error}");
                    None
                });
                let _ = answers.send(Answer::Player(entity, player));
                Ok(())
            }
        };
        if let Err(error) = written {
            tracing::error!("saving failed: {error}");
            result = result.and(Err(error));
        }
        // Only now, so that whoever sees nothing open finds all answers.
        open.fetch_sub(1, Ordering::AcqRel);
    }
    result
}

/// Takes in what the I/O thread has done. Runs first in a tick.
pub(crate) fn receive(mut storage: ResMut<Storage>, mut chunks: ResMut<Chunks>) {
    let storage = &mut *storage;
    let Some(io) = &storage.io else { return };
    for answer in io.answers.try_iter() {
        match answer {
            Answer::Written(batch, ok) => chunks.unsaved.written(&batch, ok),
            Answer::Player(entity, player) => {
                storage.players.insert(entity, player);
            }
        }
    }
}

/// Saves what is due, sees players off, and hands the reads of this tick to the I/O thread. Runs
/// last in a tick, when everything that changes the world has run.
pub(crate) fn save(
    mut commands: Commands,
    mut storage: ResMut<Storage>,
    mut chunks: ResMut<Chunks>,
    info: Res<WorldInfo>,
    players: Query<(Entity, &Player, &Pose, Has<Leaving>)>,
) {
    for (entity, player, pose, leaving) in &players {
        if leaving {
            storage.save_player(&player.name, pose);
            commands.entity(entity).despawn();
        }
    }
    storage.ticks += 1;
    if storage.ticks >= SAVE_TICKS {
        let players = players.iter().filter(|(.., leaving)| !leaving);
        let players = players.map(|(_, player, pose, _)| (player, pose));
        storage.save_all(Due::Changed, &info.0, players, &mut chunks);
    } else if !storage.keeps() {
        chunks.unsaved.forget();
    } else if chunks.unsaved.has_left() {
        storage.save_columns(&mut chunks, Due::Left);
    }
    for read in chunks.reads() {
        storage.send(Request::LoadColumn(Box::new(read)));
    }
    let mut wanted = std::mem::take(&mut storage.wanted);
    for (entity, name) in wanted.drain(..) {
        storage.send(Request::LoadPlayer(entity, name));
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
    use std::sync::{Mutex, OnceLock, mpsc};
    use std::time::{Duration, Instant};

    use glam::{DVec3, Vec3};
    use outcrop_content::Content;
    use outcrop_jobs::JobPool;
    use outcrop_protocol::{
        ClientMsg, ClientTransport, ColumnGenerator, MoveInput, PROTOCOL_VERSION, ServerMsg,
    };
    use outcrop_save::RedbStore;
    use outcrop_types::{BlockPos, BlockState, WorldTime};
    use outcrop_world::{ColumnStage, Section};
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

    fn open(dir: &Path) -> RedbStore {
        RedbStore::open(dir, &content()).unwrap()
    }

    struct Player {
        transport: Box<dyn ClientTransport>,
        /// Where the server put the player, and the time it said.
        welcome: Option<(DVec3, f32, WorldTime)>,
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
                    ServerMsg::ColumnLoaded(column) => {
                        self.columns.insert((column.pos.x, column.pos.z), column);
                    }
                    ServerMsg::ColumnUnloaded(pos) => {
                        self.columns.remove(&(pos.x, pos.z));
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
            assert_eq!(player.welcome, Some((spawn, 0.0, WorldTime(0))));
            set_block(&mut first, HERE, state("planks"));
            set_block(&mut first, THERE, state("log[axis=x]"));
            first.world_mut().resource_mut::<WorldInfo>().0.time = WorldTime(12_345);
            // The last move and the goodbye are still on their way when the server stops.
            let position = DVec3::new(9.25, 90.0, -3.5);
            player.move_to(position, 1.5);
            player.transport.send(ClientMsg::Goodbye).unwrap();
            drop(player);
            first.stop().unwrap();

            let mut second = sim(transport, open(dir.path()));
            let mut player = Player::join(&mut second);
            settle(&mut second, &mut player);
            assert_eq!(player.welcome, Some((position, 1.5, WorldTime(12_345))));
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
        set_block(&mut sim, HERE, state("sand"));
        save_next_tick(&mut sim);
        sim.tick();
        let batch = saving.recv_timeout(LONG).unwrap();
        assert_eq!(batch.len(), 1);

        // The I/O thread is in the middle of writing, and the world goes on.
        set_block(&mut sim, HERE, state("gravel"));
        for _ in 0..3 {
            sim.tick();
        }
        // The snapshot is as it was.
        assert_eq!(batch[0].get(HERE), state("sand"));
        go_on.send(true).unwrap();
        tick_until(&mut sim, &mut player, |sim, _| !sim.is_busy());
        save_next_tick(&mut sim);
        sim.tick();
        let batch = saving.recv_timeout(LONG).unwrap();
        assert_eq!(batch[0].get(HERE), state("gravel"));
        go_on.send(true).unwrap();
        tick_until(&mut sim, &mut player, |sim, _| !sim.is_busy());

        // Nothing is left to write.
        save_next_tick(&mut sim);
        sim.tick();
        sim.stop().unwrap();
        assert!(saving.try_recv().is_err());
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
        assert_eq!(
            sim.stop().unwrap_err().to_string(),
            "storage error: the disk is full"
        );
        let loaded = open(dir.path())
            .load_column(HERE.column())
            .unwrap()
            .unwrap();
        assert_eq!(loaded.get(HERE), state("ice"));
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
