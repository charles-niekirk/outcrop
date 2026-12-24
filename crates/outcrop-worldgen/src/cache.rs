//! A bounded cache of finished stages, shared by all threads that generate.

use std::sync::{Mutex, MutexGuard, PoisonError};

use outcrop_types::ColumnPos;

/// Neighbouring columns fall into different shards, so threads working side by side rarely meet.
const SHARD_BITS: i32 = 2;
const SHARDS: usize = 1 << (2 * SHARD_BITS);
/// Features read a 3×3 neighbourhood, and columns load in rings around the player. All shards
/// together hold several rings at a view radius of 16.
const PER_SHARD: usize = 16;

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
    value: T,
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

    /// The cached value, or a new one from `make`.
    ///
    /// No lock is held while `make` runs. Two threads that miss the same column at the same time
    /// both compute it, which wastes a little work but never waits; since stages are pure
    /// functions, both get the same value.
    pub fn get_or_make(&self, pos: ColumnPos, make: impl FnOnce() -> T) -> T {
        if let Some(value) = self.shard(pos).find(pos) {
            return value;
        }
        let value = make();
        // Dropped after the lock is released: freeing a column takes a while.
        let _evicted = self.shard(pos).insert(pos, value.clone());
        value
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

impl<T: Clone> Shard<T> {
    fn find(&mut self, pos: ColumnPos) -> Option<T> {
        self.clock += 1;
        let entry = self.entries.iter_mut().find(|entry| entry.pos == pos)?;
        entry.used = self.clock;
        Some(entry.value.clone())
    }

    /// Returns what had to go.
    fn insert(&mut self, pos: ColumnPos, value: T) -> Option<T> {
        self.clock += 1;
        let new = Entry {
            pos,
            used: self.clock,
            value,
        };
        // Another thread may have been faster.
        let same = self.entries.iter().position(|entry| entry.pos == pos);
        let slot = match same {
            Some(slot) => slot,
            None if self.entries.len() < PER_SHARD => {
                self.entries.push(new);
                return None;
            }
            None => {
                let oldest = self.entries.iter().enumerate();
                oldest.min_by_key(|(_, entry)| entry.used)?.0
            }
        };
        Some(std::mem::replace(&mut self.entries[slot], new).value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_race_leaves_one_entry() {
        let cache = StageCache::new();
        let pos = ColumnPos::new(3, 3);
        // The inner call finishes first, as another thread could.
        cache.get_or_make(pos, || cache.get_or_make(pos, || 1));
        assert_eq!(cache.len(), 1);
    }
}
