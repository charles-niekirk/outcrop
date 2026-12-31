//! What waits to happen to blocks, and in which order it does.
//!
//! Two things wait: places that have changed, whose neighbours are to hear of it, and blocks that
//! asked to be woken after some ticks. Both belong to a column. They go with it when it is dropped
//! and come back with it, and they wait while one of the 8 columns around it is missing: whatever
//! acts may then look at its surroundings without ever meeting a block that is not loaded.
//!
//! Nothing here depends on the order in which things were asked for, or columns came in. Blocks
//! are woken by when they are due, then by priority, then from the bottom up.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

use bevy_ecs::entity::Entity;
use glam::DVec3;
use outcrop_types::{BlockPos, ColumnPos};
use outcrop_world::{Pending, PendingFall, PendingTick};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::inventory::Ground;

#[derive(Default)]
pub(crate) struct Updates {
    /// Ticks since the start.
    now: u64,
    /// Places that have changed, first come, first served.
    changed: VecDeque<BlockPos>,
    /// When to look at which place. [`Waiting::ticks`] is what counts: whatever differs from it
    /// here is out of date, and left out when its turn comes.
    queue: BinaryHeap<Reverse<Due>>,
    /// Every loaded column.
    columns: FxHashMap<ColumnPos, Waiting>,
    /// The blocks that are falling, as they are after this tick.
    pub falling: Vec<PendingFall>,
    /// All items on the ground.
    pub items: Ground,
    /// The order in which blocks fall, empty between ticks.
    pub order: Vec<(DVec3, Entity)>,
}

#[derive(Default)]
struct Waiting {
    /// Whether all columns around it are loaded.
    active: bool,
    /// Whether the disk may have something pending for this column.
    stored: bool,
    ticks: FxHashMap<BlockPos, When>,
    /// Places that changed while the column was not active.
    changed: FxHashSet<BlockPos>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct When {
    at: u64,
    priority: u8,
}

/// Compared field by field, so this is the order in which blocks are woken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Due {
    when: When,
    y: i32,
    z: i32,
    x: i32,
}

impl Due {
    fn new(when: When, BlockPos { x, y, z }: BlockPos) -> Reverse<Self> {
        Reverse(Self { when, y, z, x })
    }
}

/// A column and the 8 around it.
pub(crate) fn around(pos: ColumnPos) -> impl Iterator<Item = ColumnPos> {
    (0..9).map(move |i| pos.offset(i % 3 - 1, i / 3 - 1))
}

impl Updates {
    /// The next tick begins.
    pub fn advance(&mut self) {
        self.now += 1;
    }

    /// The block at this place is not what it was.
    pub fn changed(&mut self, pos: BlockPos) {
        self.changed.push_back(pos);
    }

    /// The next place whose neighbours are to hear that it has changed.
    pub fn next_changed(&mut self) -> Option<BlockPos> {
        while let Some(pos) = self.changed.pop_front() {
            match self.columns.get_mut(&pos.column()) {
                Some(column) if column.active => return Some(pos),
                Some(column) => {
                    column.changed.insert(pos);
                }
                // `put_away` takes them along, so there is none.
                None => {}
            }
        }
        None
    }

    /// Has a block woken after `delay` ticks, at least one. A place waits for one thing at a time,
    /// whichever comes first.
    pub fn schedule(&mut self, pos: BlockPos, delay: u32, priority: u8) {
        let Some(column) = self.columns.get_mut(&pos.column()) else {
            return;
        };
        let when = When {
            at: self.now + u64::from(delay.max(1)),
            priority,
        };
        let first = column.ticks.get(&pos).is_none_or(|waits| when < *waits);
        if first {
            column.ticks.insert(pos, when);
            if column.active {
                self.queue.push(Due::new(when, pos));
            }
        }
    }

    /// The next block to wake in this tick.
    pub fn next_due(&mut self) -> Option<BlockPos> {
        while let Some(&Reverse(due)) = self.queue.peek() {
            if due.when.at > self.now {
                return None;
            }
            self.queue.pop();
            let pos = BlockPos::new(due.x, due.y, due.z);
            let column = self.columns.get_mut(&pos.column());
            if let Some(column) = column.filter(|column| column.active)
                && column.ticks.get(&pos) == Some(&due.when)
            {
                column.ticks.remove(&pos);
                return Some(pos);
            }
        }
        None
    }

    /// Whether all columns around this one are loaded, and itself.
    pub fn is_active(&self, pos: ColumnPos) -> bool {
        self.columns.get(&pos).is_some_and(|column| column.active)
    }

