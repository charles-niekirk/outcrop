use outcrop_types::SECTION_VOLUME;

/// One small index per voxel, at 1, 2, 4 or 8 bits, lowest bits first.
///
/// Bytes rather than wider words: an index never straddles two of them, the serialized form is
/// the same on every machine, and one byte can be unpacked with one table lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PackedIndices {
    /// log2 of the bits per index, 0 to 3.
    shift: u32,
    /// Invariant: holds exactly `byte_len(shift)` bytes.
    bytes: Box<[u8]>,
}

impl PackedIndices {
    /// The narrowest shift that can tell `count` values apart. `count` is 1 to 256.
    pub const fn shift_for(count: usize) -> u32 {
        match count {
            0..=2 => 0,
            3..=4 => 1,
            5..=16 => 2,
            _ => 3,
        }
    }

    pub const fn byte_len(shift: u32) -> usize {
        (SECTION_VOLUME / 8) << shift
    }

    /// How many values fit.
    pub const fn capacity(&self) -> usize {
        1 << (1 << self.shift)
    }

    /// Every index is zero.
    pub fn zeroed(shift: u32) -> Self {
        Self::from_bytes(shift, vec![0; Self::byte_len(shift)].into())
    }

    /// `bytes` must be `byte_len(shift)` long.
    pub fn from_bytes(shift: u32, bytes: Box<[u8]>) -> Self {
        assert!(shift <= 3 && bytes.len() == Self::byte_len(shift));
        Self { shift, bytes }
    }

    /// Packs indices that all fit in the width.
    pub fn pack(shift: u32, indices: &[u8; SECTION_VOLUME]) -> Self {
        let bytes = match shift {
            0 => pack::<8>(indices),
            1 => pack::<4>(indices),
            2 => pack::<2>(indices),
            _ => pack::<1>(indices),
        };
        Self::from_bytes(shift, bytes)
    }

    pub const fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The byte holding voxel `i`, and how far to shift it.
    #[inline]
    const fn locate(&self, i: usize) -> (usize, u32) {
        let per_byte = 3 - self.shift;
        let within = i & ((1 << per_byte) - 1);
        (i >> per_byte, (within as u32) << self.shift)
    }

    #[inline]
    const fn mask(&self) -> u8 {
        0xFF >> (8 - (1 << self.shift))
    }

    #[inline]
    pub fn get(&self, i: usize) -> u8 {
        let (byte, offset) = self.locate(i);
        (self.bytes[byte] >> offset) & self.mask()
    }

    #[inline]
    pub fn set(&mut self, i: usize, index: u8) {
        let mask = self.mask();
        debug_assert!(index <= mask);
        let (byte, offset) = self.locate(i);
        let byte = &mut self.bytes[byte];
        *byte = (*byte & !(mask << offset)) | (index << offset);
    }

    /// Writes `values[index]` for every voxel.
    pub fn unpack<T: Copy>(&self, values: &[T; 256], out: &mut [T; SECTION_VOLUME]) {
        match self.shift {
            0 => unpack::<T, 8>(&self.bytes, values, out),
            1 => unpack::<T, 4>(&self.bytes, values, out),
            2 => unpack::<T, 2>(&self.bytes, values, out),
            _ => unpack::<T, 1>(&self.bytes, values, out),
        }
    }

    /// Which indices occur.
    pub fn used(&self) -> [bool; 256] {
        // Whole bytes first: a wide section has far fewer distinct bytes than voxels.
        let mut seen = [false; 256];
        for &byte in &self.bytes {
            seen[usize::from(byte)] = true;
        }
        let mut used = [false; 256];
        for byte in (0..=u8::MAX).filter(|&b| seen[usize::from(b)]) {
            for offset in (0..8).step_by(1 << self.shift) {
                used[usize::from((byte >> offset) & self.mask())] = true;
            }
        }
        used
    }
}

/// `N` is the number of indices per byte.
fn pack<const N: usize>(indices: &[u8; SECTION_VOLUME]) -> Box<[u8]> {
    let (groups, _) = indices.as_chunks::<N>();
    groups
        .iter()
        .map(|group| {
            let mut byte = 0;
            for (i, index) in group.iter().enumerate() {
                byte |= index << (i * (8 / N));
            }
            byte
        })
        .collect()
}

/// `N` is the number of indices per byte. Looks up all of them at once.
fn unpack<T: Copy, const N: usize>(bytes: &[u8], values: &[T; 256], out: &mut [T; SECTION_VOLUME]) {
    let mask = 0xFF >> (8 - 8 / N);
    let table: [[T; N]; 256] =
        std::array::from_fn(|byte| std::array::from_fn(|i| values[(byte >> (i * (8 / N))) & mask]));
    let (groups, _) = out.as_chunks_mut::<N>();
    for (group, &byte) in groups.iter_mut().zip(bytes) {
        *group = table[usize::from(byte)];
    }
}
