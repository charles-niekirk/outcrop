//! A client that keeps track of what it was told, and terrain that costs nothing to make.

#![allow(dead_code, reason = "each test binary uses a part of this")]

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use glam::{DVec3, Vec3};
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{
    ClientMsg, ClientTransport, ColumnGenerator, InventoryAction, MoveInput, PROTOCOL_VERSION,
    ServerMsg, Slot,
};
use outcrop_sim::{ServerConfig, Sim, TransportKind};
use outcrop_types::{BlockPos, BlockState, ColumnPos, Error, ItemId, ItemStack};
use outcrop_world::{Column, ColumnStage, light_column};

pub const BOTH: [TransportKind; 2] = [TransportKind::Local, TransportKind::Serialized];

/// Turns a hang into a failure. Never decides whether a test passes otherwise.
pub const LONG: Duration = Duration::from_secs(30);

pub fn content() -> Arc<Content> {
    static CONTENT: OnceLock<Arc<Content>> = OnceLock::new();
    let load = || {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Content::load(&[pack]).unwrap()
    };
    Arc::clone(CONTENT.get_or_init(load))
}

/// One block per column, whose place and state depend on the position.
pub struct Markers;

impl Markers {
    pub fn column(pos: ColumnPos) -> Column {
        let mut column = Column::empty(pos);
        let origin = pos.section(5).origin();
        let state = (pos.x * 31 + pos.z).rem_euclid(1000) + 1;
        column.set(origin, BlockState(state as u16));
        column.stage = ColumnStage::Features;
        column
    }
}

impl ColumnGenerator for Markers {
    fn generate(&self, pos: ColumnPos) -> Column {
        Self::column(pos)
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(-40, 70, 8)
    }

    fn version(&self) -> u32 {
        7
    }
}

/// [`Markers`] that finishes no column until the gate opens.
pub struct Gated {
    started: Mutex<Sender<ColumnPos>>,
    open: Arc<(Mutex<bool>, Condvar)>,
}

/// Opens when dropped, so that a failing test does not hang.
pub struct Gate {
    /// The columns in the order the workers began them.
    pub started: Receiver<ColumnPos>,
    open: Arc<(Mutex<bool>, Condvar)>,
}

impl Gated {
    pub fn new() -> (Self, Gate) {
        let (sender, started) = channel();
        let open = Arc::<(Mutex<bool>, Condvar)>::default();
        let generator = Self {
            started: Mutex::new(sender),
            open: Arc::clone(&open),
        };
        (generator, Gate { started, open })
    }
}

impl Gate {
    pub fn open(&self) {
        *self.open.0.lock().unwrap() = true;
        self.open.1.notify_all();
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.open();
    }
}

impl ColumnGenerator for Gated {
    fn generate(&self, pos: ColumnPos) -> Column {
        let _ = self.started.lock().unwrap().send(pos);
        let (open, changed) = &*self.open;
        let open = open.lock().unwrap();
        drop(changed.wait_while(open, |open| !*open).unwrap());
        Markers.generate(pos)
    }

    fn spawn_point(&self) -> BlockPos {
        Markers.spawn_point()
    }

    fn version(&self) -> u32 {
        1
    }
}

/// The highest block of the floor of [`Flat`].
pub const FLOOR: i32 = 63;

/// Stone, two blocks thick.
pub struct Flat;

impl ColumnGenerator for Flat {
    fn generate(&self, pos: ColumnPos) -> Column {
        let stone = content().blocks.state("stone").unwrap();
        let mut column = Column::empty(pos);
        let origin = pos.section(0).origin();
        for i in 0..32 * 32 {
            for y in FLOOR - 1..=FLOOR {
                column.set(
                    BlockPos::new(origin.x + i % 32, y, origin.z + i / 32),
                    stone,
                );
            }
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(8, FLOOR + 1, 8)
    }

    fn version(&self) -> u32 {
        1
    }
}

pub fn config(generator: impl ColumnGenerator + 'static, transport: TransportKind) -> ServerConfig {
    let jobs = Arc::new(JobPool::new(3).unwrap());
    let mut config = ServerConfig::new(1, content(), Arc::new(generator), jobs);
    config.transport = transport;
    config
}

pub fn sim(transport: TransportKind) -> Sim {
    Sim::new(config(Markers, transport)).unwrap()
}

pub struct TestClient {
    /// No two are the same.
    pub name: String,
    pub transport: Box<dyn ClientTransport>,
    /// What the client would show.
    pub columns: HashMap<ColumnPos, Arc<Column>>,
    /// Columns in the order they came.
    pub loaded: Vec<ColumnPos>,
    pub unloaded: Vec<ColumnPos>,
    pub other: Vec<ServerMsg>,
    /// What came about items, as most tests are about something else.
    pub items: Vec<ServerMsg>,
    /// What [`Self::send`] has put into the hand.
    holds: Option<ItemId>,
    pub gone: bool,
    /// Whether the welcome has arrived.
    welcomed: bool,
    seq: u32,
}

impl TestClient {
    pub fn new(transport: Box<dyn ClientTransport>) -> Self {
        static CLIENTS: AtomicU32 = AtomicU32::new(0);
        let number = CLIENTS.fetch_add(1, Ordering::Relaxed);
        Self {
            name: format!("tester {number}"),
            transport,
            columns: HashMap::new(),
            loaded: Vec::new(),
            unloaded: Vec::new(),
            other: Vec::new(),
            items: Vec::new(),
            holds: None,
            gone: false,
            welcomed: false,
            seq: 0,
        }
    }

    /// Connects and says hello.
    pub fn join(sim: &mut Sim, view_distance: u8) -> Self {
        let mut client = Self::new(sim.connect());
        client.hello(view_distance);
        client
    }

