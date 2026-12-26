//! How far the player sees, and what that takes.

use outcrop_render::Fog;
use outcrop_types::{ColumnPos, SECTION_SIZE};

pub const MIN_VIEW_DISTANCE: u8 = 2;
/// Servers send columns up to 32 away.
pub const MAX_VIEW_DISTANCE: u8 = 32 - SURPLUS;

/// Columns to ask for beyond the view distance. A section needs its neighbours to be meshed, so
/// the columns at the rim of what the server sends never are. One more would leave gaps within
/// the view distance along the diagonals.
const SURPLUS: u8 = 2;

/// Blocks between where fog ends and where the world may end. At a border between columns the
/// player is ahead of the server, and of the workers that mesh what it sends.
const HASTE: f32 = 16.0;

/// Where fog begins, as a share of where it ends.
const FOG_START: f32 = 0.65;

/// In columns: every section within this distance of the player's column is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewDistance(u8);

impl ViewDistance {
    /// Brought into the range from [`MIN_VIEW_DISTANCE`] to [`MAX_VIEW_DISTANCE`].
    pub fn new(columns: u8) -> Self {
        Self(columns.clamp(MIN_VIEW_DISTANCE, MAX_VIEW_DISTANCE))
    }

    pub fn columns(self) -> u8 {
        self.0
    }

    /// What to ask the server for.
    pub fn requested(self) -> u8 {
        self.0 + SURPLUS
    }

    /// Whether the server sends a column at this offset from the player's.
    fn sends(self, dx: i32, dz: i32) -> bool {
        let radius = i64::from(self.requested());
        ColumnPos::new(dx, dz).distance_squared(ColumnPos::default()) <= radius * radius
    }

    /// All columns that the server sends to a player in `center`.
    pub fn sent(self, center: ColumnPos) -> impl Iterator<Item = ColumnPos> {
        let radius = i32::from(self.requested());
        let row = move |dz| (-radius..=radius).map(move |dx| (dx, dz));
        (-radius..=radius)
            .flat_map(row)
            .filter(move |&(dx, dz)| self.sends(dx, dz))
            .map(move |(dx, dz)| center.offset(dx, dz))
    }

    /// The least distance in blocks, seen from anywhere in the player's column, to a column that
    /// is not drawn even when everything has arrived.
    pub fn edge(self) -> f32 {
        let drawn =
            |dx: i32, dz: i32| (-1..=1).all(|z| (-1..=1).all(|x| self.sends(dx + x, dz + z)));
        let radius = i32::from(self.requested()) + 1;
        // One quarter of the circle stands for all.
        let columns = (0..=radius).flat_map(|dz| (0..=radius).map(move |dx| (dx, dz)));
        let nearest = columns
            .filter(|&(dx, dz)| !drawn(dx, dz))
            // From the nearest corner of the player's column to that of the other.
            .map(|(dx, dz)| (dx - 1).max(0).pow(2) + (dz - 1).max(0).pow(2))
            .min();
        (nearest.unwrap_or_default() as f32).sqrt() * SECTION_SIZE as f32
    }

    /// Fog that hides where the world ends.
    pub fn fog(self) -> Fog {
        let end = self.edge() - HASTE;
        Fog {
            start: end * FOG_START,
            end,
            ..Fog::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_within_the_view_distance_can_be_meshed() {
        for columns in MIN_VIEW_DISTANCE..=MAX_VIEW_DISTANCE {
            let view = ViewDistance::new(columns);
            assert!(view.requested() <= outcrop_sim::MAX_VIEW_DISTANCE);
            let radius = i32::from(columns);
            for dz in -radius..=radius {
                for dx in -radius..=radius {
                    if dx * dx + dz * dz <= radius * radius {
                        let around = (-1..=1).flat_map(|z| (-1..=1).map(move |x| (x, z)));
                        for (x, z) in around {
                            assert!(view.sends(dx + x, dz + z), "{columns}: {dx} {dz}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn fog_ends_before_the_world_does() {
        for columns in MIN_VIEW_DISTANCE..=MAX_VIEW_DISTANCE {
            let view = ViewDistance::new(columns);
            let fog = view.fog();
            assert!(0.0 < fog.start && fog.start < fog.end && fog.end < view.edge());
        }
        // The numbers in PR-109.
        let view = ViewDistance::new(16);
        assert_eq!(view.sent(ColumnPos::new(5, -9)).count(), 1009);
        assert!((view.edge() - 488.5).abs() < 1.0, "{}", view.edge());
    }

    #[test]
    fn odd_wishes_are_brought_into_range() {
        assert_eq!(ViewDistance::new(0).columns(), MIN_VIEW_DISTANCE);
        assert_eq!(ViewDistance::new(255).columns(), MAX_VIEW_DISTANCE);
    }
}
