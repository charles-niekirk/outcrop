use std::fmt;

use outcrop_types::BlockState;
use serde::{
    Deserialize, Deserializer,
    de::{Error, SeqAccess, Visitor},
};

/// Up to 256 distinct block states, numbered in the order they were added.
#[derive(Clone, Debug, Default)]
pub(crate) struct Palette {
    states: Vec<BlockState>,
    /// The indices of `states`, sorted by state, so that finding one is a binary search. Plain
    /// bytes instead of a hash map keep cloning a section a memcpy.
    sorted: Vec<u8>,
}

impl Palette {
    pub const MAX: usize = 256;

    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn states(&self) -> &[BlockState] {
        &self.states
    }

    /// The index of a state, or the place to [`insert`](Self::insert) it.
    #[inline]
    pub fn find(&self, state: BlockState) -> Result<u8, usize> {
        self.sorted
            .binary_search_by_key(&state, |&i| self.states[usize::from(i)])
            .map(|at| self.sorted[at])
    }

    /// Adds a state at the place [`find`](Self::find) gave, and returns its index. There must be
    /// fewer than [`MAX`](Self::MAX) states.
    pub fn insert(&mut self, at: usize, state: BlockState) -> u8 {
        assert!(self.states.len() < Self::MAX);
        let index = self.states.len() as u8;
        self.states.push(state);
        self.sorted.insert(at, index);
        index
    }

    /// The states by index, filled up with air.
    pub fn table(&self) -> [BlockState; Self::MAX] {
        let mut table = [BlockState::AIR; Self::MAX];
        table[..self.states.len()].copy_from_slice(&self.states);
        table
    }

    pub fn heap_bytes(&self) -> usize {
        self.states.capacity() * size_of::<BlockState>() + self.sorted.capacity()
    }
}

impl FromIterator<BlockState> for Palette {
    /// Repeated states are added once. There must be at most [`MAX`](Self::MAX) distinct ones.
    fn from_iter<I: IntoIterator<Item = BlockState>>(states: I) -> Self {
        let mut palette = Self::default();
        for state in states {
            if let Err(at) = palette.find(state) {
                palette.insert(at, state);
            }
        }
        palette
    }
}

/// Reads the plain list of states. Rejects long lists and repeated states.
impl<'de> Deserialize<'de> for Palette {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct States;

        impl<'de> Visitor<'de> for States {
            type Value = Palette;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "at most {} distinct block states", Palette::MAX)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Palette, A::Error> {
                let mut palette = Palette::default();
                while let Some(state) = seq.next_element()? {
                    if palette.len() == Palette::MAX {
                        return Err(A::Error::invalid_length(Palette::MAX + 1, &self));
                    }
                    match palette.find(state) {
                        Ok(_) => return Err(A::Error::custom("repeated state in a palette")),
                        Err(at) => palette.insert(at, state),
                    };
                }
                Ok(palette)
            }
        }

        d.deserialize_seq(States)
    }
}
