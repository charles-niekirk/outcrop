//! Which job runs next. Plain data without threads, so that it can be tested against a model.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::{CancelToken, JobCounts};

pub(crate) type Job = Box<dyn FnOnce(&CancelToken) + Send>;

/// A kind of job, such as "mesh". Made by [`JobPool::kind`](crate::JobPool::kind) and only
/// valid for that pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct JobKind(u32);

/// Names one job for as long as anyone likes: once the job is over, its id names nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct JobId {
    kind: JobKind,
    slot: u32,
    /// Counts all jobs of the pool, so a reused slot never answers to an old id.
    seq: u64,
}

impl JobId {
    pub fn kind(self) -> JobKind {
        self.kind
    }
}

/// A job that a worker has to run and then hand to [`Queue::finish`].
pub(crate) struct Started {
    pub id: JobId,
    pub job: Job,
    pub token: CancelToken,
}

pub(crate) enum Cancelled {
    /// It never ran.
    Queued(Job),
    Running,
    Unknown,
}

#[derive(Default)]
pub(crate) struct Queue {
    kinds: Vec<Kind>,
    jobs: u64,
    starts: u64,
}

struct Kind {
    name: &'static str,
    limit: usize,
    running: usize,
    queued: usize,
    /// When this kind last started a job, counted in starts.
    last_start: u64,
    slots: Vec<Slot>,
    free: Vec<u32>,
    /// Rank, `seq`, slot. Changing a rank adds an entry and leaves the old one behind, which
    /// is recognised when it comes up.
    heap: BinaryHeap<Reverse<(i64, u64, u32)>>,
}

struct Slot {
    seq: u64,
    rank: i64,
    token: CancelToken,
    state: State,
}

enum State {
    Free,
    Queued(Job),
    Running,
}

impl Queue {
    pub fn kind(&mut self, name: &'static str, limit: usize) -> JobKind {
        let limit = limit.max(1);
        let found = self.kinds.iter().position(|kind| kind.name == name);
        let index = found.unwrap_or_else(|| {
            self.kinds.push(Kind {
                name,
                limit,
                running: 0,
                queued: 0,
                last_start: 0,
                slots: Vec::new(),
                free: Vec::new(),
                heap: BinaryHeap::new(),
            });
            self.kinds.len() - 1
        });
        self.kinds[index].limit = limit;
        JobKind(index as u32)
    }

