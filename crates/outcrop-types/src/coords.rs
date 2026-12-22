use glam::DVec3;
use serde::{Deserialize, Serialize};

use crate::Direction;

pub const SECTION_BITS: u32 = 5;
/// Edge length of a section in blocks.
pub const SECTION_SIZE: i32 = 1 << SECTION_BITS;
pub const SECTION_VOLUME: usize = 1 << (3 * SECTION_BITS);
/// Blocks in one horizontal layer of a column.
pub const COLUMN_AREA: usize = 1 << (2 * SECTION_BITS);

/// Lowest block layer.
pub const MIN_Y: i32 = -128;
/// One past the highest block layer.
pub const MAX_Y: i32 = 384;
pub const WORLD_HEIGHT: i32 = MAX_Y - MIN_Y;
/// The `y` of the lowest section.
pub const MIN_SECTION_Y: i32 = MIN_Y >> SECTION_BITS;
pub const SECTIONS_PER_COLUMN: usize = (WORLD_HEIGHT >> SECTION_BITS) as usize;
/// Open water fills up to and including this layer.
pub const SEA_LEVEL: i32 = 64;

const MASK: i32 = SECTION_SIZE - 1;

/// A block in the world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

/// A 32³ section, in section units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SectionPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

/// A vertical stack of sections, in section units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ColumnPos {
    pub x: i32,
    pub z: i32,
}

/// A block inside a section, packed as `y << 10 | z << 5 | x`.
///
/// This is the storage order of every per-voxel array, so walking `x` first is cache-friendly.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct LocalPos(u16);

impl BlockPos {
    #[inline]
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    /// The block containing a point.
    #[inline]
    pub fn containing(p: DVec3) -> Self {
        let p = p.floor();
        Self::new(p.x as i32, p.y as i32, p.z as i32)
    }

    #[inline]
    pub const fn section(self) -> SectionPos {
        SectionPos::new(
            self.x >> SECTION_BITS,
            self.y >> SECTION_BITS,
            self.z >> SECTION_BITS,
        )
    }

    #[inline]
    pub const fn column(self) -> ColumnPos {
        ColumnPos::new(self.x >> SECTION_BITS, self.z >> SECTION_BITS)
    }

    #[inline]
    pub const fn local(self) -> LocalPos {
        LocalPos::new(
            (self.x & MASK) as u32,
            (self.y & MASK) as u32,
            (self.z & MASK) as u32,
        )
    }

    /// The neighbour on the given side.
    #[inline]
    pub const fn step(self, d: Direction) -> Self {
        let (x, y, z) = d.offset();
        Self::new(self.x + x, self.y + y, self.z + z)
    }

    /// Whether the block is within the world's height range.
    #[inline]
    pub const fn in_world(self) -> bool {
        self.y >= MIN_Y && self.y < MAX_Y
    }

    /// The corner with the lowest coordinates.
    #[inline]
    pub fn min_corner(self) -> DVec3 {
        DVec3::new(self.x as f64, self.y as f64, self.z as f64)
    }
}

impl SectionPos {
    #[inline]
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    #[inline]
    pub const fn column(self) -> ColumnPos {
        ColumnPos::new(self.x, self.z)
    }

    /// The block with the lowest coordinates.
    #[inline]
    pub const fn origin(self) -> BlockPos {
        BlockPos::new(
            self.x << SECTION_BITS,
            self.y << SECTION_BITS,
            self.z << SECTION_BITS,
        )
    }

    #[inline]
    pub const fn block(self, local: LocalPos) -> BlockPos {
        let o = self.origin();
        BlockPos::new(
            o.x + local.x() as i32,
            o.y + local.y() as i32,
            o.z + local.z() as i32,
        )
    }

    #[inline]
    pub const fn step(self, d: Direction) -> Self {
        let (x, y, z) = d.offset();
        Self::new(self.x + x, self.y + y, self.z + z)
    }

