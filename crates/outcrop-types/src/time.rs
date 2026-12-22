use serde::{Deserialize, Serialize};

pub const TICKS_PER_SECOND: u32 = 20;
pub const TICK_SECONDS: f64 = 1.0 / TICKS_PER_SECOND as f64;
/// Length of a day: 20 minutes.
pub const DAY_TICKS: u64 = 24_000;

/// Ticks since the world was created. Tick 0 is sunrise.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct WorldTime(pub u64);

impl WorldTime {
    #[inline]
    pub const fn day(self) -> u64 {
        self.0 / DAY_TICKS
    }

    #[inline]
    pub const fn tick_of_day(self) -> u64 {
        self.0 % DAY_TICKS
    }

    /// Fraction of the day: 0.0 sunrise, 0.25 noon, 0.5 sunset, 0.75 midnight.
    #[inline]
    pub fn day_fraction(self) -> f32 {
        self.tick_of_day() as f32 / DAY_TICKS as f32
    }
}
