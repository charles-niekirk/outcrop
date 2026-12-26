//! Light: jobs for whole columns, repairs in place for edits, and telling the clients.
//!
//! The light of a column depends on the blocks of the 3×3 columns around it and on nothing else.
//! So a column waits until its neighbours are there and then gets its light from a job. Edits
//! repair light within the tick, across borders, as long as all columns that they reach have
//! theirs. If one does not, the others are lit again by jobs as soon as that is possible, so that
//! in the end nothing depends on the order in which things happened.

use std::sync::Arc;

use bevy_ecs::prelude::*;
use crossbeam_channel::{Receiver, Sender, unbounded};
use outcrop_content::Content;
use outcrop_jobs::{JobCounts, JobId, JobKind, JobPool};
use outcrop_protocol::ServerMsg;
use outcrop_types::{BlockPos, ColumnPos, SECTIONS_PER_COLUMN, SectionPos};
use outcrop_world::{
    Column, ColumnStage, Light, LightSection, LightUpdater, LightWorld, light_column,
};
use rustc_hash::FxHashMap;

use crate::chunks::{BlockChange, Chunks};
use crate::session::Client;
use crate::transport::CAPACITY;
use crate::view::View;

/// No light is sent while a client has this many unread messages. The rest of the channel is for
/// messages that cannot wait.
const UNREAD_LIGHT: usize = CAPACITY / 2;

#[derive(Resource)]
pub(crate) struct Lighting {
    content: Arc<Content>,
    jobs: Arc<JobPool>,
    kind: JobKind,
    /// Counts requests, so that an answer to an old one is recognised.
    requests: u64,
    /// Unbounded so that no worker waits, but never holds more than one answer per request.
    answers: (Sender<Answer>, Receiver<Answer>),
    /// Columns that have no light yet, or whose light may be wrong. With the job that works on
    /// it, unless a neighbour is missing.
    waiting: FxHashMap<ColumnPos, Option<Job>>,
    /// Those that might have all neighbours now. Empty between ticks, like the next two.
    ready: Vec<ColumnPos>,
    /// Sections whose light is not what it was, each once.
    changed: Vec<SectionPos>,
    updater: LightUpdater,
}

#[derive(Clone, Copy, Debug)]
struct Job {
    id: JobId,
    request: u64,
}

type ColumnLight = [Arc<LightSection>; SECTIONS_PER_COLUMN];

/// Sent exactly once per request: `light` stays `None` if the job is cancelled or panics.
struct Answer {
    pos: ColumnPos,
    request: u64,
    light: Option<ColumnLight>,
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

/// Only columns with light. Those without get theirs from a job.
impl LightWorld for Chunks {
    fn column(&self, pos: ColumnPos) -> Option<&Column> {
        self.get(pos)
            .map(|column| &**column)
            .filter(|column| column.stage == ColumnStage::Lit)
    }

    fn column_mut(&mut self, pos: ColumnPos) -> Option<&mut Column> {
        self.get_mut(pos).map(Arc::make_mut)
    }
}

impl Lighting {
    pub fn new(jobs: Arc<JobPool>, content: Arc<Content>) -> Self {
        Self {
            content,
            // Leaves one worker free for others.
            kind: jobs.kind("light", jobs.threads().saturating_sub(1)),
            jobs,
            requests: 0,
            answers: unbounded(),
            waiting: FxHashMap::default(),
            ready: Vec::new(),
            changed: Vec::new(),
            updater: LightUpdater::default(),
        }
    }

    /// Whether light is being made, or answers wait to be taken in.
    pub fn is_busy(&self) -> bool {
        self.jobs.counts(self.kind) != JobCounts::default()
    }

    /// How many columns are getting light.
    pub fn count(&self) -> usize {
        self.waiting.values().flatten().count()
    }

    /// The column needs light from a job. One that is at work already has seen old blocks.
    fn request(&mut self, pos: ColumnPos) {
        if let Some(Some(job)) = self.waiting.insert(pos, None) {
            self.jobs.cancel(job.id);
        }
        self.ready.push(pos);
    }

    fn change(&mut self, chunks: &mut Chunks, BlockChange { pos, old, new }: BlockChange) {
        let blocks = &self.content.blocks;
        if let Some(column) = chunks.get_mut(pos.column()) {
            let blocks_sky = |state| blocks.props(state).light_filter > 0;
            Arc::make_mut(column).update_height(pos, blocks_sky);
        }
        let of = |state| {
            let props = blocks.props(state);
            (props.light_filter, props.light_emission)
        };
        if of(old) == of(new) {
            return;
        }
        self.updater.block_changed(chunks, blocks, pos, old, new);
        let settled = reached(pos).all(|pos| {
            LightWorld::column(chunks, pos).is_some() && !self.waiting.contains_key(&pos)
        });
        if !settled {
            for pos in reached(pos).filter(|&pos| chunks.get(pos).is_some()) {
                self.request(pos);
            }
        }
    }