    pub fn name(&self, kind: JobKind) -> &'static str {
        self.kinds[kind.0 as usize].name
    }

    pub fn counts(&self, kind: JobKind) -> JobCounts {
        let kind = &self.kinds[kind.0 as usize];
        JobCounts {
            queued: kind.queued,
            running: kind.running,
        }
    }

    pub fn push(&mut self, kind: JobKind, rank: i64, job: Job) -> JobId {
        self.jobs += 1;
        let seq = self.jobs;
        let entry = &mut self.kinds[kind.0 as usize];
        let new = Slot {
            seq,
            rank,
            token: CancelToken::default(),
            state: State::Queued(job),
        };
        let slot = match entry.free.pop() {
            Some(slot) => {
                entry.slots[slot as usize] = new;
                slot
            }
            None => {
                entry.slots.push(new);
                (entry.slots.len() - 1) as u32
            }
        };
        entry.queued += 1;
        entry.heap.push(Reverse((rank, seq, slot)));
        JobId { kind, slot, seq }
    }

    /// The kinds take turns: next is the one with the fewest jobs running, and among equals the
    /// one that has waited longest. Within a kind, the lowest rank and then the oldest job.
    pub fn take(&mut self) -> Option<Started> {
        let runnable = self.kinds.iter_mut().enumerate();
        let (index, kind) = runnable
            .filter(|(_, kind)| kind.is_runnable())
            .min_by_key(|(_, kind)| (kind.running, kind.last_start))?;
        while let Some(Reverse((rank, seq, slot))) = kind.heap.pop() {
            let entry = &mut kind.slots[slot as usize];
            if entry.seq != seq || entry.rank != rank {
                continue;
            }
            let job = match std::mem::replace(&mut entry.state, State::Running) {
                State::Queued(job) => job,
                state => {
                    entry.state = state;
                    continue;
                }
            };
            self.starts += 1;
            kind.last_start = self.starts;
            kind.queued -= 1;
            kind.running += 1;
            return Some(Started {
                id: JobId {
                    kind: JobKind(index as u32),
                    slot,
                    seq,
                },
                job,
                token: entry.token.clone(),
            });
        }
        debug_assert!(false, "every queued job is in the heap");
        None
    }

    pub fn finish(&mut self, id: JobId) {
        let kind = &mut self.kinds[id.kind.0 as usize];
        kind.running -= 1;
        kind.release(id.slot);
    }

    pub fn cancel(&mut self, id: JobId) -> Cancelled {
        let Some(kind) = self.kind_of(id) else {
            return Cancelled::Unknown;
        };
        let slot = &mut kind.slots[id.slot as usize];
        slot.token.cancel();
        match std::mem::replace(&mut slot.state, State::Free) {
            State::Queued(job) => {
                kind.queued -= 1;
                kind.release(id.slot);
                kind.shrink_heap();
                Cancelled::Queued(job)
            }
            state => {
                slot.state = state;
                Cancelled::Running
            }
        }
    }

    /// Ignores jobs that are running or over.
    pub fn rerank(&mut self, id: JobId, rank: i64) {
        let Some(kind) = self.kind_of(id) else {
            return;
        };
        let slot = &mut kind.slots[id.slot as usize];
        if matches!(slot.state, State::Queued(_)) && slot.rank != rank {
            slot.rank = rank;
            kind.heap.push(Reverse((rank, id.seq, id.slot)));
            kind.shrink_heap();
        }
    }

    /// Cancels everything. Returns the jobs that never ran.
    pub fn clear(&mut self) -> Vec<Job> {
        let mut jobs = Vec::new();
        for kind in &mut self.kinds {
            for index in 0..kind.slots.len() {
                let slot = &mut kind.slots[index];
                slot.token.cancel();
                match std::mem::replace(&mut slot.state, State::Free) {
                    State::Queued(job) => {
                        jobs.push(job);
                        kind.release(index as u32);
                    }
                    state => slot.state = state,
                }
            }
            kind.queued = 0;
            kind.heap.clear();
        }
        jobs
    }

    /// The kind of a job that is queued or running.
    fn kind_of(&mut self, id: JobId) -> Option<&mut Kind> {
        let kind = self.kinds.get_mut(id.kind.0 as usize)?;
        let slot = kind.slots.get(id.slot as usize)?;
        (slot.seq == id.seq && !matches!(slot.state, State::Free)).then_some(kind)
    }
}

impl Kind {
    fn is_runnable(&self) -> bool {
        self.queued > 0 && self.running < self.limit
    }

    fn release(&mut self, slot: u32) {
        self.slots[slot as usize].state = State::Free;
        self.free.push(slot);
    }

