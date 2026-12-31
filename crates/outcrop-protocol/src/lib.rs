//! Contract between client and server: messages, transports, storage and generation traits.
//!
//! The client and the server share no mutable state. Everything that crosses between them is a
//! [`ClientMsg`] or a [`ServerMsg`], so a real network can replace the in-process transport.
//! Like `outcrop-types`, changes here are **additive only**: append enum variants at the end.

mod inventory;
mod messages;
mod traits;
mod vitals;

pub use inventory::{
    ARMOUR_SLOTS, ContainerId, DroppedItem, DroppedItems, HOTBAR_SLOTS, InventoryAction,
    InventorySlots, MAIN_SLOTS, PlayerItems, Slot, SlotRule,
};
pub use messages::{ClientMsg, Crack, FallingBlock, MoveInput, PROTOCOL_VERSION, ServerMsg};
pub use traits::{
    ClientTransport, ColumnGenerator, PlayerData, ServerTransport, WorldMeta, WorldStore,
};
pub use vitals::{AIR_TICKS, MAX_AIR, MAX_FOOD, MAX_HEALTH, PlayerVitals, Vitals};