    /// A column was loaded, with what was pending when it was put away. The falling blocks among
    /// it are the caller's.
    pub fn load(&mut self, pos: ColumnPos, pending: Option<&Pending>) {
        let column = self.columns.entry(pos).or_default();
        if let Some(pending) = pending {
            column.stored = true;
            self.items.load(&pending.items);
            column.changed.extend(&pending.changed);
            for tick in &pending.ticks {
                let when = When {
                    at: self.now + u64::from(tick.delay),
                    priority: tick.priority,
                };
                column.ticks.insert(tick.pos, when);
            }
        }
    }

    /// All columns around this one are there now.
    pub fn activate(&mut self, pos: ColumnPos) {
        let Some(column) = self.columns.get_mut(&pos).filter(|column| !column.active) else {
            return;
        };
        column.active = true;
        // Sorted, as the order of a set may be another one next time.
        let first = self.changed.len();
        self.changed.extend(column.changed.drain());
        let new = &mut self.changed.make_contiguous()[first..];
        new.sort_unstable_by_key(|pos| (pos.y, pos.z, pos.x));
        let ticks = column.ticks.iter();
        self.queue
            .extend(ticks.map(|(&pos, &when)| Due::new(when, pos)));
    }

    /// A column around this one is gone.
    pub fn deactivate(&mut self, pos: ColumnPos) {
        if let Some(column) = self.columns.get_mut(&pos) {
            column.active = false;
        }
    }

    /// What is pending in a column, for a snapshot of it that is saved.
    pub fn pending(&self, pos: ColumnPos) -> Option<Pending> {
        let column = self.columns.get(&pos)?;
        let mut ticks: Vec<_> = column
            .ticks
            .iter()
            .map(|(&pos, &when)| (when, pos))
            .collect();
        ticks.sort_unstable_by_key(|&(when, pos)| Due::new(when, pos).0);
        let ticks = ticks.into_iter().map(|(when, pos)| PendingTick {
            pos,
            delay: when
                .at
                .saturating_sub(self.now)
                .try_into()
                .unwrap_or(u32::MAX),
            priority: when.priority,
        });
        let queued = self.changed.iter().filter(|place| place.column() == pos);
        let falling = self.falling.iter().filter(|fall| column_of(fall) == pos);
        let mut changed: Vec<_> = column.changed.iter().chain(queued).copied().collect();
        changed.sort_unstable_by_key(|pos| (pos.y, pos.z, pos.x));
        changed.dedup();
        let pending = Pending {
            changed,
            ticks: ticks.collect(),
            falling: falling.copied().collect(),
            items: self.items.in_column(pos).collect(),
        };
        (!pending.is_empty()).then_some(pending)
    }

    /// Whether the disk has to hear of this column again, although no block of it has changed.
    pub fn is_unsaved(&self, pos: ColumnPos) -> bool {
        let Some(column) = self.columns.get(&pos) else {
            return false;
        };
        column.stored
            || !column.ticks.is_empty()
            || !column.changed.is_empty()
            || self.changed.iter().any(|place| place.column() == pos)
            || self.falling.iter().any(|fall| column_of(fall) == pos)
            || self.items.columns().any(|column| column == pos)
    }

    /// Calls `edited` with every column that [`is_unsaved`](Self::is_unsaved).
    pub fn each_unsaved(&self, mut edited: impl FnMut(ColumnPos)) {
        for (&pos, column) in &self.columns {
            if column.stored || !column.ticks.is_empty() || !column.changed.is_empty() {
                edited(pos);
            }
        }
        self.changed.iter().for_each(|pos| edited(pos.column()));
        self.falling.iter().for_each(|fall| edited(column_of(fall)));
        self.items.columns().for_each(edited);
    }

    /// The disk is about to get a snapshot of this column.
    pub fn saved(&mut self, pos: ColumnPos, pending: bool) {
        if let Some(column) = self.columns.get_mut(&pos) {
            column.stored = pending;
        }
    }

    /// Forgets a column that is dropped. [`Self::pending`] says what goes with it.
    pub fn put_away(&mut self, pos: ColumnPos) {
        self.columns.remove(&pos);
        self.changed.retain(|place| place.column() != pos);
        self.falling.retain(|fall| column_of(fall) != pos);
        self.items.put_away(pos);
    }

    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        let of = |column: &Waiting| column.ticks.len() + column.changed.len();
        self.changed.len() + self.columns.values().map(of).sum::<usize>()
    }
}