    /// Takes in what a job has made.
    fn finish(&mut self, chunks: &mut Chunks, answer: Answer) {
        let Answer {
            pos,
            request,
            light,
        } = answer;
        let current = self.waiting.get(&pos).copied().flatten();
        if current.is_none_or(|job| job.request != request) {
            return;
        }
        self.waiting.remove(&pos);
        let Some(light) = light else {
            tracing::error!(?pos, "a column could not be lit");
            return;
        };
        let Some(column) = chunks.get_mut(pos) else {
            return;
        };
        if column.stage < ColumnStage::Lit {
            // Nobody else has the column yet, unless a job of a neighbour does.
            let column = Arc::make_mut(column);
            column.light = light;
            column.stage = ColumnStage::Lit;
            return;
        }
        for (i, light) in light.into_iter().enumerate() {
            if column.light[i] != light {
                Arc::make_mut(column).light[i] = light;
                self.changed.push(pos.section(i));
            }
        }
    }

    /// Starts a job if the column waits for one and all its neighbours are there.
    fn start(&mut self, chunks: &Chunks, pos: ColumnPos) {
        if !matches!(self.waiting.get(&pos), Some(None)) {
            return;
        }
        let Some(around) = around(chunks, pos) else {
            return;
        };
        self.requests += 1;
        let request = self.requests;
        let mut reply = Reply {
            answer: Some(Answer {
                pos,
                request,
                light: None,
            }),
            sender: self.answers.0.clone(),
        };
        let content = Arc::clone(&self.content);
        let id = self.jobs.spawn(self.kind, chunks.rank(pos), move |token| {
            if !token.is_cancelled() {
                let light = light_column(&around.each_ref().map(|c| &**c), &content.blocks);
                if let Some(answer) = &mut reply.answer {
                    answer.light = Some(light);
                }
            }
            // Before the answer, so that the server need not copy columns to change them.
            drop(around);
        });
        self.waiting.insert(pos, Some(Job { id, request }));
    }
}

impl Drop for Lighting {
    /// The pool goes on without this server, so it must not keep its jobs.
    fn drop(&mut self) {
        for job in self.waiting.values().flatten() {
            self.jobs.cancel(job.id);
        }
    }
}

/// The columns whose light a block can change, or that its light has to be repaired with.
fn reached(pos: BlockPos) -> impl Iterator<Item = ColumnPos> {
    let reach = i32::from(Light::MAX);
    let low = BlockPos::new(pos.x - reach, pos.y, pos.z - reach).column();
    let high = BlockPos::new(pos.x + reach, pos.y, pos.z + reach).column();
    (low.z..=high.z).flat_map(move |z| (low.x..=high.x).map(move |x| ColumnPos::new(x, z)))
}

/// A column and the 8 around it in `z`, `x` order, or `None` while one of them is missing. Air
/// stands in for a column that could not be generated: it will not come any more.
fn around(chunks: &Chunks, pos: ColumnPos) -> Option<[Arc<Column>; 9]> {
    let find = |i: i32| {
        let pos = pos.offset(i % 3 - 1, i / 3 - 1);
        match chunks.get(pos) {
            Some(column) => (column.stage >= ColumnStage::Features).then(|| Arc::clone(column)),
            None => (chunks.has_failed(pos)).then(|| Arc::new(Column::empty(pos))),
        }
    };
    let columns: Vec<_> = (0..9).map_while(find).collect();
    columns.try_into().ok()
}

/// Brings heights and light up to date with everything that happened in this tick.
pub(crate) fn update(mut chunks: ResMut<Chunks>, mut lighting: ResMut<Lighting>) {
    let (chunks, lighting) = (&mut *chunks, &mut *lighting);
    lighting.changed.clear();
    for pos in chunks.left.drain(..) {
        if let Some(Some(job)) = lighting.waiting.remove(&pos) {
            lighting.jobs.cancel(job.id);
        }
    }
    // Before the answers: those that have not seen these changes no longer count.
    let mut changes = std::mem::take(&mut chunks.changes);
    for change in changes.drain(..) {
        lighting.change(chunks, change);
    }
    chunks.changes = changes;
    while let Ok(answer) = lighting.answers.1.try_recv() {
        lighting.finish(chunks, answer);
    }

    let mut arrived = std::mem::take(&mut chunks.arrived);
    for pos in arrived.drain(..) {
        if chunks.get(pos).is_some_and(|c| c.stage < ColumnStage::Lit) {
            lighting.request(pos);
        }
        // It may be the last that one of them was waiting for.
        let around = (0..9).map(|i| pos.offset(i % 3 - 1, i / 3 - 1));
        lighting.ready.extend(around);
    }
    chunks.arrived = arrived;
    let mut ready = std::mem::take(&mut lighting.ready);
    for pos in ready.drain(..) {
        lighting.start(chunks, pos);
    }
    lighting.ready = ready;

    lighting.updater.take_changed(&mut lighting.changed);
    let order = |pos: &SectionPos| (pos.x, pos.z, pos.y);
    lighting.changed.sort_unstable_by_key(order);
    lighting.changed.dedup();
}

/// Sends light that has changed to those who have the column, each section at most once per tick.
/// What does not fit is sent later, as it is by then.
pub(crate) fn send(
    chunks: Res<Chunks>,
    lighting: Res<Lighting>,
    mut players: Query<(&mut Client, &mut View)>,
) {
    for (mut client, mut view) in &mut players {
        let mut stale = std::mem::take(&mut view.stale_light);
        if !lighting.changed.is_empty() {
            stale.extend_from_slice(&lighting.changed);
            stale.sort_unstable_by_key(|pos| (pos.x, pos.z, pos.y));
            stale.dedup();
        }
        stale.retain(|&section| {
            // A column that the client does not have comes with its light.
            let column = chunks.get(section.column()).filter(|c| view.has(c.pos));
            let (Some(column), Some(i)) = (column, section.index_in_column()) else {
                return false;
            };
            let light = Arc::clone(&column.light[i]);
            client.unread() >= UNREAD_LIGHT
                || client
                    .send(ServerMsg::LightChanged { section, light })
                    .is_err()
        });
        view.stale_light = stale;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use outcrop_protocol::{
        ClientMsg, ClientTransport, ColumnGenerator, MoveInput, PROTOCOL_VERSION,
    };
    use outcrop_types::{BlockState, Error};
    use outcrop_world::Section;

    use crate::{ServerConfig, Sim, TransportKind};

    fn content() -> Arc<Content> {
        static CONTENT: OnceLock<Arc<Content>> = OnceLock::new();
        let load = || {
            let here = Path::new(env!("CARGO_MANIFEST_DIR"));
            let lamps = here.join("../outcrop-world/tests/pack");
            Content::load(&[here.join("../../assets/base"), lamps]).unwrap()
        };
        Arc::clone(CONTENT.get_or_init(load))
    }

    fn state(name: &str) -> BlockState {
        content().blocks.state(name).unwrap()
    }

    /// The highest layer of rock.
    const ROCK: i32 = 63;

    /// Flat rock with a tunnel through every column, along x or along z, and lamps in some.
    struct Tunnels;

    impl ColumnGenerator for Tunnels {
        fn generate(&self, pos: ColumnPos) -> Column {
            let mut column = Column::empty(pos);
            let rock = Arc::new(Section::uniform(state("stone")));
            column.sections[..6].fill(rock);
            let origin = pos.section(0).origin();
            for along in 0..32 {
                let (x, z) = if (pos.x + pos.z) % 2 == 0 {
                    (along, 7)
                } else {
                    (7, along)
                };
                for y in 50..53 {
                    column.set(
                        BlockPos::new(origin.x + x, y, origin.z + z),
                        BlockState::AIR,
                    );
                }
            }
            if pos.x % 2 == 0 {
                column.set(
                    BlockPos::new(origin.x + 7, 50, origin.z + 7),
                    state("lantern"),
                );
            }
            column.recompute_heights(|state| !state.is_air());
            column.stage = ColumnStage::Features;
            column
        }

        fn spawn_point(&self) -> BlockPos {
            BlockPos::new(0, ROCK + 1, 0)
        }

        fn version(&self) -> u32 {
            1
        }
    }

    struct Player {
        transport: Box<dyn ClientTransport>,
        columns: HashMap<ColumnPos, Arc<Column>>,
        /// Sections whose light came, in order.
        light: Vec<SectionPos>,
    }

    impl Player {
        fn join(sim: &mut Sim, view_distance: u8) -> Self {
            let mut transport = sim.connect();
            let hello = ClientMsg::Hello {
                protocol: PROTOCOL_VERSION,
                name: "tester".into(),
                view_distance,
            };
            transport.send(hello).unwrap();
            Self {
                transport,
                columns: HashMap::new(),
                light: vec![],
            }
        }

        fn walk_to(&mut self, x: f64) {
            let input = MoveInput {
                seq: 1,
                position: glam::DVec3::new(x, 64.0, 0.0),
                velocity: glam::Vec3::ZERO,
                yaw: 0.0,
                pitch: 0.0,
                on_ground: true,
                sneaking: false,
                flying: false,
            };
            self.transport.send(ClientMsg::Move(input)).unwrap();
        }

        /// Does what a client does. Blocks are not sent yet, so only light is right.
        fn read(&mut self) {
            loop {
                match self.transport.try_recv() {
                    Ok(None) => return,
                    Ok(Some(ServerMsg::ColumnLoaded(column))) => {
                        self.columns.insert(column.pos, column);
                    }
                    Ok(Some(ServerMsg::ColumnUnloaded(pos))) => {
                        self.columns.remove(&pos).unwrap();
                    }
                    Ok(Some(ServerMsg::LightChanged { section, light })) => {
                        let column = self.columns.get_mut(&section.column()).unwrap();
                        let i = section.index_in_column().unwrap();
                        Arc::make_mut(column).light[i] = light;
                        self.light.push(section);
                    }
                    Ok(Some(_)) => {}
                    Err(Error::Disconnected) => panic!("dismissed"),
                    Err(error) => panic!("{error}"),
                }
            }
        }
    }

    fn sim(transport: TransportKind, workers: usize) -> Sim {
        sim_with(transport, Arc::new(JobPool::new(workers).unwrap()))
    }

    fn sim_with(transport: TransportKind, jobs: Arc<JobPool>) -> Sim {
        let mut config = ServerConfig::new(1, content(), Arc::new(Tunnels), jobs);
        config.transport = transport;
        Sim::new(config).unwrap()
    }

    fn settle(sim: &mut Sim, player: &mut Player) {
        let start = Instant::now();
        loop {
            let before = (player.columns.len(), player.light.len());
            sim.tick();
            player.read();
            if sim.columns().1 == 0 && before == (player.columns.len(), player.light.len()) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "does not settle");
            std::thread::yield_now();
        }
    }

    fn set(sim: &mut Sim, pos: BlockPos, name: &str) -> Option<BlockState> {
        let mut chunks = sim.world_mut().resource_mut::<Chunks>();
        chunks.set_block(pos, state(name))
    }

    /// Everything the server and the client have is as if it had been lit just now, and heights
    /// as if they had been searched just now.
    fn check(sim: &mut Sim, player: &Player, columns: usize) {
        assert_eq!(player.columns.len(), columns);
        let chunks = sim.world_mut().resource::<Chunks>();
        for (&pos, seen) in &player.columns {
            let around = around(chunks, pos).unwrap();
            let light = light_column(&around.each_ref().map(|c| &**c), &content().blocks);
            let column = chunks.get(pos).unwrap();
            assert!(column.light == light, "the server is wrong at {pos:?}");
            assert!(seen.light == light, "the client is wrong at {pos:?}");
            let mut fresh = Column::clone(column);
            fresh.recompute_heights(|state| content().blocks.props(state).light_filter > 0);
            assert!(**column == fresh, "heights at {pos:?}");
        }
    }

    #[test]
    fn an_edit_reaches_the_client_once_per_section_in_the_same_tick() {
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let mut sim = sim(transport, 3);
            let mut player = Player::join(&mut sim, 2);
            settle(&mut sim, &mut player);
            assert!(player.light.is_empty());
            check(&mut sim, &player, 13);

            // A shaft into the tunnel, a way on into the next column's, a lamp on the border and a
            // roof over some of it: all in one tick.
            for x in 32..39 {
                set(&mut sim, BlockPos::new(x, 50, 7), "air");
            }
            for y in 53..=ROCK {
                assert_eq!(
                    set(&mut sim, BlockPos::new(31, y, 7), "air"),
                    Some(state("stone"))
                );
            }
            set(&mut sim, BlockPos::new(31, 50, 7), "lantern");
            set(&mut sim, BlockPos::new(30, 200, 7), "stone");
            sim.tick();
            player.read();
            let mut sections = player.light.clone();
            assert!(sections.iter().any(|pos| pos.x == 0) && sections.iter().any(|pos| pos.x == 1));
            sections.dedup();
            assert_eq!(sections.len(), player.light.len());
            check(&mut sim, &player, 13);

            // What does not matter for light costs no message.
            let count = player.light.len();
            assert_eq!(
                set(&mut sim, BlockPos::new(9, 10, 9), "dirt"),
                Some(state("stone"))
            );
            assert_eq!(set(&mut sim, BlockPos::new(9, 1000, 9), "dirt"), None);
            assert_eq!(set(&mut sim, BlockPos::new(9000, 10, 9), "dirt"), None);
            sim.tick();
            player.read();
            assert_eq!(player.light.len(), count);
        }
    }

