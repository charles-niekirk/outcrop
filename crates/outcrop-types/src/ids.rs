use serde::{Deserialize, Serialize};

macro_rules! id {
    ($(#[$doc:meta])* $name:ident($int:ty)) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[repr(transparent)]
        #[serde(transparent)]
        pub struct $name(pub $int);

        impl $name {
            /// The id as an array index.
            #[inline]
            pub const fn index(self) -> usize {
                self.0 as usize
            }
        }
    };
}

id! {
    /// What one voxel holds: a block together with its state (facing, fluid level, ...).
    ///
    /// Every combination gets its own number when content loads, so a voxel is one `u16` and
    /// its properties are one table lookup. Numbers are only valid for one loaded registry:
    /// saves store names and remap on load.
    BlockState(u16)
}
id! {
    /// A kind of block, ignoring state. `BlockRegistry` maps between this and [`BlockState`].
    BlockId(u16)
}
id! {
    /// A kind of item.
    ItemId(u16)
}
id! {
    /// A biome.
    BiomeId(u8)
}
id! {
    /// A kind of entity, such as "boar".
    EntityKindId(u16)
}
id! {
    /// One entity in the running world. Never reused within a session.
    EntityId(u64)
}
id! {
    /// One connected player.
    PlayerId(u32)
}

impl BlockState {
    /// Always the first state in every registry.
    pub const AIR: Self = Self(0);

    #[inline]
    pub const fn is_air(self) -> bool {
        self.0 == 0
    }
}

impl BiomeId {
    /// No biome: of a column from before there were any, or whose biome no pack defines any
    /// more. No registry has this number.
    pub const UNKNOWN: Self = Self(u8::MAX);
}

impl BlockId {
    pub const AIR: Self = Self(0);
}
