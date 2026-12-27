//! The server on its own thread, and the store on another.

mod common;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use common::{BOTH, Gate, Gated, LONG, Markers, TestClient, circle, config, sorted};
use glam::DVec3;
use outcrop_jobs::JobPool;
use outcrop_protocol::{ColumnGenerator, ServerMsg, WorldMeta, WorldStore};
use outcrop_sim::{Server, ServerHandle, Sim, TransportKind};
use outcrop_types::{BlockPos, ColumnPos, Error, GameMode, Result, WorldTime};
use outcrop_world::Column;

/// Reads until `done`. The server ticks by itself.
fn read_until(client: &mut TestClient, done: impl Fn(&TestClient) -> bool) {
    let start = Instant::now();
    while !done(client) {
        assert!(start.elapsed() < LONG, "the server does not answer");
        std::thread::yield_now();
        client.read();
    }
}

#[test]
fn serves_clients_until_it_is_stopped() {
    for transport in BOTH {
        let server = Server::start(config(Markers, transport)).unwrap();
        let mut client = TestClient::new(server.connect());
        client.hello(4);
        let all = circle(ColumnPos::new(-2, 0), 4);
        read_until(&mut client, |client| client.columns.len() == all.len());
        assert_eq!(sorted(client.columns.keys().copied()), all);
        // Columns are sent during a tick, and its statistics come after it.
        read_until(&mut client, |_| server.stats().ticks > 0);

        server.stop().unwrap();
        client.read();
        assert_eq!(client.dismissal(), "the server stopped");
    }
}

/// Stops the server while the gate is closed: if that waited for a worker, it would never
/// return.
fn stop_at_the_gate(server: ServerHandle, gate: &Gate) {
    let (stopped, has_stopped) = channel();
    std::thread::spawn(move || stopped.send(server.stop()).unwrap());
    let result = has_stopped.recv_timeout(LONG);
    // Lets the workers go before looking, or a failure would hang here.
    gate.open();
    result.expect("stop() waits for a worker").unwrap();
}

#[test]
fn stopping_does_not_wait_for_generation() {
    let (generator, gate) = Gated::new();
    let config = config(generator, TransportKind::Local);
    let jobs = Arc::clone(&config.jobs);
    let server = Server::start(config).unwrap();
    let mut client = TestClient::new(server.connect());
    client.hello(16);
    gate.started.recv_timeout(LONG).unwrap();

    stop_at_the_gate(server, &gate);
    // The pool goes on, but the server's jobs are gone.
    let kind = jobs.kind("generate", 1);
    assert_eq!(jobs.counts(kind).queued, 0);
}

/// Finds no place to start until the gate opens.
struct Lost(Gated);

impl ColumnGenerator for Lost {
    fn generate(&self, pos: ColumnPos) -> Column {
        Markers.generate(pos)
    }

    fn spawn_point(&self) -> BlockPos {
        self.0.generate(ColumnPos::default());
        Markers.spawn_point()
    }

    fn version(&self) -> u32 {
        1
    }
}

/// The search either runs, or is still in the queue because the client keeps the pool busy.
#[test]
fn stopping_does_not_wait_for_a_place_to_start() {
    for queued in [false, true] {
        let (generator, gate) = Gated::new();
        let (store, log, _) = MemoryStore::new();
        let mut config = config(Lost(generator), TransportKind::Local);
        config.store = Some(Box::new(store));
        config.jobs = Arc::new(JobPool::new(1).unwrap());
        let jobs = Arc::clone(&config.jobs);
        let (release, released) = channel::<()>();
        if queued {
            let (busy, is_busy) = channel();
            jobs.spawn(jobs.kind("mesh", 1), 0, move |_| {
                busy.send(()).unwrap();
                let _ = released.recv();
            });
            is_busy.recv_timeout(LONG).unwrap();
        }
        let server = Server::start(config).unwrap();
        let mut client = TestClient::new(server.connect());
        client.hello(4);
        if !queued {
            gate.started.recv_timeout(LONG).unwrap();
        }
        stop_at_the_gate(server, &gate);
        let kind = jobs.kind("generate", 1);
        assert_eq!(jobs.counts(kind).queued, 0);
        drop(release);
        client.read();
        assert_eq!(client.dismissal(), "the server stopped");
        let log = log.lock().unwrap();
        assert!(log.closed && log.meta.is_none());
    }
}

/// A client that connects during the search is served after it.
#[test]
fn clients_can_wait_for_a_place_to_start() {
    let (generator, gate) = Gated::new();
    let server = Server::start(config(Lost(generator), TransportKind::Local)).unwrap();
    gate.started.recv_timeout(LONG).unwrap();
    let mut client = TestClient::new(server.connect());
    client.hello(2);
    gate.open();
    read_until(&mut client, |client| client.columns.len() == 13);
    server.stop().unwrap();
}

/// What a store was asked to do, kept in memory.
#[derive(Default)]
struct Log {
    meta: Option<WorldMeta>,
    saves: usize,
    threads: HashSet<ThreadId>,
    closed: bool,
}

struct MemoryStore {
    log: Arc<Mutex<Log>>,
    broken: Arc<AtomicBool>,
}

impl MemoryStore {
    fn new() -> (Self, Arc<Mutex<Log>>, Arc<AtomicBool>) {
        let (log, broken) = (Arc::default(), Arc::default());
        let store = Self {
            log: Arc::clone(&log),
            broken: Arc::clone(&broken),
        };
        (store, log, broken)
    }

    fn open(&self) -> Result<std::sync::MutexGuard<'_, Log>> {
        if self.broken.load(Ordering::Relaxed) {
            return Err(Error::Storage("the disk is full".into()));
        }
        let mut log = self.log.lock().unwrap();
        log.threads.insert(std::thread::current().id());
        Ok(log)
    }
}

