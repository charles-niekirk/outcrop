//! The world's time as the client shows it. The server says it once a second; in between the
//! clock runs on by itself, and it takes up what it hears without a jump.

use outcrop_types::{DAY_TICKS, TICKS_PER_SECOND, WorldTime};

/// Further off than this, in ticks, the clock jumps to what it hears: five seconds, which would
/// take too long to catch up. It gets that far behind while no frames are drawn, as behind a
/// hidden window. The server then says the time again as soon as it is read, and the jump shows
/// in the first few frames back.
const SNAP: f64 = 100.0;
/// Share of what the clock is off by that it makes up each second.
const CATCH_UP: f64 = 1.0;
/// While catching up, the clock runs between this much slower and faster than usual.
const BEND: f64 = 0.5;

/// Runs a little ahead or behind for a while, but never backwards unless it jumps.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Clock {
    /// What is shown.
    ticks: f64,
    /// What has to be made up, in ticks.
    behind: f64,
}

impl Clock {
    pub fn set(&mut self, time: WorldTime) {
        self.ticks = time.0 as f64;
        self.behind = 0.0;
    }

    /// Takes in what the server says the time is.
    pub fn hear(&mut self, time: WorldTime) {
        let behind = time.0 as f64 - self.ticks;
        if behind.abs() > SNAP {
            self.set(time);
        } else {
            self.behind = behind;
        }
    }

    /// `dt` seconds have passed.
    pub fn advance(&mut self, dt: f64) {
        let usual = dt.max(0.0) * f64::from(TICKS_PER_SECOND);
        let share = (CATCH_UP * dt).clamp(0.0, 1.0);
        let extra = (self.behind * share).clamp(-BEND * usual, BEND * usual);
        self.behind -= extra;
        self.ticks += usual + extra;
    }

    pub fn time(&self) -> WorldTime {
        // Saturates, and counts anything below zero as zero.
        WorldTime(self.ticks as u64)
    }

    /// The fraction of the day, as [`WorldTime::day_fraction`], but not in steps of a tick.
    pub fn day_fraction(&self) -> f32 {
        (self.ticks.rem_euclid(DAY_TICKS as f64) / DAY_TICKS as f64) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f64 = 1.0 / 60.0;
    const USUAL: f64 = FRAME * TICKS_PER_SECOND as f64;

    #[test]
    fn it_runs_on_between_the_words_of_the_server() {
        let mut clock = Clock::default();
        clock.set(WorldTime(1000));
        for _ in 0..60 {
            clock.advance(FRAME);
        }
        assert!((clock.ticks - 1020.0).abs() < 1e-6, "{}", clock.ticks);
        assert_eq!(clock.day_fraction(), (clock.ticks / 24_000.0) as f32);
    }

    /// Words that come once a second, sometimes late and sometimes early, never make the clock
    /// stop, go back or leap.
    #[test]
    fn late_and_early_words_cause_no_jump() {
        let mut clock = Clock::default();
        clock.set(WorldTime(0));
        let late = [0.0, 3.0, -2.0, 5.0, 40.0, -60.0, 0.0, 1.0, -1.0, 90.0];
        let mut server = 0.0;
        let mut last = clock.ticks;
        for i in 0..late.len() * 60 {
            server += USUAL;
            if i % 60 == 59 {
                clock.hear(WorldTime((server + late[i / 60]) as u64));
            }
            clock.advance(FRAME);
            let step = clock.ticks - last;
            assert!(
                (USUAL * (1.0 - BEND) - 1e-9..=USUAL * (1.0 + BEND) + 1e-9).contains(&step),
                "frame {i} stepped {step}"
            );
            last = clock.ticks;
        }
    }

    #[test]
    fn it_catches_up_and_stays() {
        let mut clock = Clock::default();
        clock.set(WorldTime(500));
        clock.hear(WorldTime(560));
        for _ in 0..600 {
            clock.advance(FRAME);
        }
        // Ten seconds on from 560.
        assert!((clock.ticks - 760.0).abs() < 0.1, "{}", clock.ticks);
    }

    #[test]
    fn what_is_far_off_is_taken_at_once() {
        let mut clock = Clock::default();
        clock.set(WorldTime(500));
        for time in [5_000, 100, 24_000 * 3 + 7] {
            clock.hear(WorldTime(time));
            assert_eq!(clock.time(), WorldTime(time));
        }
        clock.hear(WorldTime(u64::MAX));
        clock.advance(FRAME);
        assert!(clock.day_fraction() < 1.0);
    }
}
