//! When ticks are due, and how long they take.

use std::time::{Duration, Instant};

use outcrop_types::TICKS_PER_SECOND;

pub(crate) const TICK: Duration = Duration::from_nanos(1_000_000_000 / TICKS_PER_SECOND as u64);

/// More ticks than this at once would make a slow server even later.
const MAX_CATCH_UP: u32 = 5;

/// The time of the last minute.
const WINDOW: usize = 60 * TICKS_PER_SECOND as usize;

/// Decides how many ticks to run. Knows no clock of its own, so tests can make up the time.
#[derive(Debug)]
pub(crate) struct TickClock {
    next: Instant,
}

/// What to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Due {
    pub run: u32,
    /// Ticks that will never run: the world stands still for that time.
    pub dropped: u64,
}

impl TickClock {
    pub fn new(now: Instant) -> Self {
        Self { next: now }
    }

    /// When the next tick is due.
    pub fn next(&self) -> Instant {
        self.next
    }

    pub fn due(&mut self, now: Instant) -> Due {
        let Some(late) = now.checked_duration_since(self.next) else {
            return Due { run: 0, dropped: 0 };
        };
        // The tick at `next` itself, and one for each whole tick since.
        let due = late.as_nanos() / TICK.as_nanos() + 1;
        let run = due.min(u128::from(MAX_CATCH_UP)) as u32;
        // Keeps the rhythm: the next tick is always a whole number of ticks after the first.
        let past = late.as_nanos() % TICK.as_nanos();
        self.next = now - Duration::from_nanos(past as u64) + TICK;
        Due {
            run,
            dropped: (due - u128::from(run)) as u64,
        }
    }
}

/// How long ticks take. The times cover the last minute.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickStats {
    /// Ticks since the start.
    pub ticks: u64,
    /// Ticks since the start that never ran because the server was too late.
    pub dropped: u64,
    pub p50: Duration,
    pub p99: Duration,
    pub max: Duration,
}

/// The times of the last [`WINDOW`] ticks.
#[derive(Debug)]
pub(crate) struct TickTimes {
    times: Vec<Duration>,
    ticks: u64,
    scratch: Vec<Duration>,
}

impl TickTimes {
    pub fn new() -> Self {
        Self {
            times: Vec::with_capacity(WINDOW),
            ticks: 0,
            scratch: Vec::with_capacity(WINDOW),
        }
    }

    pub fn record(&mut self, time: Duration) {
        if self.times.len() < WINDOW {
            self.times.push(time);
        } else {
            self.times[(self.ticks % WINDOW as u64) as usize] = time;
        }
        self.ticks += 1;
    }

    /// Sorts the window, which takes a few microseconds.
    pub fn stats(&mut self) -> TickStats {
        self.scratch.clone_from(&self.times);
        self.scratch.sort_unstable();
        let sorted = &self.scratch;
        // The smallest time that at least this share of the ticks stayed within.
        let percentile = |percent: usize| {
            let rank = (sorted.len() * percent).div_ceil(100);
            sorted.get(rank.saturating_sub(1)).copied()
        };
        TickStats {
            ticks: self.ticks,
            dropped: 0,
            p50: percentile(50).unwrap_or_default(),
            p99: percentile(99).unwrap_or_default(),
            max: percentile(100).unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_keep_their_rhythm() {
        let start = Instant::now();
        let mut clock = TickClock::new(start);
        let one = Due { run: 1, dropped: 0 };
        assert_eq!(clock.due(start), one);
        assert_eq!(clock.next(), start + TICK);
        // Too early.
        assert_eq!(clock.due(start + TICK / 2), Due { run: 0, dropped: 0 });
        // Waking up late does not move the following tick.
        assert_eq!(clock.due(start + TICK * 3 / 2), one);
        assert_eq!(clock.next(), start + TICK * 2);
    }

    #[test]
    fn catches_up_five_ticks_and_drops_the_rest() {
        let start = Instant::now();
        let mut clock = TickClock::new(start);
        clock.due(start);
        // Ticks 1 to 5 are due.
        let due = clock.due(start + TICK * 5 + TICK / 3);
        assert_eq!(due, Due { run: 5, dropped: 0 });
        assert_eq!(clock.next(), start + TICK * 6);
        // Ticks 6 to 105 are due.
        let due = clock.due(start + TICK * 105 + TICK / 3);
        let expected = Due {
            run: 5,
            dropped: 95,
        };
        assert_eq!(due, expected);
        assert_eq!(clock.next(), start + TICK * 106);
    }

    #[test]
    fn percentiles_of_the_last_minute() {
        let ms = Duration::from_millis;
        let mut times = TickTimes::new();
        assert_eq!(times.stats(), TickStats::default());
        times.record(ms(7));
        let stats = times.stats();
        assert_eq!((stats.p50, stats.p99, stats.max), (ms(7), ms(7), ms(7)));

        // Old times leave the window, so the 7 ms and these do not count any more.
        for _ in 0..WINDOW {
            times.record(ms(900));
        }
        for i in 0..WINDOW as u64 {
            times.record(ms(i % 100 + 1));
        }
        let stats = times.stats();
        assert_eq!((stats.p50, stats.p99, stats.max), (ms(50), ms(99), ms(100)));
        assert_eq!(stats.ticks, 1 + 2 * WINDOW as u64);
    }
}