    /// Drops the entries that cancelling and re-ranking left behind once they outnumber the
    /// real ones, so the heap stays in proportion to the jobs.
    fn shrink_heap(&mut self) {
        if self.heap.len() <= 2 * self.queued + 64 {
            return;
        }
        self.heap.clear();
        let slots = self.slots.iter().enumerate();
        self.heap.extend(slots.filter_map(|(index, slot)| {
            let queued = matches!(slot.state, State::Queued(_));
            queued.then_some(Reverse((slot.rank, slot.seq, index as u32)))
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[derive(Clone, Debug)]
    enum Op {
        Push {
            kind: usize,
            rank: i64,
        },
        Take,
        /// These name one of all jobs so far, also those that are over.
        Finish(prop::sample::Index),
        Cancel(prop::sample::Index),
        Rerank(prop::sample::Index, i64),
        RerankAll(i64),
        Clear,
    }

    fn op() -> impl Strategy<Value = Op> {
        let any = any::<prop::sample::Index>;
        prop_oneof![
            8 => (0..3_usize, -4..4_i64).prop_map(|(kind, rank)| Op::Push { kind, rank }),
            6 => Just(Op::Take),
            4 => any().prop_map(Op::Finish),
            2 => any().prop_map(Op::Cancel),
            3 => (any(), -4..4_i64).prop_map(|(job, rank)| Op::Rerank(job, rank)),
            1 => (1..5_i64).prop_map(Op::RerankAll),
            1 => Just(Op::Clear),
        ]
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Phase {
        Queued,
        Running,
        Over,
    }

    struct ModelJob {
        id: JobId,
        kind: usize,
        rank: i64,
        phase: Phase,
    }

    const LIMITS: [usize; 3] = [1, 2, 5];

    /// The obvious way to pick the next job: look at all of them.
    fn expected(jobs: &[ModelJob], last_start: &[u64; 3]) -> Option<usize> {
        let count = |kind, phase| {
            let same = jobs.iter().filter(|j| j.kind == kind && j.phase == phase);
            same.count()
        };
        let kind = (0..3)
            .filter(|&k| count(k, Phase::Queued) > 0 && count(k, Phase::Running) < LIMITS[k])
            .min_by_key(|&k| (count(k, Phase::Running), last_start[k]))?;
        (0..jobs.len())
            .filter(|&i| jobs[i].kind == kind && jobs[i].phase == Phase::Queued)
            .min_by_key(|&i| (jobs[i].rank, i))
    }

    proptest! {
        #[test]
        fn matches_a_search_through_all_jobs(ops in prop::collection::vec(op(), 0..300)) {
            let mut queue = Queue::default();
            let kinds = ["a", "b", "c"].map(|name| queue.kind(name, 1));
            for (name, limit) in ["a", "b", "c"].into_iter().zip(LIMITS) {
                queue.kind(name, limit);
            }
            let mut jobs: Vec<ModelJob> = Vec::new();
            let (mut starts, mut last_start) = (0, [0; 3]);
            for op in ops {
                match op {
                    Op::Push { kind, rank } => {
                        let id = queue.push(kinds[kind], rank, Box::new(|_| {}));
                        jobs.push(ModelJob { id, kind, rank, phase: Phase::Queued });
                    }
                    Op::Take => {
                        let next = expected(&jobs, &last_start);
                        let started = queue.take();
                        prop_assert_eq!(started.map(|s| s.id), next.map(|i| jobs[i].id));
                        if let Some(next) = next {
                            starts += 1;
                            last_start[jobs[next].kind] = starts;
                            jobs[next].phase = Phase::Running;
                        }
                    }
                    Op::Finish(index) if !jobs.is_empty() => {
                        let job = index.get(&jobs).id;
                        let job = jobs.iter_mut().find(|j| j.id == job).unwrap();
                        if job.phase == Phase::Running {
                            queue.finish(job.id);
                            job.phase = Phase::Over;
                        }
                    }
                    Op::Cancel(index) if !jobs.is_empty() => {
                        let job = index.get(&jobs).id;
                        let job = jobs.iter_mut().find(|j| j.id == job).unwrap();
                        let phase = match queue.cancel(job.id) {
                            Cancelled::Queued(_) => Phase::Queued,
                            Cancelled::Running => Phase::Running,
                            Cancelled::Unknown => Phase::Over,
                        };
                        prop_assert_eq!(phase, job.phase);
                        if phase == Phase::Queued {
                            job.phase = Phase::Over;
                        }
                    }
                    Op::Rerank(index, rank) if !jobs.is_empty() => {
                        let index = index.index(jobs.len());
                        queue.rerank(jobs[index].id, rank);
                        jobs[index].rank = rank;
                    }
                    Op::RerankAll(step) => {
                        for (i, job) in jobs.iter_mut().enumerate() {
                            job.rank = (i as i64 * step) % 7;
                            queue.rerank(job.id, job.rank);
                        }
                    }
                    Op::Clear => {
                        let queued = jobs.iter_mut().filter(|j| j.phase == Phase::Queued);
                        let count = queued.map(|job| job.phase = Phase::Over).count();
                        prop_assert_eq!(queue.clear().len(), count);
                    }
                    _ => {}
                }
                for (i, &kind) in kinds.iter().enumerate() {
                    let of = |phase| {
                        jobs.iter().filter(|j| j.kind == i && j.phase == phase).count()
                    };
                    let counts = queue.counts(kind);
                    prop_assert_eq!(counts.queued, of(Phase::Queued));
                    prop_assert_eq!(counts.running, of(Phase::Running));
                }
            }
        }
    }

    #[test]
    fn re_ranking_forever_does_not_grow_the_heap() {
        let mut queue = Queue::default();
        let kind = queue.kind("test", 1);
        let ids: Vec<_> = (0..100)
            .map(|i| queue.push(kind, i, Box::new(|_| {})))
            .collect();
        for round in 0..1000 {
            for &id in &ids {
                queue.rerank(id, round % 2);
            }
            assert!(queue.kinds[0].heap.len() <= 2 * 100 + 64);
        }
        for &id in &ids {
            queue.cancel(id);
        }
        assert!(queue.kinds[0].heap.len() <= 64);
        assert!(queue.take().is_none());
        // Slots are used again, and old ids do not name the new jobs.
        let new = queue.push(kind, 0, Box::new(|_| {}));
        assert_eq!(queue.kinds[0].slots.len(), 100);
        assert!(
            ids.iter()
                .all(|&id| matches!(queue.cancel(id), Cancelled::Unknown))
        );
        assert_eq!(queue.take().map(|started| started.id), Some(new));
    }
}
