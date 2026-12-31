use std::sync::Arc;

use glam::DVec3;
use outcrop_types::{BlockPos, ColumnPos, GameMode, Result, WorldTime};
use outcrop_world::Column;
use serde::{Deserialize, Serialize};

use crate::{ClientMsg, PlayerItems, PlayerVitals, ServerMsg};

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

/// Where a player was when last seen, and what they had. Kept by name, as a [`PlayerId`](outcrop_types::PlayerId)
/// only lasts as long as the server.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PlayerData {
    /// Centre of the feet.
    pub position: DVec3,
    /// Radians, as in [`MoveInput`](crate::MoveInput).
    pub yaw: f32,
    pub pitch: f32,
    /// Whether they were flying.
    pub flying: bool,
    /// What they carried.
    pub items: PlayerItems,
    /// The slot of the hotbar that they held.
    pub held: u8,
    pub vitals: PlayerVitals,
}

impl PlayerData {
    /// Of a player on foot who carries nothing and is unhurt.
    pub fn new(position: DVec3, yaw: f32, pitch: f32) -> Self {
        Self {
            position,
            yaw,
            pitch,
            flying: false,
            items: PlayerItems::default(),
            held: 0,
            vitals: PlayerVitals::default(),
        }
    }
}

/// Where a world is kept. Used only from the I/O thread, so calls may block.
///
/// A load that fails with [`Error::CorruptSave`](outcrop_types::Error::CorruptSave) says that
/// the bytes are there and make no sense: the server may make the thing anew and save over it,
/// and the store keeps the bytes aside. Any other error says that it cannot be read now: the
/// server tries again, and never saves over it.
pub trait WorldStore: Send {
    /// `None` for a new world.
    fn load_meta(&mut self) -> Result<Option<WorldMeta>>;
    fn save_meta(&mut self, meta: &WorldMeta) -> Result<()>;
    /// `None` if the column was never saved.
    fn load_column(&mut self, pos: ColumnPos) -> Result<Option<Column>>;
    /// All or nothing: after a crash either every column of the batch is there or none is.
    fn save_columns(&mut self, columns: &[Arc<Column>]) -> Result<()>;
    /// The positions that [`load_column`](Self::load_column) has a column for. The server asks
    /// once, when it opens the world, and only loads these.
    fn saved_columns(&mut self) -> Result<Vec<ColumnPos>> {
        Ok(Vec::new())
    }
    /// `None` if a player of this name was never saved.
    fn load_player(&mut self, _name: &str) -> Result<Option<PlayerData>> {
        Ok(None)
    }
    fn save_player(&mut self, _name: &str, _player: &PlayerData) -> Result<()> {
        Ok(())
    }
    /// Saves what belongs together: the players stand where the blocks are as these columns
    /// say, at the time in `meta`. A store that can writes all of it or none.
    fn save_together(
        &mut self,
        meta: &WorldMeta,
        players: &[(String, PlayerData)],
        columns: &[Arc<Column>],
    ) -> Result<()> {
        self.save_meta(meta)?;
        for (name, player) in players {
            self.save_player(name, player)?;
        }
        if columns.is_empty() {
            return Ok(());
        }
        self.save_columns(columns)
    }
}

/// Makes terrain. The result depends only on the seed and the position, never on call order,
/// thread or platform. Implementations may cache internally.
pub trait ColumnGenerator: Send + Sync {
    /// Returns a column at stage `Features`, with heights and biomes filled in and light not
    /// yet computed.
    fn generate(&self, pos: ColumnPos) -> Column;
    /// Replaces every [`BiomeId::UNKNOWN`](outcrop_types::BiomeId::UNKNOWN) in a column by the
    /// biome that [`generate`](Self::generate) gives that place, whatever the blocks are. For
    /// columns that were saved before there were biomes. One that wraps another generator has to
    /// pass this on.
    fn fill_biomes(&self, _column: &mut Column) {}
    /// A dry, open place near the origin to start.
    fn spawn_point(&self) -> BlockPos;
    /// Raised whenever the same seed would give different terrain.
    fn version(&self) -> u32;
}
