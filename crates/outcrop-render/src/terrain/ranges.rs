use std::ops::Range;

/// Hands out ranges of a buffer, first fit. Knows nothing of the buffer itself.
///
/// The low end fills first, so a world that shrinks leaves the free space in one piece.
#[derive(Debug)]
pub(crate) struct Ranges {
    len: u32,
    /// Sorted. None is empty and no two touch.
    free: Vec<Range<u32>>,
}

impl Ranges {
    pub fn new(len: u32) -> Self {
        Self {
            len,
            free: Vec::from_iter((len > 0).then_some(0..len)),
        }
    }

    /// Free and taken together.
    pub fn len(&self) -> u32 {
        self.len
    }

    /// The start of `count` free places in a row, which are then taken.
    pub fn allocate(&mut self, count: u32) -> Option<u32> {
        let i = self
            .free
            .iter()
            .position(|range| range.end - range.start >= count)?;
        let range = &mut self.free[i];
        let start = range.start;
        range.start += count;
        if range.start == range.end {
            self.free.remove(i);
        }
        Some(start)
    }

    /// The same, but makes the buffer longer if there is no room, at least twice as long.
    pub fn allocate_or_grow(&mut self, count: u32) -> u32 {
        loop {
            if let Some(start) = self.allocate(count) {
                return start;
            }
            let more = self.len.max(count);
            self.len += more;
            self.free(self.len - more, more);
        }
    }

    /// Gives back what [`Self::allocate`] returned.
    pub fn free(&mut self, start: u32, count: u32) {
        if count == 0 {
            return;
        }
        let end = start + count;
        let i = self.free.partition_point(|range| range.start < start);
        let after = self.free.get(i).map(|range| range.start);
        let before = i.checked_sub(1).map(|b| self.free[b].end);
        debug_assert!(before.is_none_or(|before| before <= start), "freed twice");
        debug_assert!(after.is_none_or(|after| end <= after), "freed twice");
        match (before == Some(start), after == Some(end)) {
            (true, true) => {
                self.free[i - 1].end = self.free[i].end;
                self.free.remove(i);
            }
            (true, false) => self.free[i - 1].end = end,
            (false, true) => self.free[i].start = start,
            (false, false) => self.free.insert(i, start..end),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const LEN: u32 = 200;

    proptest! {
        /// Against a list that says for each place whether it is taken.
        #[test]
        fn ranges_never_overlap_and_everything_freed_is_reused(
            steps in prop::collection::vec((any::<bool>(), 1_u32..40, any::<prop::sample::Index>()), 1..200),
        ) {
            let mut ranges = Ranges::new(LEN);
            let mut taken = [false; LEN as usize];
            let mut held = Vec::new();
            for (give_back, count, which) in steps {
                if give_back && !held.is_empty() {
                    let (start, count) = held.swap_remove(which.index(held.len()));
                    ranges.free(start, count);
                    taken[start as usize..(start + count) as usize].fill(false);
                } else {
                    let fits = taken.windows(count as usize).position(|w| w.iter().all(|t| !t));
                    let start = ranges.allocate(count);
                    // The first place where it fits, and none only if there is none.
                    prop_assert_eq!(start, fits.map(|at| at as u32));
                    if let Some(start) = start {
                        taken[start as usize..(start + count) as usize].fill(true);
                        held.push((start, count));
                    }
                }
                let free: u32 = ranges.free.iter().map(|r| r.end - r.start).sum();
                prop_assert_eq!(free as usize, taken.iter().filter(|t| !**t).count());
                prop_assert!(ranges.free.windows(2).all(|w| w[0].end < w[1].start));
            }
            for (start, count) in held {
                ranges.free(start, count);
            }
            prop_assert_eq!(ranges.allocate(LEN), Some(0), "all in one piece again");
        }
    }

    #[test]
    fn growing_keeps_what_is_taken() {
        let mut ranges = Ranges::new(10);
        assert_eq!(ranges.allocate_or_grow(6), 0);
        assert_eq!(ranges.allocate_or_grow(6), 6);
        assert_eq!(ranges.len(), 20);
        assert_eq!(ranges.allocate_or_grow(100), 12);
        assert!(ranges.len() >= 112);
        ranges.free(0, 6);
        assert_eq!(ranges.allocate_or_grow(6), 0);
    }

    #[test]
    fn nothing_fits_in_an_empty_buffer() {
        assert_eq!(Ranges::new(0).allocate(1), None);
    }
}
