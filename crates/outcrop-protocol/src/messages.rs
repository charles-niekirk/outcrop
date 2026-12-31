use std::sync::Arc;

use glam::{DVec3, Vec3};
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, Direction, GameMode, LocalPos, PlayerId, SectionPos, WorldTime,
};
use outcrop_world::{Column, LightSection};
use serde::{Deserialize, Serialize};

use crate::inventory::{ContainerId, DroppedItems, InventoryAction, InventorySlots, SlotRule};
use crate::vitals::Vitals;

/// Raised by any change that an older peer would misread.
pub const PROTOCOL_VERSION: u32 = 1;

/// Where the client says the player is. The server checks it and may answer with
/// [`ServerMsg::CorrectPosition`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveInput {
    /// Counts up by one per message.
    pub seq: u32,
    /// Centre of the feet.
    pub position: DVec3,
    /// Blocks per second.
    pub velocity: Vec3,
    /// Radians. Zero looks towards -Z (north), positive turns towards +X (east).
    pub yaw: f32,
    /// Radians. Positive looks up.
    pub pitch: f32,
    pub on_ground: bool,
    pub sneaking: bool,
    pub flying: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ClientMsg {
    /// First message on every connection.
    Hello {
        protocol: u32,
        name: String,
        /// Radius in columns.
        view_distance: u8,
    },
    SetViewDistance(u8),
    Move(MoveInput),
    /// The client already shows the result. The server answers with [`ServerMsg::EditResult`].
    BreakBlock {
        seq: u32,
        pos: BlockPos,
    },
    PlaceBlock {
        seq: u32,
        /// The block that was clicked, not the one to fill.
        against: BlockPos,
        face: Direction,
        state: BlockState,
    },
    RequestGameMode(GameMode),
    /// The player leaves. The server saves and stops sending.
    Goodbye,
    /// Jumps to this time of the world, for debugging and scripts. The server allows it in
    /// creative mode and answers with [`ServerMsg::TimeSet`] either way.
    SetTime(WorldTime),
    /// Moves items about. The client already shows the result. The server answers with
    /// [`ServerMsg::InventorySlots`], whether it did this or not.
    InventoryAction {
        /// Counted together with the numbers of edits, as both use up items.
        seq: u32,
        action: InventoryAction,
    },
    /// The player holds what is in this slot of the hotbar from now on. That is theirs to say, so
    /// there is no answer. What they place after this comes out of it.
    HeldSlot(u8),
    /// The player starts to dig at this block, or stops. Outside creative mode, a
    /// [`BreakBlock`](Self::BreakBlock) there is taken only once enough ticks have passed since,
    /// with the same slot, item and block, and refused before. Digging another block, or with
    /// something else in the hand, begins again. There is no answer.
    Dig(Option<BlockPos>),
    /// The player has eaten one of what they hold, which takes a while that the client counts.
    /// The client already shows one less. Answered with [`ServerMsg::InventorySlots`].
    Eat {
        /// Counted together with the numbers of edits, as both use up items.
        seq: u32,
    },
    /// A dead player wants to begin again. Answered with [`ServerMsg::Teleported`] and
    /// [`ServerMsg::Vitals`].
    Respawn,
    /// The world around the player can be seen, after they joined or began again. Until then
    /// nothing hurts them, unless it takes very long.
    Ready,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ServerMsg {
    /// Answer to [`ClientMsg::Hello`].
    Welcome {
        protocol: u32,
        player: PlayerId,
        position: DVec3,
        yaw: f32,
        pitch: f32,
        time: WorldTime,
        game_mode: GameMode,
    },
    /// A complete, lit column. In process this shares memory with the server's snapshot.
    ColumnLoaded(Arc<Column>),
    ColumnUnloaded(ColumnPos),
    /// Blocks changed within one section, in order.
    BlocksChanged {
        section: SectionPos,
        blocks: Vec<(LocalPos, BlockState)>,
    },
    LightChanged {
        section: SectionPos,
        light: Arc<LightSection>,
    },
    /// When rejected, the server has already sent the true blocks in `BlocksChanged`.
    EditResult {
        seq: u32,
        accepted: bool,
    },
    /// The server disagrees with a move. The client resets to this and replays later input.
    CorrectPosition {
        seq: u32,
        position: DVec3,
        velocity: Vec3,
    },
    /// Sent about once a second. The client advances time itself in between.
    Time(WorldTime),
    GameModeChanged(GameMode),
    Disconnect {
        reason: String,
    },
    /// Sent after [`Welcome`](Self::Welcome) to a player who was flying when the world was left.
    SetFlying(bool),
    /// The time is now this, after someone asked for [`ClientMsg::SetTime`]. Unlike
    /// [`Time`](Self::Time), a client takes it over at once.
    TimeSet(WorldTime),
    /// All blocks that are falling where the client can see them, in each tick in which there are
    /// any, and once with none after that. Takes the place of the last message of this kind.
    /// Shared, so that the server can use the list again once the client is done with it.
    FallingBlocks(Arc<Vec<FallingBlock>>),
    /// What is in all slots that the player can reach. Sent after every tick that changed it, and
    /// in answer to whatever the client did with its items.
    InventorySlots(Box<InventorySlots>),
    /// The slot of the hotbar that the player held when they were last here. Sent once, after
    /// [`Welcome`](Self::Welcome).
    HeldSlot(u8),
    /// The player looks into something with slots of its own. What is in them follows as
    /// [`InventorySlots`](Self::InventorySlots). Takes the place of any that was open.
    ContainerOpened {
        container: ContainerId,
        /// One for each of its slots.
        rules: Vec<SlotRule>,
    },
    /// It is not open any more, by the player's own doing or not.
    ContainerClosed(ContainerId),
    /// Items on the ground that came into sight, moved, changed or went away. Shared, so that the
    /// server can use the lists again once the client is done with them.
    DroppedItems(Arc<DroppedItems>),
    /// All blocks that others are digging at where the client can see them, each time that
    /// changes. Takes the place of the last message of this kind.
    Cracks(Vec<Crack>),
    /// How the player is. Sent when it changes, and at the start.
    Vitals(Vitals),
    /// The server has put the player somewhere else: not a disagreement about a move, so
    /// nothing is replayed. What the client did before this is old news.
    Teleported {
        /// Centre of the feet.
        position: DVec3,
        yaw: f32,
        pitch: f32,
    },
    /// Something has struck the player and throws them this way, in blocks per second.
    Knockback(Vec3),
}

/// How far somebody has come at digging a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crack {
    pub pos: BlockPos,
    /// 0 when they begin, up to 9 when it is about to give way.
    pub stage: u8,
}

/// A block on its way down.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FallingBlock {
    pub state: BlockState,
    /// The middle of its underside, now.
    pub position: DVec3,
    /// How far it has come in the last tick.
    pub moved: Vec3,
}
