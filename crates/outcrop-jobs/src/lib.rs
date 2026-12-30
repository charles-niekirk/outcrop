//! The shared worker pool: prioritised, cancellable background jobs.
//!
//! One [`JobPool`] serves the whole process. It knows nothing about what the jobs do.
//!
//! - **Rank.** Every job has a rank, and within one kind the lowest runs first; equal ranks run
//!   in the order they were added. A squared distance to the player makes a good rank.
//!   [`JobPool::rerank`] changes ranks when the player moves.
//! - **Kinds.** Each user registers its [kinds](JobPool::kind) of job. Ranks of different kinds
//!   are never compared. Instead the kinds take turns: a free worker takes the kind with the
//!   fewest jobs running, so a thousand columns to generate cannot starve meshing, on any number
//!   of threads. On top of that each kind has a limit of jobs running at once, which keeps
//!   workers free for kinds that have nothing to do right now.
//! - **Priority.** All workers but the first run behind the main thread and the server, so that
//!   a burst of jobs does not hold up a frame, except on Windows (see `priority.rs`). The first stays level with them and is woken before
//!   the others: on a machine that is busy with something else the rest may wait long for a core,
//!   and an edit's mesh should not.
//! - **Cancelling.** A job still in the queue is dropped at once and never runs. A running job is
//!   not interrupted: its [`CancelToken`] tells it, and long jobs should look at that now and
//!   then. Either way a result may already be on its way, so receivers must recognise old ones.
//! - **Results** are up to the job, usually a channel it owns. A job that is cancelled, panics or
//!   meets a pool that was shut down does not reach its last line, but everything it owns is
//!   dropped. If someone waits for an answer, let the job own a guard that sends one in `Drop`.
//! - **Panics** end the job, not the worker. They are logged with the name of the kind.
//! - **Shutdown** ([`JobPool::shutdown`], or dropping the pool) drops the queue, cancels the
//!   running jobs and waits for them. Jobs added later are dropped without running.
//!
//! Jobs must not wait for other jobs, for locks held for long, or for channels to have room: all
//! workers could end up waiting.

mod priority;
mod queue;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread::JoinHandle;

use queue::{Cancelled, Queue, Started};
pub use queue::{JobId, JobKind};

/// How often callers try to get the lock before they sleep on it. All of them take about 20 µs on
/// an M4.
const TRIES: usize = 1000;

/// Tells a running job that nobody wants its result any more.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        // Only a hint to stop early: no other memory depends on it.
        self.0.load(Ordering::Relaxed)
    }

    fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// How many jobs of one kind there are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JobCounts {
    pub queued: usize,
    pub running: usize,
}

