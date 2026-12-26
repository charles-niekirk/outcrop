use std::fmt;

use outcrop_types::{BlockState, LocalPos, SECTION_VOLUME};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error, SeqAccess, Visitor},
};

use crate::{
    packed::PackedIndices,
    palette::Palette,
    wire::{Bytes, BytesOfLen},
};

/// The blocks of one 32³ section.
///
/// Shared as `Arc<Section>`. To edit, use `Arc::make_mut`, which copies only when a mesher or
/// a save still holds the old version. Two sections are equal if they hold the same blocks,
/// however they are stored.
#[derive(Clone, Debug)]
pub struct Section(Repr);

#[derive(Clone, Debug)]
enum Repr {
    /// Every voxel is the same. No heap allocation.
    Uniform(BlockState),
    /// Up to 256 states.
    ///
    /// Invariant: every index is below the palette's length, and the indices are exactly as wide
    /// as that length needs. The palette may hold states that no longer occur.
    Paletted {
        palette: Palette,
        indices: PackedIndices,
    },
    /// More states than a byte can number. An index would be as wide as the state itself, so
    /// there is no palette. Invariant: holds exactly `SECTION_VOLUME` entries.
    Direct(Box<[BlockState]>),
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
        Self(Repr::from_few_states(blocks).unwrap_or_else(|| Repr::Direct(blocks[..].into())))
    }

    #[inline]
    pub fn get(&self, pos: LocalPos) -> BlockState {
        match &self.0 {
            Repr::Uniform(state) => *state,
            Repr::Paletted { palette, indices } => {
                palette.states()[usize::from(indices.get(pos.index()))]
            }
            Repr::Direct(blocks) => blocks[pos.index()],
        }
    }

    /// Returns the previous state.
    pub fn set(&mut self, pos: LocalPos, state: BlockState) -> BlockState {
        let old = self.get(pos);
        if old == state {
            return old;
        }
        // Each round but the last widens the storage by one step.
        loop {
            match &mut self.0 {
                Repr::Uniform(filling) => {
                    self.0 = Repr::Paletted {
                        palette: Palette::from_iter([*filling, state]),
                        indices: PackedIndices::zeroed(0),
                    };
                }
                Repr::Paletted { palette, indices } => {
                    let index = match palette.find(state) {
                        Ok(index) => Some(index),
                        Err(at) if palette.len() < indices.capacity() => {
                            Some(palette.insert(at, state))
                        }
                        Err(_) => None,
                    };
                    if let Some(index) = index {
                        indices.set(pos.index(), index);
                        return old;
                    }
                    self.widen();
                }
                Repr::Direct(blocks) => {
                    blocks[pos.index()] = state;
                    return old;
                }
            }
        }
    }

    /// Makes room for more states in a section whose palette is full.
    ///
    /// Kept out of [`set`](Self::set): its large arrays would make every call there touch
    /// 100 KB of stack first, which costs more than the edit.
    #[cold]
    #[inline(never)]
    fn widen(&mut self) {
        let Repr::Paletted { palette, indices } = &mut self.0 else {
            return;
        };
        if palette.len() < Palette::MAX {
            let mut unpacked = [0; SECTION_VOLUME];
            indices.unpack(&std::array::from_fn(|i| i as u8), &mut unpacked);
            let shift = PackedIndices::shift_for(palette.len() + 1);
            *indices = PackedIndices::pack(shift, &unpacked);
        } else {
            let mut blocks = [BlockState::AIR; SECTION_VOLUME];
            self.copy_to(&mut blocks);
            self.0 = Repr::Direct(blocks[..].into());
        }
    }

    /// The single state filling the section, if storage already knows it is uniform.
    #[inline]
    pub const fn as_uniform(&self) -> Option<BlockState> {
        match &self.0 {
            Repr::Uniform(state) => Some(*state),
            Repr::Paletted { .. } | Repr::Direct(_) => None,
        }
    }

    /// Whether some voxel may hold a state that `test` accepts. Cheap, and never wrong when it
    /// says no.
    pub(crate) fn may_contain(&self, test: impl Fn(BlockState) -> bool) -> bool {
        match &self.0 {
            Repr::Uniform(state) => test(*state),
            Repr::Paletted { palette, .. } => palette.states().iter().any(|&state| test(state)),
            Repr::Direct(_) => true,
        }
    }

    /// Unpacks all blocks in [`LocalPos`] order. This is the fast path for meshing.
    pub fn copy_to(&self, out: &mut [BlockState; SECTION_VOLUME]) {
        match &self.0 {
            Repr::Uniform(state) => out.fill(*state),
            Repr::Paletted { palette, indices } => indices.unpack(&palette.table(), out),
            Repr::Direct(blocks) => out.copy_from_slice(blocks),
        }
    }

    /// Like [`copy_to`](Self::copy_to), with something about each block instead of the block.
    pub(crate) fn map_to<T: Copy>(
        &self,
        value: impl Fn(BlockState) -> T,
        out: &mut [T; SECTION_VOLUME],
    ) {
        match &self.0 {
            Repr::Uniform(state) => out.fill(value(*state)),
            Repr::Paletted { palette, indices } => {
                indices.unpack(&palette.table().map(value), out);
            }
            Repr::Direct(blocks) => {
                for (out, &state) in out.iter_mut().zip(blocks) {
                    *out = value(state);
                }
            }
        }
    }

    /// Shrinks storage after edits. Call before saving, not after every edit.
    pub fn compact(&mut self) {
        let smaller = match &self.0 {
            Repr::Uniform(_) => None,
            Repr::Paletted { palette, indices } => {
                let used = indices.used();
                // Without the states that are gone. `map` leads from old indices to new ones.
                let mut kept = Palette::default();
                let mut map = [0; Palette::MAX];
                for (old, &state) in palette.states().iter().enumerate() {
                    if used[old]
                        && let Err(at) = kept.find(state)
                    {
                        map[old] = kept.insert(at, state);
                    }
                }
                if kept.len() == palette.len() {
                    None
                } else if let [state] = kept.states() {
                    Some(Repr::Uniform(*state))
                } else {
                    let mut unpacked = [0; SECTION_VOLUME];
                    indices.unpack(&map, &mut unpacked);
                    let shift = PackedIndices::shift_for(kept.len());
                    Some(Repr::Paletted {
                        palette: kept,
                        indices: PackedIndices::pack(shift, &unpacked),
                    })
                }
            }
            Repr::Direct(blocks) => Repr::from_few_states(blocks),
        };
        if let Some(smaller) = smaller {
            self.0 = smaller;
        }
    }

    /// Heap bytes in use, for the memory budget.
    pub fn heap_bytes(&self) -> usize {
        match &self.0 {
            Repr::Uniform(_) => 0,
            Repr::Paletted { palette, indices } => palette.heap_bytes() + indices.bytes().len(),
            Repr::Direct(blocks) => std::mem::size_of_val::<[BlockState]>(blocks),
        }
    }
}

