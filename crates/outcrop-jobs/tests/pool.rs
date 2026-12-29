//! The pool with real threads. Jobs wait on channels, never on time, so nothing here depends on
//! how fast the machine is. Every wait has a generous limit to turn a hang into a failure.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use outcrop_jobs::{JobCounts, JobKind, JobPool};

const LONG: Duration = Duration::from_secs(20);

/// Occupies one worker until the sender is used or dropped.
fn block(pool: &JobPool, kind: JobKind) -> Sender<()> {
    let (release, released) = channel::<()>();
    let (started, has_started) = channel();
    pool.spawn(kind, i64::MIN, move |_| {
        started.send(()).unwrap();
        let _ = released.recv();
    });
    has_started.recv_timeout(LONG).unwrap();
    release
}

/// Everything sent until all senders are gone, which is when all jobs are over.
fn collect<T>(results: &Receiver<T>) -> Vec<T> {
    let mut all = Vec::new();
    loop {
        match results.recv_timeout(LONG) {
            Ok(value) => all.push(value),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return all,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("the jobs hang"),
        }
    }
}

#[test]
fn runs_every_job_on_all_workers() {
    let pool = JobPool::new(4).unwrap();
    let kind = pool.kind("test", 4);
    // Holds four workers at the same time: a pool with fewer would never get through.
    let holds: Vec<_> = (0..4).map(|_| block(&pool, kind)).collect();
    assert_eq!(pool.counts(kind).running, 4);
    drop(holds);
    let (sender, results) = channel();
    for i in 0..1000 {
        let sender = sender.clone();
        pool.spawn(kind, 0, move |_| sender.send(i).unwrap());
    }
    drop(sender);
    let mut results = collect(&results);
    results.sort_unstable();
    assert_eq!(results, (0..1000).collect::<Vec<_>>());
}

/// The one that does not run behind the rest of the game, see the crate's documentation.
#[test]
fn a_single_job_goes_to_the_first_worker() {
    let pool = JobPool::new(4).unwrap();
    let kind = pool.kind("test", 4);
    // All are up, and then all are idle: a worker that is done looks for more under the lock
    // under which it says so.
    drop((0..4).map(|_| block(&pool, kind)).collect::<Vec<_>>());
    let wait_until_idle = || {
        while pool.counts(kind).running > 0 {
            std::thread::yield_now();
        }
    };
    let (sender, results) = channel();
    for _ in 0..100 {
        wait_until_idle();
        let sender = sender.clone();
        pool.spawn(kind, 0, move |_| {
            let thread = std::thread::current();
            sender.send(thread.name().map(str::to_owned)).unwrap();
        });
        let worker = results.recv_timeout(LONG).unwrap();
        assert_eq!(worker.as_deref(), Some("job-0"));
    }
}

#[test]
fn the_lowest_rank_runs_first_and_ranks_can_change() {
    let pool = JobPool::new(1).unwrap();
    let kind = pool.kind("test", 1);
    let hold = block(&pool, kind);
    let (sender, results) = channel();
    let ids: Vec<_> = (0..5)
        .map(|i| {
            let sender = sender.clone();
            pool.spawn(kind, i, move |_| sender.send(i).unwrap())
        })
        .collect();
    drop(sender);
    pool.rerank(&[(ids[4], -1), (ids[0], 2)]);
    drop(hold);
    // 0 and 2 now have the same rank, and 0 is older.
    assert_eq!(collect(&results), [4, 1, 0, 2, 3]);
}

#[test]
fn a_flood_of_one_kind_does_not_starve_another() {
    let pool = JobPool::new(1).unwrap();
    let (flood, few) = (pool.kind("flood", 1), pool.kind("few", 1));
    let hold = block(&pool, flood);
    let (sender, results) = channel();
    for i in 0..100 {
        let sender = sender.clone();
        // A better rank does not help: ranks of two kinds are not compared.
        pool.spawn(flood, -100, move |_| sender.send(("flood", i)).unwrap());
    }
    for i in 0..3 {
        let sender = sender.clone();
        pool.spawn(few, 100, move |_| sender.send(("few", i)).unwrap());
    }
    drop((sender, hold));
    let last = collect(&results)
        .iter()
        .rposition(|(kind, _)| *kind == "few");
    assert!(last.unwrap() <= 6, "{last:?}");
}

#[test]
fn a_limit_keeps_workers_free() {
    let pool = JobPool::new(3).unwrap();
    let (limited, other) = (pool.kind("limited", 2), pool.kind("other", 3));
    let holds = [block(&pool, limited), block(&pool, limited)];
    let (sender, results) = channel();
    for _ in 0..10 {
        let sender = sender.clone();
        pool.spawn(limited, 0, move |_| sender.send("limited").unwrap());
    }
    // The third worker runs this although "limited" has jobs waiting.
    let (done, is_done) = channel();
    pool.spawn(other, 0, move |_| done.send(()).unwrap());
    is_done.recv_timeout(LONG).unwrap();
    let counts = pool.counts(limited);
    assert_eq!((counts.queued, counts.running), (10, 2));
    assert!(results.try_recv().is_err());
    // The same name is the same kind, and a higher limit counts at once.
    assert_eq!(pool.kind("limited", 3), limited);
    assert_eq!(results.recv_timeout(LONG), Ok("limited"));
    drop((sender, holds));
    assert_eq!(collect(&results).len(), 9);
}