    /// Index within its column, lowest first. `None` outside the world's height.
    #[inline]
    pub const fn index_in_column(self) -> Option<usize> {
        let i = self.y - MIN_SECTION_Y;
        if i >= 0 && (i as usize) < SECTIONS_PER_COLUMN {
            Some(i as usize)
        } else {
            None
        }
    }
}

impl ColumnPos {
    #[inline]
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    /// The section at an index counted from the bottom of the column.
    #[inline]
    pub const fn section(self, index: usize) -> SectionPos {
        SectionPos::new(self.x, MIN_SECTION_Y + index as i32, self.z)
    }

    #[inline]
    pub const fn offset(self, dx: i32, dz: i32) -> Self {
        Self::new(self.x + dx, self.z + dz)
    }

    /// Squared horizontal distance in columns.
    #[inline]
    pub const fn distance_squared(self, other: Self) -> i64 {
        let dx = self.x as i64 - other.x as i64;
        let dz = self.z as i64 - other.z as i64;
        dx * dx + dz * dz
    }
}

impl LocalPos {
    /// Coordinates are taken modulo the section size.
    #[inline]
    pub const fn new(x: u32, y: u32, z: u32) -> Self {
        let m = MASK as u32;
        Self((((y & m) << (2 * SECTION_BITS)) | ((z & m) << SECTION_BITS) | (x & m)) as u16)
    }

    /// `None` if the index is not below [`SECTION_VOLUME`].
    #[inline]
    pub const fn from_index(index: usize) -> Option<Self> {
        if index < SECTION_VOLUME {
            Some(Self(index as u16))
        } else {
            None
        }
    }

    /// Always below [`SECTION_VOLUME`], including for values decoded from untrusted bytes.
    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize & (SECTION_VOLUME - 1)
    }

    #[inline]
    pub const fn x(self) -> u32 {
        self.0 as u32 & MASK as u32
    }

    #[inline]
    pub const fn y(self) -> u32 {
        (self.0 as u32 >> (2 * SECTION_BITS)) & MASK as u32
    }

    #[inline]
    pub const fn z(self) -> u32 {
        (self.0 as u32 >> SECTION_BITS) & MASK as u32
    }
}

/// Index of a block column in per-column arrays (heightmap, biomes): `z << 5 | x`.
///
/// Coordinates may be world or local; they are taken modulo the section size.
#[inline]
pub const fn column_index(x: i32, z: i32) -> usize {
    (((z & MASK) << SECTION_BITS) | (x & MASK)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn world_dimensions() {
        assert_eq!(SECTIONS_PER_COLUMN, 16);
        assert_eq!(MIN_SECTION_Y, -4);
        assert_eq!(
            BlockPos::new(0, MIN_Y, 0).section().index_in_column(),
            Some(0)
        );
        assert_eq!(
            BlockPos::new(0, MAX_Y - 1, 0).section().index_in_column(),
            Some(15)
        );
        assert_eq!(BlockPos::new(0, MAX_Y, 0).section().index_in_column(), None);
        assert_eq!(
            BlockPos::new(0, MIN_Y - 1, 0).section().index_in_column(),
            None
        );
    }

    #[test]
    fn containing_floors_negative_points() {
        let p = BlockPos::containing(DVec3::new(-0.1, 63.9, -32.0));
        assert_eq!(p, BlockPos::new(-1, 63, -32));
    }

    proptest! {
        #[test]
        fn block_round_trips_through_section_and_local(
            x in -100_000_i32..100_000, y in MIN_Y..MAX_Y, z in -100_000_i32..100_000
        ) {
            let p = BlockPos::new(x, y, z);
            prop_assert_eq!(p.section().block(p.local()), p);
            prop_assert_eq!(p.section().column(), p.column());
            let index = p.section().index_in_column().unwrap();
            prop_assert_eq!(p.column().section(index), p.section());
            prop_assert_eq!(LocalPos::from_index(p.local().index()), Some(p.local()));
        }
    }
}
