//! Which sounds play when more want to than may.

/// The most sounds that play at once, loops included.
pub const MAX_VOICES: usize = 48;

#[derive(Debug)]
struct Entry<V> {
    voice: V,
    /// How loud it is heard, from 0.
    audibility: f32,
    /// The order of arrival.
    number: u64,
}

/// The sounds that are playing once.
#[derive(Debug)]
pub struct Voices<V> {
    entries: Vec<Entry<V>>,
    count: u64,
}

impl<V> Voices<V> {
    pub fn new() -> Self {
        Self {
            entries: Vec::with_capacity(MAX_VOICES),
            count: 0,
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Takes in a voice that will be heard at `audibility`, keeping to `limit` voices. The one
    /// that is heard least makes room, and of those that are alike, the oldest. It is returned,
    /// to be stopped. A newcomer that is heard less than all of them is not taken in: then `make`
    /// is not called.
    pub fn admit(
        &mut self,
        audibility: f32,
        limit: usize,
        make: impl FnOnce() -> Option<V>,
    ) -> Option<V> {
        let full = self.entries.len() >= limit;
        let quietest = self.quietest();
        let out = match (full, quietest) {
            (true, Some(i)) if self.entries[i].audibility <= audibility => Some(i),
            (true, _) => return None,
            (false, _) => None,
        };
        let voice = make()?;
        let out = out.map(|i| self.entries.swap_remove(i).voice);
        self.count += 1;
        self.entries.push(Entry {
            voice,
            audibility,
            number: self.count,
        });
        out
    }

    /// Takes out the quietest voice if there are more than `limit`.
    pub fn over(&mut self, limit: usize) -> Option<V> {
        let i = self.quietest().filter(|_| self.entries.len() > limit)?;
        Some(self.entries.swap_remove(i).voice)
    }

    fn quietest(&self) -> Option<usize> {
        let order = |a: &Entry<V>, b: &Entry<V>| {
            (a.audibility.total_cmp(&b.audibility)).then(a.number.cmp(&b.number))
        };
        (0..self.entries.len()).min_by(|&a, &b| order(&self.entries[a], &self.entries[b]))
    }

    /// Forgets the voices that `keep` says are over.
    pub fn retain(&mut self, keep: impl Fn(&V) -> bool) {
        self.entries.retain(|entry| keep(&entry.voice));
    }

    /// Goes through the voices; `update` returns how loud each is heard now.
    pub fn update(&mut self, mut update: impl FnMut(&mut V) -> f32) {
        for entry in &mut self.entries {
            entry.audibility = update(&mut entry.voice);
        }
    }

    #[cfg(test)]
    pub fn iter(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|entry| &entry.voice)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn kept(voices: &Voices<u32>) -> Vec<u32> {
        let mut kept: Vec<_> = voices.iter().copied().collect();
        kept.sort_unstable();
        kept
    }

    #[test]
    fn the_least_audible_makes_room_and_a_quieter_one_gets_none() {
        let mut voices = Voices::new();
        for (voice, audibility) in [(1, 0.5), (2, 0.2), (3, 0.9)] {
            assert_eq!(voices.admit(audibility, 3, || Some(voice)), None);
        }
        // Quieter than all: not even made.
        assert_eq!(voices.admit(0.1, 3, || panic!("made")), None);
        assert_eq!(voices.admit(0.3, 3, || Some(4)), Some(2));
        // As loud as the quietest: the newer one is wanted.
        assert_eq!(voices.admit(0.3, 3, || Some(5)), Some(4));
        assert_eq!(kept(&voices), [1, 3, 5]);
        // What cannot be made takes no one's place.
        assert_eq!(voices.admit(1.0, 3, || None), None);
        assert_eq!(kept(&voices), [1, 3, 5]);
        assert_eq!(voices.over(2), Some(5));
        assert_eq!(voices.over(2), None);
        voices.retain(|voice| *voice != 3);
        assert_eq!(kept(&voices), [1]);
    }

    #[test]
    fn with_no_room_at_all_nothing_is_taken() {
        let mut voices = Voices::new();
        assert_eq!(voices.admit(1.0, 0, || Some(1)), None);
        assert_eq!(voices.len(), 0);
    }

    proptest! {
        /// Against the plain rule: the loudest `limit` of all, and of equals the newest.
        #[test]
        fn keeps_the_most_audible(
            loudness in prop::collection::vec(0u8..6, 0..200), limit in 1usize..MAX_VOICES + 1,
        ) {
            let mut voices = Voices::new();
            let mut reference: Vec<(u8, u32)> = Vec::new();
            for (i, &loud) in loudness.iter().enumerate() {
                let voice = i as u32;
                voices.admit(f32::from(loud), limit, || Some(voice));
                reference.push((loud, voice));
                reference.sort_unstable();
                if reference.len() > limit {
                    reference.remove(0);
                }
                prop_assert!(voices.len() <= limit);
            }
            let mut expected: Vec<_> = reference.iter().map(|&(_, voice)| voice).collect();
            expected.sort_unstable();
            prop_assert_eq!(kept(&voices), expected);
        }
    }
}