impl Repr {
    /// The smallest form of `SECTION_VOLUME` blocks. `None` if they need [`Repr::Direct`].
    fn from_few_states(blocks: &[BlockState]) -> Option<Self> {
        let mut previous = blocks[0];
        let mut palette = Palette::from_iter([previous]);
        let mut index = 0;
        let mut unpacked = [0; SECTION_VOLUME];
        for (out, &state) in unpacked.iter_mut().zip(blocks) {
            // Terrain comes in runs, so most voxels skip the search.
            if state != previous {
                previous = state;
                index = match palette.find(state) {
                    Ok(index) => index,
                    Err(at) if palette.len() < Palette::MAX => palette.insert(at, state),
                    Err(_) => return None,
                };
            }
            *out = index;
        }
        Some(if palette.len() == 1 {
            Self::Uniform(previous)
        } else {
            let shift = PackedIndices::shift_for(palette.len());
            Self::Paletted {
                indices: PackedIndices::pack(shift, &unpacked),
                palette,
            }
        })
    }
}

impl PartialEq for Section {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Repr::Uniform(a), Repr::Uniform(b)) => a == b,
            (Repr::Direct(a), Repr::Direct(b)) => a == b,
            (
                Repr::Paletted { palette, indices },
                Repr::Paletted {
                    palette: other_palette,
                    indices: other_indices,
                },
            ) if palette.states() == other_palette.states() => indices == other_indices,
            // The same blocks can be numbered in another order after other edits.
            _ => (0..SECTION_VOLUME)
                .filter_map(LocalPos::from_index)
                .all(|pos| self.get(pos) == other.get(pos)),
        }
    }
}

