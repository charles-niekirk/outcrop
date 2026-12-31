//! The server thread.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, select, unbounded};
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{ClientTransport, ColumnGenerator, WorldStore};
use outcrop_types::{BlockPos, Error, GameMode, Result, TICKS_PER_SECOND, WorldTime};

use crate::Sim;
use crate::clock::{TickClock, TickStats};
use crate::session::Client;
use crate::sim::STOPPED;
use crate::transport::{ServerEnd, TransportKind, pair};

/// What a server needs. Start from [`ServerConfig::new`], as more fields may come.
pub struct ServerConfig {
    /// Must be the seed that `generator` was made with. Kept in the world's metadata.
    pub seed: u64,
    pub content: Arc<Content>,
    pub generator: Arc<dyn ColumnGenerator>,
    /// `None` keeps nothing.
    pub store: Option<Box<dyn WorldStore>>,
    /// May be shared with the client. Keep a reference: if the server has the last one, stopping
    /// it also ends the pool, which waits for the jobs that are running.
    pub jobs: Arc<JobPool>,
    /// How [`ServerHandle::connect`] connects.
    pub transport: TransportKind,
    /// What time a new world starts at; sunrise, unless said otherwise. A world that is there
    /// already keeps its own.
    pub new_world_time: WorldTime,
    /// What a new world is called. A world that is there already keeps its own name.
    pub new_world_name: String,
    /// The mode of a new world. A world that is there already keeps its own.
    pub new_world_mode: GameMode,
}

impl ServerConfig {
    /// A world that is not kept, with the local transport.
    pub fn new(
        seed: u64,
        content: Arc<Content>,
        generator: Arc<dyn ColumnGenerator>,
        jobs: Arc<JobPool>,
    ) -> Self {
        Self {
            seed,
            content,
            generator,
            store: None,
            jobs,
            transport: TransportKind::default(),
            new_world_time: WorldTime::default(),
            new_world_name: "New World".into(),
            // Whoever wants to survive says so, as the menu does. Tests build in peace.
            new_world_mode: GameMode::Creative,
        }
    }
}

/// Starts servers.
pub struct Server;

/// A running server. Dropping it stops the server like [`stop`](Self::stop), but only logs
/// errors.
pub struct ServerHandle {
    control: Sender<Control>,
    transport: TransportKind,
    stats: Arc<Mutex<TickStats>>,
    /// `None` once stopped.
    thread: Option<JoinHandle<Result<()>>>,
}

enum Control {
    Connect(ServerEnd),
    Stop,
}

impl Server {
    /// Starts the server on its own thread and returns at once, without waiting for the store or
    /// for the search for a place to start. Fails only if there is no thread to be had.
    ///
    /// If the world then cannot be opened, clients are told in a `Disconnect`, and
    /// [`ServerHandle::stop`] returns the error.
    pub fn start(config: ServerConfig) -> Result<ServerHandle> {
        let (control, commands) = unbounded();
        let stats = Arc::<Mutex<TickStats>>::default();
        let transport = config.transport;
        let published = Arc::clone(&stats);
        let thread = std::thread::Builder::new()
            .name("server".into())
            .spawn(move || open_and_run(config, &commands, &published))
            .map_err(|source| Error::Io {
                path: "the server thread".into(),
                source,
            })?;
        Ok(ServerHandle {
            control,
            transport,
            stats,
            thread: Some(thread),
        })
    }
}

impl ServerHandle {
    /// A new connection. Begin with `Hello`. If the server is gone, reading from the connection
    /// says so.
    pub fn connect(&self) -> Box<dyn ClientTransport> {
        let (client, server) = pair(self.transport);
        // If this fails, `server` is dropped, which the client sees.
        let _ = self.control.send(Control::Connect(server));
        client
    }

    /// Updated once a second.
    pub fn stats(&self) -> TickStats {
        *self.stats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Finishes the tick, saves, and waits for that. Does not wait for columns that are being
    /// generated, nor for the search for a place to start. Returns the first error of saving, or the one that kept the world from
    /// opening. `Disconnected` means that the server thread had panicked.
    pub fn stop(mut self) -> Result<()> {
        self.stop_and_join()
    }

    fn stop_and_join(&mut self) -> Result<()> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        // Fails if the thread has already ended.
        let _ = self.control.send(Control::Stop);
        thread.join().unwrap_or(Err(Error::Disconnected))
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        if let Err(error) = self.stop_and_join() {
            tracing::error!("the server ended with an error: {error}");
        }
    }
}

fn open_and_run(
    config: ServerConfig,
    control: &Receiver<Control>,
    published: &Mutex<TickStats>,
) -> Result<()> {
    // Clients that connect while the search for a place to start goes on.
    let mut early = Vec::new();
    let opened = Sim::open(config, |found: &Receiver<BlockPos>| {
        loop {
            select! {
                recv(found) -> block => return Some(block),
                recv(control) -> command => match command {
                    Ok(Control::Connect(transport)) => early.push(transport),
                    Ok(Control::Stop) | Err(_) => return None,
                }
            }
        }
    });
    match opened {
        Ok(Some(mut sim)) => {
            for transport in early {
                sim.attach(transport);
            }
            run(sim, control, published)
        }
        Ok(None) => {
            for transport in early {
                Client::new(transport).dismiss(STOPPED);
            }
            Ok(())
        }
        Err(error) => {
            tracing::error!("the world could not be opened: {error}");
            refuse(control, &error);
            Err(error)
        }
    }
}

/// Ticks until told to stop.
fn run(mut sim: Sim, control: &Receiver<Control>, published: &Mutex<TickStats>) -> Result<()> {
    let mut clock = TickClock::new(Instant::now());
    let mut dropped = Dropped::default();
    let mut until_stats = 0;
    loop {
        // Waiting here instead of sleeping makes the thread stop at once.
        match control.recv_deadline(clock.next()) {
            Ok(Control::Connect(transport)) => {
                sim.attach(transport);
                continue;
            }
            Ok(Control::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let due = clock.due(Instant::now());
        dropped.add(due.dropped);
        sim.lose_ticks(due.dropped);
        sim.catch_up(u64::from(due.run.saturating_sub(1)));
        for _ in 0..due.run {
            sim.tick();
            if until_stats == 0 {
                until_stats = TICKS_PER_SECOND;
                let mut stats = sim.stats();
                stats.dropped = dropped.total;
                *published.lock().unwrap_or_else(PoisonError::into_inner) = stats;
            }
            until_stats -= 1;
        }
    }
    sim.stop()
}

/// Turns clients away until told to stop.
fn refuse(control: &Receiver<Control>, error: &Error) {
    for command in control {
        match command {
            Control::Connect(transport) => Client::new(transport).dismiss(&error.to_string()),
            Control::Stop => break,
        }
    }
}

/// Counts lost ticks. A server that is always late would log in every tick, so it logs at most
/// once in a while.
#[derive(Default)]
struct Dropped {
    total: u64,
    unlogged: u64,
    logged: Option<Instant>,
}

impl Dropped {
    const PAUSE: Duration = Duration::from_secs(5);

    fn add(&mut self, ticks: u64) {
        self.total += ticks;
        self.unlogged += ticks;
        let quiet = self.logged.is_none_or(|at| at.elapsed() >= Self::PAUSE);
        if self.unlogged > 0 && quiet {
            tracing::warn!(
                ticks = self.unlogged,
                "the server is too slow and dropped time"
            );
            self.unlogged = 0;
            self.logged = Some(Instant::now());
        }
    }
}