/// Takes its time, as a file on a slow disk would. Whoever does not wait for it will notice.
impl Drop for MemoryStore {
    fn drop(&mut self) {
        std::thread::sleep(Duration::from_millis(30));
        self.log.lock().unwrap().closed = true;
    }
}

impl WorldStore for MemoryStore {
    fn load_meta(&mut self) -> Result<Option<WorldMeta>> {
        Ok(self.open()?.meta.clone())
    }

    fn save_meta(&mut self, meta: &WorldMeta) -> Result<()> {
        let mut log = self.open()?;
        log.meta = Some(meta.clone());
        log.saves += 1;
        Ok(())
    }

    fn load_column(&mut self, _: ColumnPos) -> Result<Option<Column>> {
        unreachable!("columns are not stored yet")
    }

    fn save_columns(&mut self, _: &[Arc<Column>]) -> Result<()> {
        unreachable!("columns are not stored yet")
    }
}

#[test]
fn a_new_world_is_saved_from_the_io_thread() {
    let (store, log, _) = MemoryStore::new();
    let mut config = config(Markers, TransportKind::Local);
    config.store = Some(Box::new(store));
    let mut sim = Sim::new(config).unwrap();
    sim.tick();
    sim.stop().unwrap();
    let log = log.lock().unwrap();
    let meta = log.meta.as_ref().unwrap();
    assert_eq!((meta.seed, meta.generator_version), (1, 7));
    assert_eq!(meta.spawn, DVec3::new(-39.5, 70.0, 8.5));
    // When it was created, and at the end.
    assert_eq!(log.saves, 2);
    assert_eq!(log.threads.len(), 1);
    assert!(!log.threads.contains(&std::thread::current().id()));
}

#[test]
fn a_stored_world_is_opened_as_it_was() {
    let meta = WorldMeta {
        name: "Home".into(),
        seed: 1,
        time: WorldTime(1234),
        spawn: DVec3::new(320.0, 70.0, 0.0),
        game_mode: GameMode::Survival,
        generator_version: 3,
    };
    for transport in BOTH {
        let (store, log, _) = MemoryStore::new();
        log.lock().unwrap().meta = Some(meta.clone());
        let mut config = config(Markers, transport);
        config.store = Some(Box::new(store));
        let mut sim = Sim::new(config).unwrap();
        let mut client = TestClient::join(&mut sim, 1);
        common::settle(&mut sim, &mut client);
        let ServerMsg::Welcome {
            position,
            time,
            game_mode,
            ..
        } = client.other[0]
        else {
            panic!("no welcome");
        };
        assert_eq!(position, meta.spawn);
        // Time goes on from where the world was left, and the player joins a few ticks in.
        assert!(meta.time < time && time <= sim.time(), "{time:?}");
        assert_eq!(game_mode, meta.game_mode);
        assert!(client.columns.contains_key(&ColumnPos::new(10, 0)));
        // Stopping ticks once more, and saves what has passed.
        let end = WorldTime(sim.time().0 + 1);
        sim.stop().unwrap();
        let saved = log.lock().unwrap().meta.clone().expect("saved");
        assert_eq!(
            saved,
            WorldMeta {
                time: end,
                ..meta.clone()
            }
        );
    }
}

#[test]
fn clients_and_the_owner_learn_why_a_world_cannot_be_opened() {
    for transport in BOTH {
        let nan = DVec3::new(0.0, f64::NAN, 0.0);
        for (unreadable, seed, spawn, reason) in [
            (true, 1, DVec3::ZERO, "disk is full"),
            (false, 99, DVec3::ZERO, "seed 99"),
            (false, 1, DVec3::splat(1.0e300), "cannot start"),
            (false, 1, nan, "cannot start"),
        ] {
            let (store, log, broken) = MemoryStore::new();
            broken.store(unreadable, Ordering::Relaxed);
            log.lock().unwrap().meta = Some(WorldMeta {
                name: "Home".into(),
                seed,
                time: WorldTime(0),
                spawn,
                game_mode: GameMode::Survival,
                generator_version: 7,
            });
            let mut config = config(Markers, transport);
            config.store = Some(Box::new(store));
            let server = Server::start(config).unwrap();
            let mut client = TestClient::new(server.connect());
            read_until(&mut client, |client| client.gone);
            assert!(client.dismissal().contains(reason));
            let error = server.stop().unwrap_err();
            assert!(error.to_string().contains(reason));
            // The world can be opened again at once.
            assert!(log.lock().unwrap().closed);
        }
    }
}

#[test]
fn an_error_while_saving_is_returned_by_stop() {
    let (store, _, broken) = MemoryStore::new();
    let mut config = config(Markers, TransportKind::Local);
    config.store = Some(Box::new(store));
    let sim = Sim::new(config).unwrap();
    broken.store(true, Ordering::Relaxed);
    let error = sim.stop().unwrap_err();
    assert!(error.to_string().contains("disk is full"));
}

/// Panics on the server thread itself.
struct Trap;

impl ColumnGenerator for Trap {
    fn generate(&self, pos: ColumnPos) -> Column {
        Markers.generate(pos)
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::default()
    }

    fn version(&self) -> u32 {
        panic!("on purpose")
    }
}

#[test]
fn a_panic_of_the_server_thread_does_not_spread() {
    let server = Server::start(config(Trap, TransportKind::Local)).unwrap();
    let mut client = TestClient::new(server.connect());
    read_until(&mut client, |client| client.gone);
    assert!(matches!(server.stop(), Err(Error::Disconnected)));
}

#[allow(dead_code, reason = "checks that the handle can move between threads")]
fn the_handle_is_send(server: outcrop_sim::ServerHandle) -> impl Send {
    server
}