impl Eq for Section {}

/// Written as a pair of palette and bytes. The palette's length says what the bytes are:
///
/// - 1: nothing, the section is uniform
/// - 2 to 256: indices at 1, 2, 4 or 8 bits, whichever is the narrowest that fits
/// - 0: the states themselves, as little-endian `u16`
impl Serialize for Section {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Repr::Uniform(state) => ([*state].as_slice(), Bytes(&[])).serialize(s),
            Repr::Paletted { palette, indices } => {
                (palette.states(), Bytes(indices.bytes())).serialize(s)
            }
            Repr::Direct(blocks) => {
                let bytes: Vec<u8> = blocks.iter().flat_map(|b| b.0.to_le_bytes()).collect();
                ([BlockState::AIR; 0].as_slice(), Bytes(&bytes)).serialize(s)
            }
        }
    }
}

/// Rejects anything that breaks the invariants of [`Repr`], so that a damaged save or message
/// cannot cause a panic later.
impl<'de> Deserialize<'de> for Section {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Parts;

        impl<'de> Visitor<'de> for Parts {
            type Value = Section;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a palette and packed indices")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Section, A::Error> {
                let palette: Palette = seq
                    .next_element()?
                    .ok_or_else(|| A::Error::invalid_length(0, &self))?;
                let shift = PackedIndices::shift_for(palette.len());
                let len = match palette.len() {
                    0 => SECTION_VOLUME * size_of::<BlockState>(),
                    1 => 0,
                    _ => PackedIndices::byte_len(shift),
                };
                let bytes = seq
                    .next_element_seed(BytesOfLen(&[len]))?
                    .ok_or_else(|| A::Error::invalid_length(1, &self))?;
                Ok(Section(match palette.states() {
                    [] => {
                        let (states, _) = bytes.as_chunks();
                        let states = states.iter().map(|&b| BlockState(u16::from_le_bytes(b)));
                        Repr::Direct(states.collect())
                    }
                    [state] => Repr::Uniform(*state),
                    states => {
                        let indices = PackedIndices::from_bytes(shift, bytes);
                        if indices.used()[states.len()..].contains(&true) {
                            return Err(A::Error::custom("palette index out of range"));
                        }
                        Repr::Paletted { palette, indices }
                    }
                }))
            }
        }

        d.deserialize_tuple(2, Parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    type Blocks = [BlockState; SECTION_VOLUME];

    fn at(index: usize) -> LocalPos {
        LocalPos::from_index(index).unwrap()
    }

    fn unpacked(section: &Section) -> Blocks {
        // Not a value the tests use, so that a voxel left out shows up.
        let mut out = [BlockState(u16::MAX); SECTION_VOLUME];
        section.copy_to(&mut out);
        out
    }

    /// `count` states in turn, each often enough to survive a few edits.
    fn cycle(count: usize) -> Blocks {
        std::array::from_fn(|i| BlockState((i % count) as u16 * 3 + 5))
    }

    /// Bits per voxel, by the size of the storage without the palette.
    fn bits(section: &Section) -> usize {
        section.heap_bytes() * 8 / SECTION_VOLUME
    }

    fn bits_for(states: usize) -> usize {
        match states {
            0..=1 => 0,
            2 => 1,
            3..=4 => 2,
            5..=16 => 4,
            17..=256 => 8,
            _ => 16,
        }
    }

    /// One section for each form and each border between two forms.
    const COUNTS: [usize; 13] = [1, 2, 3, 4, 5, 15, 16, 17, 100, 255, 256, 257, 5000];

    #[test]
    fn uniform_sections_do_not_allocate() {
        let mut s = Section::uniform(BlockState(7));
        assert_eq!(s.set(LocalPos::new(1, 2, 3), BlockState(7)), BlockState(7));
        assert_eq!(s.heap_bytes(), 0);
        assert_eq!(
            Section::from_blocks(&[BlockState(7); SECTION_VOLUME]).heap_bytes(),
            0
        );
    }

    #[test]
    fn storage_is_as_narrow_as_the_states_allow() {
        for count in COUNTS {
            let blocks = cycle(count);
            let section = Section::from_blocks(&blocks);
            assert_eq!(bits(&section), bits_for(count), "{count} states");
            assert!(unpacked(&section) == blocks);
            assert!((0..SECTION_VOLUME).all(|i| section.get(at(i)) == blocks[i]));
        }
    }

    /// Up through every width by edits, one new state at a time, and back down again.
    #[test]
    fn crosses_every_width_in_both_directions() {
        const STATES: usize = 300;
        // Far apart, so that neighbouring bytes are not all touched together.
        let place = |n: usize| (n * 7919) % SECTION_VOLUME;
        let state = |n: usize| BlockState((n as u16).wrapping_mul(40_503));

        let mut section = Section::uniform(state(0));
        let mut model = [state(0); SECTION_VOLUME];
        for n in 1..STATES {
            assert_eq!(section.set(at(place(n)), state(n)), state(0));
            model[place(n)] = state(n);
            assert_eq!(bits(&section), bits_for(n + 1), "{} states", n + 1);
            assert!(unpacked(&section) == model);
        }
        for n in (1..STATES).rev() {
            assert_eq!(section.set(at(place(n)), state(0)), state(n));
            model[place(n)] = state(0);
            section.compact();
            assert_eq!(bits(&section), bits_for(n), "{n} states");
            assert!(unpacked(&section) == model);
        }
        assert_eq!(section.as_uniform(), Some(state(0)));
    }

    #[test]
    fn sixteen_states_fit_in_17_kb() {
        let mut edited = Section::default();
        for (i, &state) in cycle(16).iter().enumerate() {
            edited.set(at(i), state);
        }
        edited.compact();
        for section in [edited.clone(), Section::from_blocks(&cycle(16)), edited] {
            assert!(section.heap_bytes() <= 17_000, "{}", section.heap_bytes());
        }
    }

    #[test]
    fn equality_ignores_how_the_blocks_are_stored() {
        let mut a = Section::default();
        let mut b = Section::default();
        for n in 1..20 {
            a.set(at(n), BlockState(n as u16));
            b.set(at(20 - n), BlockState(20 - n as u16));
        }
        assert_eq!(a, b);
        a.set(at(1), BlockState(2));
        assert_ne!(a, b);
        for n in 1..20 {
            b.set(at(n), BlockState::AIR);
        }
        assert_eq!(b, Section::default());
        assert_eq!(Section::default(), b);
    }

    fn encode(palette: &[u16], bytes: &[u8]) -> Vec<u8> {
        postcard::to_stdvec(&(palette, Bytes(bytes))).unwrap()
    }

    fn decode(bytes: &[u8]) -> postcard::Result<Section> {
        postcard::from_bytes(bytes)
    }

    #[test]
    fn survives_encoding() {
        for count in COUNTS {
            let section = Section::from_blocks(&cycle(count));
            let bytes = postcard::to_stdvec(&section).unwrap();
            assert!(bytes.len() <= section.heap_bytes() + 1024);
            let decoded = decode(&bytes).unwrap();
            assert_eq!(decoded, section);
            assert_eq!(bits(&decoded), bits_for(count));
            for len in [0, 1, bytes.len() / 2, bytes.len() - 1] {
                assert!(decode(&bytes[..len]).is_err(), "{count} states, {len}");
            }
        }
    }

    #[test]
    fn rejects_damaged_input() {
        let one_bit = SECTION_VOLUME / 8;
        assert!(decode(&encode(&[1, 2], &vec![0xFF; one_bit])).is_ok());

        // Lengths that do not match the palette.
        assert!(decode(&encode(&[], &[])).is_err());
        assert!(decode(&encode(&[], &vec![0; one_bit])).is_err());
        assert!(decode(&encode(&[1], &vec![0; one_bit])).is_err());
        for len in [0, one_bit - 1, one_bit + 1, one_bit * 2] {
            assert!(decode(&encode(&[1, 2], &vec![0; len])).is_err());
        }

        // One index past the end of the palette, in the last voxel.
        for (states, bits) in [(3, 2), (5, 4), (15, 4), (17, 8), (255, 8)] {
            let palette: Vec<u16> = (0..states).collect();
            let mut bytes = vec![0; one_bit * bits];
            let last = bytes.last_mut().unwrap();
            *last = ((states - 1) << (8 - bits)) as u8;
            assert!(decode(&encode(&palette, &bytes)).is_ok());
            *bytes.last_mut().unwrap() = (states << (8 - bits)) as u8;
            assert!(decode(&encode(&palette, &bytes)).is_err());
        }

        // Palettes that no section writes.
        assert!(decode(&encode(&[4, 4], &vec![0; one_bit])).is_err());
        let long: Vec<u16> = (0..257).collect();
        assert!(decode(&encode(&long, &vec![0; SECTION_VOLUME])).is_err());
        // A palette that claims to be endless.
        assert!(decode(&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F, 1, 2, 3]).is_err());
    }

    #[derive(Clone, Debug)]
    enum Edit {
        Set(usize, u16),
        /// Many states at once, spread over the section.
        Scatter {
            start: usize,
            first: u16,
            count: usize,
        },
        /// Wipes out whatever was there, so that states disappear.
        Fill {
            from: usize,
            to: usize,
            state: u16,
        },
        Compact,
        Recode,
    }

    fn edit() -> impl Strategy<Value = Edit> {
        // Counts near the widths' limits, so that sequences cross them often.
        let count = prop::sample::select(vec![1, 2, 3, 4, 12, 16, 17, 200, 256, 257, 400]);
        let fill = (0..SECTION_VOLUME, 0..=SECTION_VOLUME, 0_u16..600);
        prop_oneof![
            8 => (0..SECTION_VOLUME, 0_u16..600).prop_map(|(i, state)| Edit::Set(i, state)),
            3 => (0..SECTION_VOLUME, 0_u16..600, count)
                .prop_map(|(start, first, count)| Edit::Scatter { start, first, count }),
            2 => fill.prop_map(|(from, to, state)| Edit::Fill { from, to, state }),
            1 => (0_u16..600).prop_map(|state| Edit::Fill { from: 0, to: SECTION_VOLUME, state }),
            3 => Just(Edit::Compact),
            1 => Just(Edit::Recode),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn matches_a_plain_array(edits in prop::collection::vec(edit(), 0..40)) {
            let mut section = Section::default();
            let mut model = [BlockState::AIR; SECTION_VOLUME];
            for edit in edits {
                let mut set = |index: usize, state: u16| {
                    let old = section.set(at(index), BlockState(state));
                    old == std::mem::replace(&mut model[index], BlockState(state))
                };
                match edit {
                    Edit::Set(index, state) => prop_assert!(set(index, state)),
                    Edit::Scatter { start, first, count } => {
                        for n in 0..count {
                            prop_assert!(set((start + n * 7919) % SECTION_VOLUME, first + n as u16));
                        }
                    }
                    Edit::Fill { from, to, state } => {
                        for index in from..to {
                            prop_assert!(set(index, state));
                        }
                    }
                    Edit::Compact => {
                        section.compact();
                        let mut states = model.to_vec();
                        states.sort_unstable();
                        states.dedup();
                        prop_assert_eq!(bits(&section), bits_for(states.len()));
                    }
                    Edit::Recode => {
                        section = decode(&postcard::to_stdvec(&section).unwrap()).unwrap();
                    }
                }
                prop_assert!(unpacked(&section) == model);
            }
            for (i, &expected) in model.iter().enumerate() {
                prop_assert_eq!(section.get(at(i)), expected);
            }
            let fresh = Section::from_blocks(&model);
            prop_assert!(section == fresh);
            section.compact();
            prop_assert!(section == fresh);
            prop_assert_eq!(section.as_uniform(), fresh.as_uniform());
        }

        /// Whatever decodes from damaged bytes must be safe to read and to edit.
        #[test]
        fn damaged_bytes_never_panic(
            count in prop::sample::select(COUNTS.to_vec()),
            damage in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4),
            near_start in any::<bool>(),
        ) {
            let mut bytes = postcard::to_stdvec(&Section::from_blocks(&cycle(count))).unwrap();
            for (index, value) in damage {
                let end = if near_start { bytes.len().min(16) } else { bytes.len() };
                bytes[index.index(end)] = value;
            }
            if let Ok(mut section) = decode(&bytes) {
                unpacked(&section);
                section.set(at(9), BlockState(60_000));
                section.compact();
                prop_assert_eq!(section.get(at(9)), BlockState(60_000));
            }
        }
    }
}
