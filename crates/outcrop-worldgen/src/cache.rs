//! A bounded cache of finished stages, shared by all threads that generate.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use outcrop_types::ColumnPos;

/// Neighbouring columns fall into different shards, so threads working side by side rarely meet.
const SHARD_BITS: i32 = 2;
const SHARDS: usize = 1 << (2 * SHARD_BITS);
/// Features read a 3×3 neighbourhood, and columns load in rings around the player. All shards
/// together hold the three rings that are read at a time at a view radius of 16, of some 110 columns
/// each.
const PER_SHARD: usize = 24;

/// Keeps the values used last, at most `SHARDS * PER_SHARD`. Values are cheap to clone (`Arc`).
#[derive(Debug)]
pub struct StageCache<T> {
    shards: [Mutex<Shard<T>>; SHARDS],
}

#[derive(Debug)]
struct Shard<T> {
    /// Counts uses, to find the entry that was not used for the longest time.
    clock: u64,
    entries: Vec<Entry<T>>,
}

#[derive(Debug)]
struct Entry<T> {
    pos: ColumnPos,
    used: u64,
    /// Empty while the first thread that asked for it is still at work.
    value: Arc<OnceLock<T>>,
}

impl<T: Clone> StageCache<T> {
    pub fn new() -> Self {
        Self {
            shards: std::array::from_fn(|_| {
                Mutex::new(Shard {
                    clock: 0,
                    entries: Vec::with_capacity(PER_SHARD),
                })
            }),
        }
    }

    /// The cached value, or a new one from `make`, which must not ask for the same column.
    ///
    /// No lock on the cache is held while `make` runs. A thread that asks for a column which another
    /// one is making waits for it. That is never longer than making it once more would take, and
    /// neighbours are made at the same time so often that doing so doubled the work.
    pub fn get_or_make(&self, pos: ColumnPos, make: impl FnOnce() -> T) -> T {
        // What is evicted is dropped after the lock is released: freeing a column takes a while.
        let (value, _evicted) = self.shard(pos).entry(pos);
        value.get_or_init(make).clone()
    }

    fn shard(&self, pos: ColumnPos) -> MutexGuard<'_, Shard<T>> {
        let mask = (1 << SHARD_BITS) - 1;
        let index = ((pos.z & mask) << SHARD_BITS) | (pos.x & mask);
        // Nothing panics while holding the lock, and an entry is always complete.
        self.shards[index as usize]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|shard| shard.lock().unwrap().entries.len())
            .sum()
    }
}

impl<T> Shard<T> {
    /// The place for a column, and what had to go for it.
    fn entry(&mut self, pos: ColumnPos) -> (Arc<OnceLock<T>>, Option<Entry<T>>) {
        self.clock += 1;
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.pos == pos) {
            entry.used = self.clock;
            return (Arc::clone(&entry.value), None);
        }
        let new = Entry {
            pos,
            used: self.clock,
            value: Arc::default(),
        };
        let value = Arc::clone(&new.value);
        if self.entries.len() < PER_SHARD {
            self.entries.push(new);
            return (value, None);
        }
        let oldest = self.entries.iter_mut().min_by_key(|entry| entry.used);
        (value, oldest.map(|oldest| std::mem::replace(oldest, new)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    #[test]
    fn stays_bounded_and_returns_the_value_of_the_position() {
        let cache = StageCache::new();
        for round in 0..2 {
            for x in -40..40 {
                for z in -40..40 {
                    let pos = ColumnPos::new(x, z);
                    assert_eq!(cache.get_or_make(pos, || (x, z)), (x, z), "{round}");
                    assert!(cache.len() <= SHARDS * PER_SHARD);
                }
            }
        }
        assert_eq!(cache.len(), SHARDS * PER_SHARD);
    }

    #[test]
    fn keeps_what_was_used_last() {
        let cache = StageCache::new();
        // All in one shard.
        let pos = |i: usize| ColumnPos::new(i as i32 * 4, 0);
        for i in 0..PER_SHARD {
            cache.get_or_make(pos(i), || i);
        }
        // Used again, so the second one is now the oldest.
        assert_eq!(cache.get_or_make(pos(0), || 99), 0);
        cache.get_or_make(pos(PER_SHARD), || PER_SHARD);
        assert_eq!(cache.get_or_make(pos(0), || 99), 0);
        assert_eq!(cache.get_or_make(pos(1), || 99), 99);
    }

    /// However many threads ask for a column at once, one makes it and all get it.
    #[test]
    fn a_race_makes_it_once() {
        const THREADS: usize = 8;
        let cache = StageCache::new();
        let made = AtomicUsize::new(0);
        let start = Barrier::new(THREADS);
        thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    start.wait();
                    let value = cache.get_or_make(ColumnPos::new(3, 3), || {
                        // Time for the others to come.
                        thread::sleep(Duration::from_millis(20));
                        made.fetch_add(1, Ordering::Relaxed)
                    });
                    assert_eq!(value, 0);
                });
            }
        });
        assert_eq!((made.into_inner(), cache.len()), (1, 1));
    }
}