/// Many short jobs under tight limits: a lost wake-up would leave some behind.
#[test]
fn nothing_is_left_behind_under_limits() {
    for _ in 0..50 {
        let pool = JobPool::new(4).unwrap();
        let kinds = [("a", 1), ("b", 1), ("c", 2)].map(|(name, limit)| pool.kind(name, limit));
        let (sender, results) = channel();
        for i in 0..200 {
            let sender = sender.clone();
            pool.spawn(kinds[i % 3], 0, move |_| sender.send(()).unwrap());
        }
        drop(sender);
        assert_eq!(collect(&results).len(), 200);
    }
}

#[test]
fn a_cancelled_job_never_runs_and_drops_what_it_owns() {
    let pool = JobPool::new(1).unwrap();
    let kind = pool.kind("test", 1);
    let hold = block(&pool, kind);
    let (sender, results) = channel();
    let id = pool.spawn(kind, 0, move |_| sender.send(()).unwrap());
    assert!(pool.cancel(id));
    // The sender went with the job, although the only worker is still busy.
    assert!(collect(&results).is_empty());
    assert!(!pool.cancel(id));
    assert_eq!(pool.counts(kind).queued, 0);
    drop(hold);
}

#[test]
fn a_running_job_sees_that_it_is_cancelled() {
    let pool = JobPool::new(1).unwrap();
    let kind = pool.kind("test", 1);
    let (started, has_started) = channel();
    let (sender, results) = channel();
    let id = pool.spawn(kind, 0, move |token| {
        started.send(token.is_cancelled()).unwrap();
        while !token.is_cancelled() {
            std::thread::yield_now();
        }
        sender.send("stopped early").unwrap();
    });
    assert_eq!(has_started.recv_timeout(LONG), Ok(false));
    assert!(!pool.cancel(id));
    assert_eq!(collect(&results), ["stopped early"]);
}

#[test]
fn the_pool_survives_jobs_that_panic() {
    struct Answer(Sender<bool>);
    impl Drop for Answer {
        fn drop(&mut self) {
            self.0.send(std::thread::panicking()).unwrap();
        }
    }
    let pool = JobPool::new(2).unwrap();
    let kind = pool.kind("test", 2);
    let (sender, results) = channel();
    for i in 0..50 {
        let answer = Answer(sender.clone());
        pool.spawn(kind, 0, move |_| {
            let _answer = answer;
            assert!(i % 2 == 0, "on purpose");
        });
    }
    drop(sender);
    // The guard pattern from the crate's documentation: every job gives exactly one answer.
    let results = collect(&results);
    assert_eq!(results.len(), 50);
    assert_eq!(results.iter().filter(|panicked| **panicked).count(), 25);
    // Both workers are still there, and no slot under the limit was lost.
    let holds = [block(&pool, kind), block(&pool, kind)];
    assert_eq!(
        pool.counts(kind),
        JobCounts {
            queued: 0,
            running: 2
        }
    );
    drop(holds);
}

#[test]
fn shutdown_drops_the_queue_and_stops_running_jobs() {
    let pool = JobPool::new(1).unwrap();
    let kind = pool.kind("test", 1);
    let (started, has_started) = channel();
    pool.spawn(kind, 0, move |token| {
        started.send(()).unwrap();
        while !token.is_cancelled() {
            std::thread::yield_now();
        }
    });
    has_started.recv_timeout(LONG).unwrap();
    let (sender, results) = channel();
    for _ in 0..10 {
        let sender = sender.clone();
        pool.spawn(kind, 0, move |_| sender.send(()).unwrap());
    }
    // Would wait forever if the token were not set.
    pool.shutdown();
    let late = pool.spawn(kind, 0, move |_| sender.send(()).unwrap());
    assert!(!pool.cancel(late));
    assert!(collect(&results).is_empty());
    assert_eq!(pool.counts(kind), JobCounts::default());
    pool.shutdown();
}

#[test]
fn a_job_may_own_the_last_reference_to_the_pool() {
    let pool = Arc::new(JobPool::new(2).unwrap());
    let kind = pool.kind("test", 2);
    let (release, released) = channel::<()>();
    let (sender, results) = channel();
    let owned = Arc::clone(&pool);
    pool.spawn(kind, 0, move |_| {
        let _ = released.recv();
        // This worker cannot wait for itself.
        drop(owned);
        sender.send(()).unwrap();
    });
    drop(pool);
    drop(release);
    assert_eq!(collect(&results).len(), 1);
}
