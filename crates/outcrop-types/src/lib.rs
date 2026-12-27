//! Contract types shared by every crate: ids, coordinates, directions, time, items and errors.
//!
//! No I/O, no threads, no engine types. Changes here are **additive only**: other PRs build on
//! these items while they are in flight. See `CLAUDE.md`.

mod coords;
mod direction;
mod error;
mod ids;
mod item;
mod mode;
mod time;

pub use coords::{
    BlockPos, COLUMN_AREA, ColumnPos, LocalPos, MAX_Y, MIN_SECTION_Y, MIN_Y, SEA_LEVEL,
    SECTION_BITS, SECTION_SIZE, SECTION_VOLUME, SECTIONS_PER_COLUMN, SectionPos, WORLD_HEIGHT,
    column_index,
};
pub use direction::{Axis, Direction};
pub use error::{Error, Result};
pub use ids::{BiomeId, BlockId, BlockState, EntityId, EntityKindId, ItemId, PlayerId};
pub use item::ItemStack;
pub use mode::GameMode;
pub use time::{
    DAY_TICKS, NIGHT_DAYLIGHT, TICK_SECONDS, TICKS_PER_SECOND, WorldTime, daylight, daylight_at,
};
