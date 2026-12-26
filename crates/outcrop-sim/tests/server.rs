//! The server on its own thread, and the store on another.

mod common;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::Instant;

use common::{BOTH, Gated, LONG, Markers, TestClient, circle, config, sorted};
use glam::DVec3;
use outcrop_protocol::{ColumnGenerator, ServerMsg, WorldMeta, WorldStore};
use outcrop_sim::{Server, Sim, TransportKind};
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
        assert!(server.stats().ticks > 0);

        server.stop().unwrap();
        client.read();
        assert_eq!(client.dismissal(), "the server stopped");
    }
}

/// If `stop` waited for generation, it would never return.
#[test]
fn stopping_does_not_wait_for_generation() {
    let (generator, gate) = Gated::new();
    let config = config(generator, TransportKind::Local);
    let jobs = Arc::clone(&config.jobs);
    let server = Server::start(config).unwrap();
    let mut client = TestClient::new(server.connect());
    client.hello(16);
    gate.started.recv_timeout(LONG).unwrap();

    let (stopped, has_stopped) = channel();
    std::thread::spawn(move || stopped.send(server.stop()).unwrap());
    let result = has_stopped.recv_timeout(LONG);
    // Lets the workers go before looking, or a failure would hang here.
    gate.open();
    result.expect("stop() waits for generation").unwrap();
    // The pool goes on, but the server's jobs are gone.
    let kind = jobs.kind("generate", 1);
    assert_eq!(jobs.counts(kind).queued, 0);
}

/// What a store was asked to do, kept in memory.
#[derive(Default)]
struct Log {
    meta: Option<WorldMeta>,
    saves: usize,
    threads: HashSet<ThreadId>,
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
        assert_eq!((time, game_mode), (meta.time, meta.game_mode));
        assert!(client.columns.contains_key(&ColumnPos::new(10, 0)));
        sim.stop().unwrap();
        assert_eq!(log.lock().unwrap().meta.as_ref(), Some(&meta));
    }
}

#[test]
fn clients_and_the_owner_learn_why_a_world_cannot_be_opened() {
    for transport in BOTH {
        // One world cannot be read, the other was made with another seed.
        let (unreadable, _, broken) = MemoryStore::new();
        broken.store(true, Ordering::Relaxed);
        let (other_seed, log, _) = MemoryStore::new();
        log.lock().unwrap().meta = Some(WorldMeta {
            name: "Home".into(),
            seed: 99,
            time: WorldTime(0),
            spawn: DVec3::ZERO,
            game_mode: GameMode::Survival,
            generator_version: 7,
        });
        for (store, reason) in [(unreadable, "disk is full"), (other_seed, "seed 99")] {
            let mut config = config(Markers, transport);
            config.store = Some(Box::new(store));
            let server = Server::start(config).unwrap();
            let mut client = TestClient::new(server.connect());
            read_until(&mut client, |client| client.gone);
            assert!(client.dismissal().contains(reason));
            let error = server.stop().unwrap_err();
            assert!(error.to_string().contains(reason));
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
