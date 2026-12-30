//! Worlds on disk: one redb file per world, with columns compressed by zstd.
//!
//! [`RedbStore`] implements [`WorldStore`](outcrop_protocol::WorldStore). `format` says what the
//! bytes mean, and `names` how the numbers of blocks and biomes on disk turn into those of the content that is
//! loaded. [`default_world_dir`] is where the game keeps a world if nobody says otherwise.
//!
//! # Tables
//!
//! | Table | Key | Value |
//! | --- | --- | --- |
//! | `meta` | `"format"` | the version of the file as a whole, `u32`, little-endian |
//! | `meta` | `"world"` | the world's metadata |
//! | `blocks` | number on disk | the block state it stands for, such as `log[axis=x]` |
//! | `biomes` | number on disk, up to 254 | the biome it stands for, such as `plains` |
//! | `columns` | `(x, z)` | a version byte, then a zstd frame |
//! | `players` | name | where the player was |
//! | `damaged` | `(x, z)` | the bytes of a column that could not be read, before it was replaced |
//! | `damaged_players` | name | the same of a player |
//!
//! Next to it is `world.lock`, which whoever has the world open holds locked.
//!
//! Only columns that were changed are saved: the others are made again from the seed.

mod format;
mod list;
mod names;
mod paths;
mod store;
pub mod testing;

pub use format::MAX_COLUMN_BYTES;
pub use list::{Problem, WorldEntry, create_world_folder, delete_world, list_worlds};
pub use paths::{config_dir, data_dir, default_world_dir, worlds_dir};
pub use store::{FILE_NAME, FORMAT, RedbStore};