    /// Blocks change at every stage of loading, while the player walks and jobs come and go. In
    /// the end nothing of that shows.
    #[test]
    fn edits_while_columns_come_and_go_leave_no_trace_in_the_light() {
        for (transport, workers) in [
            (TransportKind::Local, 1),
            (TransportKind::Local, 4),
            (TransportKind::Serialized, 4),
        ] {
            let mut sim = sim(transport, workers);
            let mut player = Player::join(&mut sim, 3);
            // A fixed sequence of random numbers (xorshift).
            let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
            let mut random = |end: i32| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                ((seed >> 16) % end as u64) as i32
            };
            let names = ["air", "air", "stone", "lantern", "glass", "ember"];
            let mut edits = 0;
            for tick in 0..60 {
                let x = 6 * tick;
                player.walk_to(f64::from(x));
                for _ in 0..4 {
                    let pos =
                        BlockPos::new(x + random(200) - 100, 45 + random(22), random(200) - 100);
                    edits += u32::from(set(&mut sim, pos, names[random(6) as usize]).is_some());
                }
                sim.tick();
                player.read();
                std::thread::sleep(Duration::from_micros(300));
            }
            assert!(edits > 50, "only {edits} edits");
            settle(&mut sim, &mut player);
            let columns = player.columns.len();
            assert!(columns >= 29);
            check(&mut sim, &player, columns);
        }
    }

    /// Jobs that wait with old blocks when the edits come, for columns without light and, in the
    /// second round, for one that has some.
    #[test]
    fn a_job_that_has_seen_old_blocks_does_not_count() {
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let jobs = Arc::new(JobPool::new(1).unwrap());
            let mut sim = sim_with(transport, Arc::clone(&jobs));
            let mut player = Player::join(&mut sim, 2);
            sim.tick();
            let start = Instant::now();
            while sim.is_busy() {
                assert!(start.elapsed() < Duration::from_secs(30));
                std::thread::yield_now();
            }
            // All columns are made. The only worker is held up, so that light has to wait.
            let hold = || {
                let (open, gate) = crossbeam_channel::bounded::<()>(0);
                let (sender, running) = crossbeam_channel::bounded(1);
                jobs.spawn(jobs.kind("gate", 1), i64::MIN, move |_| {
                    sender.send(()).unwrap();
                    let _ = gate.recv();
                });
                running.recv().unwrap();
                open
            };
            let gate = hold();
            sim.tick();
            assert_eq!(sim.world_mut().resource::<Lighting>().count(), 13);
            for y in 53..=ROCK {
                set(&mut sim, BlockPos::new(20, y, 7), "air");
            }
            set(&mut sim, BlockPos::new(20, 50, 7), "lantern");
            sim.tick();
            drop(gate);
            settle(&mut sim, &mut player);
            check(&mut sim, &player, 13);

            // One column has to be lit again, and changes twice before that happens.
            let gate = hold();
            let column = ColumnPos::new(0, 0);
            let mut lighting = sim.world_mut().resource_mut::<Lighting>();
            lighting.request(column);
            sim.tick();
            set(&mut sim, BlockPos::new(20, 50, 7), "air");
            sim.tick();
            set(&mut sim, BlockPos::new(31, 51, 7), "ember");
            sim.tick();
            assert!(sim.world_mut().resource::<Lighting>().count() > 0);
            drop(gate);
            settle(&mut sim, &mut player);
            check(&mut sim, &player, 13);
        }
    }

    /// Light that does not fit in the channel is sent later, and only as it is then.
    #[test]
    fn a_client_that_does_not_read_gets_the_latest_light_in_the_end() {
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let mut sim = sim(transport, 3);
            let mut player = Player::join(&mut sim, 2);
            settle(&mut sim, &mut player);
            for i in 0..1200 {
                let name = if i % 2 == 0 { "lantern" } else { "air" };
                set(&mut sim, BlockPos::new(i / 2 % 16, 64, 3), name);
                sim.tick();
            }
            set(&mut sim, BlockPos::new(3, 64, 3), "ember");
            sim.tick();
            assert!(player.light.is_empty());
            player.read();
            assert!(player.light.len() <= CAPACITY);
            settle(&mut sim, &mut player);
            check(&mut sim, &player, 13);
        }
    }
}
