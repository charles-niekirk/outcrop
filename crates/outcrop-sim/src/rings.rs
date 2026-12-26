//! Which columns lie within a distance, nearest first.

use std::sync::LazyLock;

use outcrop_types::ColumnPos;

use crate::view::MAX_VIEW_DISTANCE;

/// All columns that any ticket at the origin [`needs`](Ticket::needs), nearest first. Those within
/// a distance are the start of the list.
static OFFSETS: LazyLock<Vec<ColumnPos>> = LazyLock::new(|| {
    let max = i32::from(MAX_VIEW_DISTANCE);
    let side = -max - 1..=max + 1;
    let mut offsets: Vec<_> = (side.clone())
        .flat_map(|z| side.clone().map(move |x| ColumnPos::new(x, z)))
        .filter(|&pos| Ticket::new(ColumnPos::default(), max).needs(pos, 0))
        .collect();
    offsets.sort_by_key(|&pos| pos.distance_squared(ColumnPos::default()));
    offsets
});

/// Asks for all columns within a circle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticket {
    pub center: ColumnPos,
    /// In columns, at most [`MAX_VIEW_DISTANCE`].
    pub radius: i32,
}

impl Ticket {
    pub fn new(center: ColumnPos, radius: i32) -> Self {
        Self { center, radius }
    }

    /// Whether a column is at most `radius + margin` away.
    pub fn covers(&self, pos: ColumnPos, margin: i32) -> bool {
        let radius = i64::from(self.radius + margin);
        pos.distance_squared(self.center) <= radius * radius
    }

    /// Whether a column or one of the 8 around it is [covered](Self::covers): light needs the
    /// neighbours, so these have to be loaded.
    pub fn needs(&self, pos: ColumnPos, margin: i32) -> bool {
        // The one of the 9 that is nearest to the centre.
        let nearer = |p: i32, center: i32| p - (p - center).signum();
        let nearest = ColumnPos::new(nearer(pos.x, self.center.x), nearer(pos.z, self.center.z));
        self.covers(nearest, margin)
    }

    /// The columns within the radius, nearest first.
    pub fn columns(self) -> impl Iterator<Item = ColumnPos> {
        self.within(self.radius)
    }

    /// The columns that it [`needs`](Self::needs), nearest first.
    pub fn needed(self) -> impl Iterator<Item = ColumnPos> {
        // A diagonal step is shorter than two.
        self.within(self.radius + 2)
            .filter(move |&pos| self.needs(pos, 0))
    }

    fn within(self, radius: i32) -> impl Iterator<Item = ColumnPos> {
        let radius = i64::from(radius);
        let count = OFFSETS.partition_point(|&offset| {
            offset.distance_squared(ColumnPos::default()) <= radius * radius
        });
        let offsets = &OFFSETS[..count];
        offsets
            .iter()
            .map(move |offset| self.center.offset(offset.x, offset.z))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_all_that_are_covered_nearest_first() {
        for radius in [0, 1, 7, i32::from(MAX_VIEW_DISTANCE)] {
            let ticket = Ticket::new(ColumnPos::new(-3, 900), radius);
            let columns: Vec<_> = ticket.columns().collect();
            assert_eq!(columns[0], ticket.center);
            assert!(columns.is_sorted_by_key(|pos| pos.distance_squared(ticket.center)));
            let mut expected = 0;
            for dz in -40..=40 {
                for dx in -40..=40 {
                    let pos = ticket.center.offset(dx, dz);
                    let inside = dx * dx + dz * dz <= radius * radius;
                    assert_eq!(ticket.covers(pos, 0), inside);
                    expected += usize::from(inside);
                }
            }
            assert_eq!(columns.len(), expected);
        }
    }

    #[test]
    fn what_is_needed_is_what_is_covered_and_all_around_it() {
        for radius in [0, 1, 7, i32::from(MAX_VIEW_DISTANCE)] {
            let ticket = Ticket::new(ColumnPos::new(-3, 900), radius);
            let needed: Vec<_> = ticket.needed().collect();
            assert!(needed.is_sorted_by_key(|pos| pos.distance_squared(ticket.center)));
            let mut expected = 0;
            for dz in -40..=40 {
                for dx in -40..=40 {
                    let pos = ticket.center.offset(dx, dz);
                    let mut around = (0..9).map(|i| pos.offset(i % 3 - 1, i / 3 - 1));
                    let needs = around.any(|pos| ticket.covers(pos, 0));
                    assert_eq!(ticket.needs(pos, 0), needs);
                    expected += usize::from(needs);
                }
            }
            assert_eq!(needed.len(), expected);
        }
    }
}