/// The system refused to start a worker thread.
#[derive(Debug, thiserror::Error)]
#[error("could not start a worker thread: {0}")]
pub struct StartError(#[from] std::io::Error);

/// A fixed number of worker threads and their queue. Share it as an `Arc`.
///
/// No method runs a job or waits for one, except [`shutdown`](Self::shutdown) and dropping the
/// pool.
pub struct JobPool {
    shared: Arc<Shared>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    threads: usize,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// Signalled when a job may have become runnable, and on shutdown.
    wake: Condvar,
    /// The same for the first worker alone.
    wake_first: Condvar,
}

#[derive(Default)]
struct State {
    queue: Queue,
    /// Workers waiting for `wake`.
    idle: usize,
    /// Whether the first worker waits for `wake_first` and nobody has signalled it yet.
    first_idle: bool,
    shut_down: bool,
}

impl JobPool {
    /// Starts `threads` workers, at least one.
    pub fn new(threads: usize) -> Result<Self, StartError> {
        let threads = threads.max(1);
        let pool = Self {
            shared: Arc::default(),
            workers: Mutex::default(),
            threads,
        };
        for i in 0..threads {
            let shared = Arc::clone(&pool.shared);
            let worker = std::thread::Builder::new()
                .name(format!("job-{i}"))
                .spawn(move || {
                    let first = i == 0;
                    if !first {
                        priority::lower();
                    }
                    shared.work(first);
                })?;
            pool.workers().push(worker);
        }
        Ok(pool)
    }

    /// The number of cores less two, for the main thread and the server, but at least one.
    pub fn default_threads() -> usize {
        std::thread::available_parallelism()
            .map_or(1, |cores| cores.get().saturating_sub(2))
            .max(1)
    }

    pub fn threads(&self) -> usize {
        self.threads
    }

    /// Registers a kind of job, of which at most `limit` (at least one) run at once.
    ///
    /// The same name gives the same kind and replaces its limit, so a part of the game can
    /// register its kinds each time it starts.
    pub fn kind(&self, name: &'static str, limit: usize) -> JobKind {
        let kind = self.shared.lock().queue.kind(name, limit);
        // The limit may have been raised.
        self.shared.wake_all();
        kind
    }

    /// Adds a job. It runs once, on some worker, unless it is cancelled before.
    pub fn spawn(
        &self,
        kind: JobKind,
        rank: i64,
        job: impl FnOnce(&CancelToken) + Send + 'static,
    ) -> JobId {
        let job = Box::new(job);
        let mut state = self.shared.lock_awake();
        let id = state.queue.push(kind, rank, job);
        if state.shut_down {
            drop(state);
            self.cancel(id);
        } else if state.first_idle {
            // The next job must wake another one.
            state.first_idle = false;
            drop(state);
            self.shared.wake_first.notify_one();
        } else if state.idle > 0 {
            drop(state);
            self.shared.wake.notify_one();
        }
        id
    }

    /// Gives queued jobs new ranks, under a single lock. Skips jobs that are running or over.
    pub fn rerank(&self, ranks: &[(JobId, i64)]) {
        let mut state = self.shared.lock_awake();
        for &(id, rank) in ranks {
            state.queue.rerank(id, rank);
        }
    }

    /// Returns true if the job was still in the queue: then it was dropped, on this thread, and
    /// never runs. Otherwise it is over, or running and its token is now set.
    pub fn cancel(&self, id: JobId) -> bool {
        let cancelled = self.shared.lock_awake().queue.cancel(id);
        match cancelled {
            Cancelled::Queued(job) => {
                // After the lock is released: a job may own anything.
                drop(job);
                true
            }
            Cancelled::Running | Cancelled::Unknown => false,
        }
    }

    pub fn counts(&self, kind: JobKind) -> JobCounts {
        self.shared.lock().queue.counts(kind)
    }

    /// Drops all queued jobs, cancels the running ones and waits for the workers to end.
    ///
    /// If a job calls this, its own worker ends as soon as the job does. Calling it again does
    /// nothing.
    pub fn shutdown(&self) {
        let dropped = {
            let mut state = self.shared.lock();
            state.shut_down = true;
            state.queue.clear()
        };
        self.shared.wake_all();
        drop(dropped);
        let workers = std::mem::take(&mut *self.workers());
        for worker in workers {
            // The last `Arc` of a pool can belong to a job.
            if worker.thread().id() != std::thread::current().id() && worker.join().is_err() {
                tracing::error!("a worker thread panicked outside a job");
            }
        }
    }

    fn workers(&self) -> MutexGuard<'_, Vec<JoinHandle<()>>> {
        self.workers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for JobPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl std::fmt::Debug for JobPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobPool")
            .field("threads", &self.threads)
            .finish_non_exhaustive()
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // No code of a job runs under the lock, so a panic elsewhere cannot leave it half done.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For the main thread and the server. The lock is held for about a microsecond at a time,
    /// but whoever sleeps on it while the workers are busy can miss its turn for milliseconds.
    fn lock_awake(&self) -> MutexGuard<'_, State> {
        for _ in 0..TRIES {
            match self.state.try_lock() {
                Ok(state) => return state,
                Err(TryLockError::Poisoned(error)) => return error.into_inner(),
                Err(TryLockError::WouldBlock) => std::hint::spin_loop(),
            }
        }
        self.lock()
    }

    fn wake_all(&self) {
        self.wake_first.notify_all();
        self.wake.notify_all();
    }

    fn work(&self, first: bool) {
        let mut state = self.lock();
        while !state.shut_down {
            let Some(started) = state.queue.take() else {
                if first {
                    state.first_idle = true;
                    state = wait(&self.wake_first, state);
                    state.first_idle = false;
                } else {
                    state.idle += 1;
                    state = wait(&self.wake, state);
                    state.idle -= 1;
                }
                continue;
            };
            let name = state.queue.name(started.id.kind());
            drop(state);
            let id = started.id;
            run(started, name);
            state = self.lock();
            // This may let one more job of that kind start. Nobody needs a signal: this worker
            // takes it, or it takes a job that was runnable before, and then the worker that was
            // woken for that one finds this one.
            state.queue.finish(id);
        }
    }
}

fn wait<'a>(wake: &Condvar, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
    wake.wait(state).unwrap_or_else(PoisonError::into_inner)
}

fn run(started: Started, name: &str) {
    let Started { job, token, .. } = started;
    // Whatever the job shares with others is its own business; the pool shares nothing with it.
    if let Err(panic) = catch_unwind(AssertUnwindSafe(|| job(&token))) {
        let text = panic.downcast_ref::<&str>().copied();
        let text = text.or_else(|| panic.downcast_ref::<String>().map(String::as_str));
        tracing::error!(
            "a job of kind \"{name}\" panicked: {}",
            text.unwrap_or("(no message)")
        );
    }
}