    pub fn hello(&mut self, view_distance: u8) {
        self.send(ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            name: self.name.clone(),
            view_distance,
        });
    }

    /// Sends a message. Whoever places a block takes it in the hand first, which is free in
    /// creative mode. In survival, or to place what is not in the hand, use the transport.
    pub fn send(&mut self, msg: ClientMsg) {
        if let ClientMsg::PlaceBlock { state, .. } = msg {
            let content = content();
            let item = content.items.placing(content.blocks.block_of(state));
            if item.is_some() && item != self.holds {
                self.holds = item;
                let action = InventoryAction::Create {
                    to: Slot::own(0),
                    stack: item.and_then(|item| ItemStack::new(item, 1)),
                };
                let take = ClientMsg::InventoryAction { seq: 0, action };
                self.transport.send(take).unwrap();
            }
        }
        self.transport.send(msg).unwrap();
    }

    pub fn move_to(&mut self, position: DVec3) -> u32 {
        self.seq += 1;
        self.send(ClientMsg::Move(MoveInput {
            seq: self.seq,
            position,
            velocity: Vec3::ZERO,
            yaw: 0.5,
            pitch: -0.5,
            on_ground: false,
            sneaking: false,
            flying: true,
        }));
        self.seq
    }

    /// To the middle of a column.
    pub fn move_to_column(&mut self, pos: ColumnPos) {
        let corner = pos.section(6).origin().min_corner();
        self.move_to(corner + DVec3::new(16.0, 0.0, 16.0));
    }

    /// Takes in all that has arrived, and checks that it makes sense.
    pub fn read(&mut self) {
        while !self.gone {
            match self.transport.try_recv() {
                Ok(None) => return,
                Ok(Some(ServerMsg::ColumnLoaded(column))) => {
                    let pos = column.pos;
                    assert_eq!(column.stage, ColumnStage::Lit);
                    self.loaded.push(pos);
                    let old = self.columns.insert(pos, column);
                    assert!(old.is_none(), "{pos:?} was sent twice");
                }
                Ok(Some(ServerMsg::ColumnUnloaded(pos))) => {
                    self.unloaded.push(pos);
                    let old = self.columns.remove(&pos);
                    assert!(old.is_some(), "{pos:?} was not loaded");
                }
                // Comes every second, however many ticks a test takes. `time.rs` checks it.
                Ok(Some(ServerMsg::Time(_))) => {}
                Ok(Some(
                    msg @ (ServerMsg::InventorySlots(_)
                    | ServerMsg::HeldSlot(_)
                    | ServerMsg::DroppedItems(_)
                    | ServerMsg::ContainerOpened { .. }
                    | ServerMsg::ContainerClosed(_)),
                )) => self.items.push(msg),
                Ok(Some(msg)) => {
                    self.welcomed |= matches!(msg, ServerMsg::Welcome { .. });
                    self.other.push(msg);
                }
                Err(Error::Disconnected) => self.gone = true,
                Err(error) => panic!("{error}"),
            }
        }
    }

    /// The reason in the `Disconnect` that must have come last.
    pub fn dismissal(&self) -> &str {
        assert!(self.gone);
        match self.other.last() {
            Some(ServerMsg::Disconnect { reason }) => reason,
            other => panic!("no Disconnect but {other:?}"),
        }
    }
}

/// Ticks until the client has joined, and all columns are made and have reached it.
pub fn settle(sim: &mut Sim, client: &mut TestClient) {
    let start = Instant::now();
    loop {
        let before = client.loaded.len() + client.unloaded.len();
        sim.tick();
        client.read();
        let (_, loading) = sim.columns();
        // With a store, joining takes until the player has been looked up.
        // Some tests take messages out of the transport themselves, and may have the welcome.
        let joined = client.welcomed || !client.columns.is_empty() || client.gone;
        if joined && loading == 0 && client.loaded.len() + client.unloaded.len() == before {
            return;
        }
        assert!(start.elapsed() < LONG, "still loading {loading} columns");
        std::thread::yield_now();
    }
}

/// The column as a client should get it: lit from what the generator gives for the 9 around it.
pub fn lit(generator: &impl ColumnGenerator, pos: ColumnPos) -> Column {
    let around: [Column; 9] =
        std::array::from_fn(|i| generator.generate(pos.offset(i as i32 % 3 - 1, i as i32 / 3 - 1)));
    let mut column = around[4].clone();
    column.light = light_column(&around.each_ref(), &content().blocks);
    column.stage = ColumnStage::Lit;
    column
}

/// The columns that the server needs for [`circle`]: light takes the neighbours as well.
pub fn with_neighbours(columns: impl IntoIterator<Item = ColumnPos>) -> Vec<ColumnPos> {
    let around = |pos: ColumnPos| (0..9).map(move |i| pos.offset(i % 3 - 1, i / 3 - 1));
    let mut all = sorted(columns.into_iter().flat_map(around));
    all.dedup();
    all
}

/// The columns within a distance, sorted, found without the server's help.
pub fn circle(center: ColumnPos, radius: i32) -> Vec<ColumnPos> {
    let mut columns = Vec::new();
    for x in -radius..=radius {
        for z in -radius..=radius {
            if x * x + z * z <= radius * radius {
                columns.push(center.offset(x, z));
            }
        }
    }
    columns
}

pub fn sorted(columns: impl IntoIterator<Item = ColumnPos>) -> Vec<ColumnPos> {
    let mut columns: Vec<_> = columns.into_iter().collect();
    columns.sort_unstable_by_key(|pos| (pos.x, pos.z));
    columns
}
