use std::sync::Arc;

use glam::DVec3;
use outcrop_types::{BlockPos, ColumnPos, GameMode, Result, WorldTime};
use outcrop_world::Column;
use serde::{Deserialize, Serialize};

use crate::{ClientMsg, ServerMsg};

/// The client's end of a connection. Never blocks: `send` fails with `Error::Full` instead.
pub trait ClientTransport: Send {
    fn send(&mut self, msg: ClientMsg) -> Result<()>;
    /// `Ok(None)` when nothing is waiting, `Error::Disconnected` once the peer is gone and
    /// everything it sent has been read.
    fn try_recv(&mut self) -> Result<Option<ServerMsg>>;
}

/// The server's end of a connection. Never blocks: `send` fails with `Error::Full` instead.
pub trait ServerTransport: Send {
    fn send(&mut self, msg: ServerMsg) -> Result<()>;
    /// Same rules as [`ClientTransport::try_recv`].
    fn try_recv(&mut self) -> Result<Option<ClientMsg>>;
    /// How many sent messages the client has not read yet. The server holds back columns while
    /// this is high, so that urgent messages still find room.
    fn unread(&self) -> usize {
        0
    }
}

/// World-wide facts, stored once per save.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorldMeta {
    pub name: String,
    pub seed: u64,
    pub time: WorldTime,
    pub spawn: DVec3,
    pub game_mode: GameMode,
    /// [`ColumnGenerator::version`] at creation.
    pub generator_version: u32,
}

/// Where a world is kept. Used only from the I/O thread, so calls may block.
pub trait WorldStore: Send {
    /// `None` for a new world.
    fn load_meta(&mut self) -> Result<Option<WorldMeta>>;
    fn save_meta(&mut self, meta: &WorldMeta) -> Result<()>;
    /// `None` if the column was never saved.
    fn load_column(&mut self, pos: ColumnPos) -> Result<Option<Column>>;
    /// All or nothing: after a crash either every column of the batch is there or none is.
    fn save_columns(&mut self, columns: &[Arc<Column>]) -> Result<()>;
}

/// Makes terrain. The result depends only on the seed and the position, never on call order,
/// thread or platform. Implementations may cache internally.
pub trait ColumnGenerator: Send + Sync {
    /// Returns a column at stage `Features`, with heights and biomes filled in and light not
    /// yet computed.
    fn generate(&self, pos: ColumnPos) -> Column;
    /// A dry, open place near the origin to start.
    fn spawn_point(&self) -> BlockPos;
    /// Raised whenever the same seed would give different terrain.
    fn version(&self) -> u32;
}
