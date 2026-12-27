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

/// How much of the sky's light there is at `time`: 1.0 by day, [`NIGHT_DAYLIGHT`] at night, smooth
/// at dawn and dusk. The sky light of a block is this much of what it is by day.
///
/// The client darkens the world with it, and whatever in the server cares about darkness asks it
/// too, so both see the same night.
pub fn daylight(time: WorldTime) -> f32 {
    daylight_at(time.day_fraction())
}

/// [`daylight`] of the light's own, at a fraction of the day as [`WorldTime::day_fraction`] gives
/// it, for a clock that runs between ticks. Anything outside 0 to 1 counts as its fraction.
pub fn daylight_at(day_fraction: f32) -> f32 {
    let fraction = day_fraction - day_fraction.floor();
    // How far into the day, in days: positive by day, at most a quarter, and negative at night.
    let into_day = if fraction < 0.25 {
        fraction
    } else if fraction < 0.75 {
        0.5 - fraction
    } else {
        fraction - 1.0
    };
    let t = ((into_day - DAWN_STARTS) / (DAWN_ENDS - DAWN_STARTS)).clamp(0.0, 1.0);
    // Smooth at both ends. Only `+ - * /`, so that every machine gets the same.
    let t = t * t * (3.0 - 2.0 * t);
    NIGHT_DAYLIGHT + (1.0 - NIGHT_DAYLIGHT) * t
}

/// [`daylight`] at night.
pub const NIGHT_DAYLIGHT: f32 = 0.2;
/// Where dawn begins and ends, in days after sunrise. Dusk mirrors it around sunset.
const DAWN_STARTS: f32 = -0.04;
const DAWN_ENDS: f32 = 0.05;

#[cfg(test)]
mod tests {
    use super::*;

    fn at(tick: u64) -> f32 {
        daylight(WorldTime(tick))
    }

    #[test]
    fn days_are_bright_and_nights_dim() {
        for noon in [6_000, 6_000 + 3 * DAY_TICKS] {
            assert_eq!(at(noon), 1.0);
        }
        assert_eq!(at(18_000), NIGHT_DAYLIGHT);
        // Sunrise and sunset are half way, and alike.
        assert!((0.4..0.8).contains(&at(0)));
        assert!((at(0) - at(12_000)).abs() < 1e-5);
    }

    #[test]
    fn it_changes_smoothly_all_day_and_round_the_end_of_it() {
        let mut last = at(DAY_TICKS - 1);
        for tick in 0..2 * DAY_TICKS {
            let now = at(tick);
            assert!((NIGHT_DAYLIGHT..=1.0).contains(&now), "{tick}: {now}");
            // Dawn takes about 2,000 ticks to go all the way.
            assert!((now - last).abs() < 0.001, "{tick}: {last} to {now}");
            last = now;
        }
    }

    #[test]
    fn a_fraction_of_any_size_counts_as_its_part() {
        assert_eq!(daylight_at(1.25), daylight_at(0.25));
        assert_eq!(daylight_at(-0.25), daylight_at(0.75));
    }
}
