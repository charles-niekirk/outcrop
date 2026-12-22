use std::num::NonZeroU8;

use serde::{Deserialize, Serialize};

use crate::ItemId;

/// Some items of one kind. An empty slot is `Option::<ItemStack>::None`, so a stack of zero
/// cannot be represented.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ItemStack {
    pub item: ItemId,
    pub count: NonZeroU8,
    /// Durability used up so far. Zero for items that do not wear out.
    pub damage: u16,
}

impl ItemStack {
    /// `None` when `count` is zero.
    pub const fn new(item: ItemId, count: u8) -> Option<Self> {
        match NonZeroU8::new(count) {
            Some(count) => Some(Self {
                item,
                count,
                damage: 0,
            }),
            None => None,
        }
    }
}
