use outcrop_types::{BlockState, LocalPos, SECTION_VOLUME};
use serde::{Deserialize, Serialize};

/// The blocks of one 32³ section.
///
/// Shared as `Arc<Section>`. To edit, use `Arc::make_mut`, which copies only when a mesher or
/// a save still holds the old version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section(Repr);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Repr {
    /// Every voxel is the same. No heap allocation.
    Uniform(BlockState),
    /// Invariant: holds exactly `SECTION_VOLUME` entries.
    Dense(#[serde(deserialize_with = "full_section")] Box<[BlockState]>),
}

/// Rejects a wrong length, so a damaged save or message cannot cause an out-of-bounds panic.
fn full_section<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Box<[BlockState]>, D::Error> {
    let blocks = Box::<[BlockState]>::deserialize(d)?;
    if blocks.len() == SECTION_VOLUME {
        Ok(blocks)
    } else {
        Err(serde::de::Error::invalid_length(
            blocks.len(),
            &"32768 block states",
        ))
    }
}

impl Default for Section {
    fn default() -> Self {
        Self::uniform(BlockState::AIR)
    }
}

impl Section {
    pub const fn uniform(state: BlockState) -> Self {
        Self(Repr::Uniform(state))
    }

    /// Builds a section from blocks in [`LocalPos`] order. Collapses to uniform when possible.
    pub fn from_blocks(blocks: &[BlockState; SECTION_VOLUME]) -> Self {
        let mut section = Self(Repr::Dense(blocks.as_slice().into()));
        section.compact();
        section
    }

    #[inline]
    pub fn get(&self, pos: LocalPos) -> BlockState {
        match &self.0 {
            Repr::Uniform(state) => *state,
            Repr::Dense(blocks) => blocks[pos.index()],
        }
    }

    /// Returns the previous state.
    pub fn set(&mut self, pos: LocalPos, state: BlockState) -> BlockState {
        match &mut self.0 {
            Repr::Uniform(old) if *old == state => state,
            Repr::Uniform(old) => {
                let old = *old;
                let mut blocks = vec![old; SECTION_VOLUME].into_boxed_slice();
                blocks[pos.index()] = state;
                self.0 = Repr::Dense(blocks);
                old
            }
            Repr::Dense(blocks) => std::mem::replace(&mut blocks[pos.index()], state),
        }
    }

    /// The single state filling the section, if storage already knows it is uniform.
    #[inline]
    pub const fn as_uniform(&self) -> Option<BlockState> {
        match &self.0 {
            Repr::Uniform(state) => Some(*state),
            Repr::Dense(_) => None,
        }
    }

    /// Unpacks all blocks in [`LocalPos`] order. This is the fast path for meshing.
    pub fn copy_to(&self, out: &mut [BlockState; SECTION_VOLUME]) {
        match &self.0 {
            Repr::Uniform(state) => out.fill(*state),
            Repr::Dense(blocks) => out.copy_from_slice(blocks),
        }
    }

    /// Shrinks storage after edits. Call before saving, not after every edit.
    pub fn compact(&mut self) {
        if let Repr::Dense(blocks) = &self.0 {
            let first = blocks[0];
            if blocks.iter().all(|&b| b == first) {
                self.0 = Repr::Uniform(first);
            }
        }
    }

    /// Heap bytes in use, for the memory budget.
    pub fn heap_bytes(&self) -> usize {
        match &self.0 {
            Repr::Uniform(_) => 0,
            Repr::Dense(blocks) => std::mem::size_of_val::<[BlockState]>(blocks),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn uniform_sections_do_not_allocate() {
        let mut s = Section::uniform(BlockState(7));
        assert_eq!(s.set(LocalPos::new(1, 2, 3), BlockState(7)), BlockState(7));
        assert_eq!(s.heap_bytes(), 0);
    }

    proptest! {
        #[test]
        fn matches_a_plain_array(
            edits in prop::collection::vec((0..SECTION_VOLUME, 0_u16..600), 0..200)
        ) {
            let mut section = Section::default();
            let mut model = [BlockState::AIR; SECTION_VOLUME];
            for (index, state) in edits {
                let pos = LocalPos::from_index(index).unwrap();
                let old = section.set(pos, BlockState(state));
                prop_assert_eq!(old, std::mem::replace(&mut model[index], BlockState(state)));
            }
            let mut out = [BlockState(u16::MAX); SECTION_VOLUME];
            section.copy_to(&mut out);
            prop_assert!(out == model);
            section.compact();
            prop_assert_eq!(&section, &Section::from_blocks(&model));
            for (i, &expected) in model.iter().enumerate().step_by(97) {
                prop_assert_eq!(section.get(LocalPos::from_index(i).unwrap()), expected);
            }
        }
    }
}
