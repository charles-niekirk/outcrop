use glam::DVec3;
use outcrop_types::{BlockPos, BlockState, ItemStack};

/// What was still going to happen in a [`Column`](crate::Column) when it was put away.
///
/// Only a column on its way to the disk or back carries this. The server takes it out when the
/// column is loaded, and nobody else needs it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending {
    /// Places that have changed and whose neighbours have not been told, in any order.
    pub changed: Vec<BlockPos>,
    /// Each place at most once, those that are due first at the front.
    pub ticks: Vec<PendingTick>,
    pub falling: Vec<PendingFall>,
    pub items: Vec<PendingItem>,
}

/// A block that is to do something after a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingTick {
    pub pos: BlockPos,
    /// Ticks from when the column is loaded.
    pub delay: u32,
    /// Of those that are due together, the lowest goes first.
    pub priority: u8,
}

/// A block that has left its place and has not landed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingFall {
    pub state: BlockState,
    /// The middle of its underside.
    pub position: DVec3,
    /// Blocks per second, upwards.
    pub speed: f64,
}

/// Items on the ground, or on their way there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingItem {
    pub stack: ItemStack,
    /// The middle of its underside.
    pub position: DVec3,
    /// Blocks per second.
    pub velocity: DVec3,
    /// Ticks until it vanishes.
    pub left: u32,
}

impl Pending {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty()
            && self.ticks.is_empty()
            && self.falling.is_empty()
            && self.items.is_empty()
    }
}