/// Blocks fall straight down, so they stay in their column.
pub(crate) fn column_of(fall: &PendingFall) -> ColumnPos {
    BlockPos::containing(fall.position).column()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: ColumnPos = ColumnPos { x: 0, z: 0 };

    fn at(x: i32) -> BlockPos {
        BlockPos::new(x, 64, 0)
    }

    fn active() -> Updates {
        let mut updates = Updates::default();
        updates.load(HOME, None);
        updates.activate(HOME);
        updates
    }

    fn drain(updates: &mut Updates) -> Vec<BlockPos> {
        std::iter::from_fn(|| updates.next_due()).collect()
    }

    #[test]
    fn blocks_are_woken_by_time_then_priority_then_place() {
        // The same requests in every order.
        let asked = [(5, 1, 0), (3, 2, 1), (1, 2, 0), (2, 2, 0), (4, 1, 1)];
        for first in 0..asked.len() {
            let mut updates = active();
            for i in 0..asked.len() {
                let (x, delay, priority) = asked[(first + i) % asked.len()];
                updates.schedule(at(x), delay, priority);
            }
            assert_eq!(drain(&mut updates), []);
            updates.advance();
            assert_eq!(drain(&mut updates), [at(5), at(4)]);
            updates.advance();
            assert_eq!(drain(&mut updates), [at(1), at(2), at(3)]);
            assert_eq!(updates.waiting(), 0);
        }
    }

    #[test]
    fn a_place_waits_for_the_first_of_what_it_was_asked_for() {
        let mut updates = active();
        updates.schedule(at(1), 3, 0);
        updates.schedule(at(1), 1, 0);
        updates.schedule(at(1), 2, 0);
        let mut woken = Vec::new();
        for tick in 1..6 {
            updates.advance();
            woken.extend(drain(&mut updates).into_iter().map(|pos| (tick, pos)));
        }
        assert_eq!(woken, [(1, at(1))]);
    }

    #[test]
    fn what_is_not_done_in_a_tick_comes_first_in_the_next() {
        let mut updates = active();
        updates.schedule(at(3), 1, 1);
        updates.schedule(at(4), 1, 1);
        updates.advance();
        assert_eq!(updates.next_due(), Some(at(3)));
        updates.schedule(at(1), 1, 0);
        updates.advance();
        assert_eq!(drain(&mut updates), [at(4), at(1)]);
    }

    #[test]
    fn nothing_happens_or_is_lost_while_a_neighbour_is_missing() {
        let mut updates = active();
        updates.schedule(at(1), 1, 0);
        updates.changed(at(2));
        updates.deactivate(HOME);
        updates.schedule(at(3), 1, 0);
        for _ in 0..5 {
            updates.advance();
            assert_eq!(updates.next_due(), None);
            assert_eq!(updates.next_changed(), None);
        }
        updates.activate(HOME);
        assert_eq!(updates.next_changed(), Some(at(2)));
        assert_eq!(updates.next_changed(), None);
        assert_eq!(drain(&mut updates), [at(1), at(3)]);
        assert_eq!(updates.waiting(), 0);
    }

    #[test]
    fn what_is_pending_goes_and_comes_with_the_column() {
        let mut updates = active();
        for _ in 0..100 {
            updates.advance();
        }
        updates.schedule(at(1), 7, 1);
        updates.schedule(at(2), 3, 0);
        updates.changed(at(9));
        updates.changed(BlockPos::new(-1, 64, 0));
        updates.falling.push(PendingFall {
            state: outcrop_types::BlockState(3),
            position: glam::DVec3::new(4.5, 70.0, 4.5),
            speed: -2.0,
        });
        let pending = updates.pending(HOME).unwrap();
        assert!(updates.is_unsaved(HOME));
        updates.put_away(HOME);
        assert_eq!(updates.pending(HOME), None);
        assert!(updates.falling.is_empty());
        assert_eq!(pending.changed, [at(9)]);
        assert_eq!(pending.falling.len(), 1);
        let ticks: Vec<_> = pending.ticks.iter().map(|t| (t.pos, t.delay)).collect();
        assert_eq!(ticks, [(at(2), 3), (at(1), 7)]);

        let mut later = Updates::default();
        later.load(HOME, Some(&pending));
        // The disk still has it, so it has to hear when all is done.
        assert!(later.is_unsaved(HOME));
        later.activate(HOME);
        assert_eq!(later.next_changed(), Some(at(9)));
        for tick in 1..=7 {
            later.advance();
            let expected: &[_] = match tick {
                3 => &[at(2)],
                7 => &[at(1)],
                _ => &[],
            };
            assert_eq!(drain(&mut later), expected, "tick {tick}");
        }
        assert_eq!(later.pending(HOME), None);
        assert!(later.is_unsaved(HOME));
        later.saved(HOME, false);
        assert!(!later.is_unsaved(HOME));
    }
}
