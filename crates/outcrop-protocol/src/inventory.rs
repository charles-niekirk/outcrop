//! What players carry, and what they may ask to have done with it.

use glam::DVec3;
use outcrop_types::{EntityId, ItemStack};
use serde::{Deserialize, Serialize};

/// Slots at the bottom of the screen, of which the player holds one.
pub const HOTBAR_SLOTS: usize = 9;
/// The other slots that take anything.
pub const MAIN_SLOTS: usize = 27;
/// Slots for what a player wears. Nothing goes there yet.
pub const ARMOUR_SLOTS: usize = 4;

/// Something with slots that a player can reach, as numbered for that player. One that is opened
/// gets a number that was not used for a long time, so that whatever was meant for the last one
/// does not end up in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContainerId(pub u8);

impl ContainerId {
    /// What the player carries: the hotbar, then the main slots, then the armour.
    pub const PLAYER: Self = Self(0);
    /// The stack that hangs on the pointer while a screen is open. It is slot 0 of this.
    pub const CURSOR: Self = Self(u8::MAX);
}

/// One slot of a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Slot {
    pub container: ContainerId,
    pub index: u8,
}

impl Slot {
    pub const CURSOR: Self = Self::new(ContainerId::CURSOR, 0);

    pub const fn new(container: ContainerId, index: u8) -> Self {
        Self { container, index }
    }

    /// A slot of what the player carries.
    pub const fn own(index: u8) -> Self {
        Self::new(ContainerId::PLAYER, index)
    }
}

/// What a slot takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SlotRule {
    #[default]
    Any,
    /// Nothing. What comes out of a furnace can only be taken.
    Output,
    /// What burns.
    Fuel,
    /// What is worn. There is no such thing yet, so nothing.
    Armour,
}

/// One thing done with items, all of it or nothing. None of these makes an item or destroys one,
/// but for [`Create`](Self::Create), and what leaves the slots lies on the ground after that.
///
/// It is refused if a slot does not exist or its container is not open, if there is less in a
/// slot than is asked for, and if nothing would change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum InventoryAction {
    /// Puts `count` items on top of what is in another slot, which is nothing or the same. If
    /// there is less room than that, the others stay.
    Move { from: Slot, to: Slot, count: u8 },
    /// The same with half of the stack, rounded up.
    Split { from: Slot, to: Slot },
    /// Changes what is in two slots, one of which may be empty.
    Swap { a: Slot, b: Slot },
    /// Sends a stack to the other side: into the open container or out of it, or from the hotbar
    /// to the main slots or back. What has no room stays.
    QuickMove { from: Slot },
    /// Throws items to the ground.
    Drop { from: Slot, count: u8 },
    /// Fills a stack up with the same items out of all other slots.
    Collect { to: Slot },
    /// Deals a stack out to several slots, one to each or as many as there are for all alike. A
    /// slot that takes none is passed over. What is left stays.
    Spread {
        from: Slot,
        to: Vec<Slot>,
        one_each: bool,
    },
    /// Puts any stack into one of the player's own slots, or empties it, whatever was there. Only
    /// in creative mode, where items are free.
    Create { to: Slot, stack: Option<ItemStack> },
    /// The player leaves the screen. What hangs on the pointer goes back to their slots, or to
    /// the ground if there is no room, and the container that is open closes.
    Close,
}

/// Everything in reach of a player, as it is now. In one message, so that nothing is ever seen in
/// two places or in none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventorySlots {
    /// Counts up by one with every such message.
    pub revision: u32,
    /// The number of the last action or edit that this takes into account. The client drops what
    /// it only believed up to there, and does everything after it once more on top of this.
    pub answered: u32,
    pub own: PlayerItems,
    /// What is in the slots of the container that is open, if one is.
    pub open: Option<(ContainerId, Vec<Option<ItemStack>>)>,
}

/// What a player carries, as it is saved. In several parts, as serde only knows arrays of up to 32.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerItems {
    pub hotbar: [Option<ItemStack>; HOTBAR_SLOTS],
    pub main: [Option<ItemStack>; MAIN_SLOTS],
    pub armour: [Option<ItemStack>; ARMOUR_SLOTS],
    /// What hangs on the pointer.
    pub cursor: Option<ItemStack>,
}

/// Changes to the items that a client sees on the ground.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DroppedItems {
    /// New ones, and those that have moved or have become more or fewer.
    pub seen: Vec<DroppedItem>,
    /// Those that are not there or not in sight any more.
    pub gone: Vec<EntityId>,
}

/// Items that lie on the ground or are on their way there.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DroppedItem {
    pub id: EntityId,
    pub stack: ItemStack,
    /// The middle of its underside.
    pub position: DVec3,
}
