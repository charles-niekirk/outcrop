//! What players carry, and whatever else has slots.
//!
//! Items change places only through [`transact`], which does all of an [`InventoryAction`] or
//! nothing, and through the few functions of [`Inventory`] that say in their result what they did
//! not take. So nothing here makes an item or loses one.
//!
//! The rules know neither messages nor players. The server judges by them, and a client uses the
//! same ones to show at once what the server is going to say.

mod dropped;
mod open;
mod play;
mod transact;

use std::num::NonZeroU8;

use outcrop_content::{ItemProps, ItemRegistry};
use outcrop_protocol::{ARMOUR_SLOTS, HOTBAR_SLOTS, MAIN_SLOTS, PlayerItems, SlotRule};
use outcrop_types::{ItemId, ItemStack};

pub(crate) use dropped::{Ground, SeenItems, send as send_dropped, update as update_dropped};
pub use open::ContainerKey;
pub(crate) use open::{Containers, Viewing};
pub(crate) use play::{Carrier, Hands, send};
pub use transact::{Reach, Refused, transact};

/// Slots of an [`Inventory`].
pub const SLOTS: usize = HOTBAR_SLOTS + MAIN_SLOTS + ARMOUR_SLOTS;
const FIRST_ARMOUR: usize = HOTBAR_SLOTS + MAIN_SLOTS;

/// Something with slots: a chest, a furnace, a grid to craft in, or a player.
pub trait Container: Send + Sync {
    /// How many slots it has. Always the same, and at most 255.
    fn len(&self) -> usize;
    /// What is in a slot. There is nothing in one that it does not have.
    fn get(&self, slot: usize) -> Option<ItemStack>;
    /// Puts this into a slot, whatever was there and whether or not it belongs there. The rules
    /// are for whoever calls this.
    fn set(&mut self, slot: usize, stack: Option<ItemStack>);
    /// What may be put into a slot.
    fn rule(&self, _slot: usize) -> SlotRule {
        SlotRule::Any
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Whether an item may be put into a slot with this rule.
pub fn takes(rule: SlotRule, item: &ItemProps) -> bool {
    match rule {
        SlotRule::Any => true,
        SlotRule::Fuel => item.burns > 0,
        // Whatever else there will be takes nothing until it says what.
        _ => false,
    }
}

/// How many of a stack go on top of what is in a slot. None if that is something else.
fn room(there: Option<ItemStack>, stack: ItemStack, props: &ItemProps) -> u8 {
    let most = props.max_stack.get();
    match there {
        None => most,
        Some(there) if there.item == stack.item && there.damage == stack.damage => {
            most.saturating_sub(there.count.get())
        }
        Some(_) => 0,
    }
}

/// `count` of these, nothing if that is zero.
fn of(stack: ItemStack, count: u8) -> Option<ItemStack> {
    NonZeroU8::new(count).map(|count| ItemStack { count, ..stack })
}

/// The stack with that many more. The caller has made sure of the room.
fn more(there: Option<ItemStack>, stack: ItemStack, count: u8) -> Option<ItemStack> {
    let before = there.map_or(0, |there| there.count.get());
    of(stack, before.saturating_add(count))
}

/// Puts as much of a stack as fits into the slots in `range`: on top of the same items first,
/// then into empty slots. Returns what is left.
fn fill(
    into: &mut (impl Container + ?Sized),
    range: impl Iterator<Item = usize> + Clone,
    stack: ItemStack,
    props: &ItemProps,
) -> Option<ItemStack> {
    let mut left = stack.count.get();
    for empty in [false, true] {
        for slot in range.clone() {
            let there = into.get(slot);
            if left == 0 || there.is_none() != empty || !takes(into.rule(slot), props) {
                continue;
            }
            let count = room(there, stack, props).min(left);
            if count > 0 {
                into.set(slot, more(there, stack, count));
                left -= count;
            }
        }
    }
    of(stack, left)
}

/// What a player carries: the hotbar, then the main slots, then the armour, and the stack that
/// hangs on the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    items: PlayerItems,
    held: u8,
}

impl Inventory {
    /// What was saved. A slot that does not exist is the first one.
    pub fn new(items: PlayerItems, held: u8) -> Self {
        let mut inventory = Self { items, held: 0 };
        inventory.hold(held);
        inventory
    }

    /// To be saved.
    pub fn items(&self) -> &PlayerItems {
        &self.items
    }

    /// The slot of the hotbar that the player holds.
    pub fn held_slot(&self) -> u8 {
        self.held
    }

    /// Returns false if the hotbar has no such slot.
    pub fn hold(&mut self, slot: u8) -> bool {
        let known = usize::from(slot) < HOTBAR_SLOTS;
        if known {
            self.held = slot;
        }
        known
    }

    /// What the player holds.
    pub fn held(&self) -> Option<ItemStack> {
        self.get(usize::from(self.held))
    }

    pub fn cursor(&self) -> Option<ItemStack> {
        self.items.cursor
    }

    pub fn set_cursor(&mut self, stack: Option<ItemStack>) {
        self.items.cursor = stack;
    }

    /// Uses up one of the items in a slot. Returns false if there is no such item.
    pub fn use_one(&mut self, slot: u8, item: ItemId) -> bool {
        let slot = usize::from(slot);
        let Some(there) = self.get(slot).filter(|there| there.item == item) else {
            return false;
        };
        self.set(slot, of(there, there.count.get() - 1));
        true
    }

    /// Takes in as much as fits and returns what is left. What nothing is known about goes into a
    /// slot of its own, as it is.
    pub fn add(&mut self, stack: ItemStack, items: &ItemRegistry) -> Option<ItemStack> {
        match items.get(stack.item) {
            Some(props) => fill(self, 0..FIRST_ARMOUR, stack, props),
            None => {
                let empty = (0..FIRST_ARMOUR).find(|&slot| self.get(slot).is_none());
                let Some(slot) = empty else {
                    return Some(stack);
                };
                self.set(slot, Some(stack));
                None
            }
        }
    }

    /// Whether any of these would fit.
    pub fn has_room_for(&self, stack: ItemStack, items: &ItemRegistry) -> bool {
        let Some(props) = items.get(stack.item) else {
            return false;
        };
        (0..FIRST_ARMOUR).any(|slot| room(self.get(slot), stack, props) > 0)
    }

    /// Whether there is nothing at all.
    pub fn has_nothing(&self) -> bool {
        self.items == PlayerItems::default()
    }

    fn slot(&self, slot: usize) -> Option<&Option<ItemStack>> {
        let PlayerItems {
            hotbar,
            main,
            armour,
            ..
        } = &self.items;
        (hotbar.iter().chain(main).chain(armour)).nth(slot)
    }
}

impl Container for Inventory {
    fn len(&self) -> usize {
        SLOTS
    }

    fn get(&self, slot: usize) -> Option<ItemStack> {
        *self.slot(slot)?
    }

    fn set(&mut self, slot: usize, stack: Option<ItemStack>) {
        let PlayerItems {
            hotbar,
            main,
            armour,
            ..
        } = &mut self.items;
        if let Some(there) = (hotbar.iter_mut().chain(main).chain(armour)).nth(slot) {
            *there = stack;
        }
    }

    fn rule(&self, slot: usize) -> SlotRule {
        if slot < FIRST_ARMOUR {
            SlotRule::Any
        } else {
            SlotRule::Armour
        }
    }
}

/// Slots with a rule for each and nothing else. A chest is no more than this, and it is what a
/// client knows of any container.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Slots {
    stacks: Vec<Option<ItemStack>>,
    rules: Vec<SlotRule>,
}

impl Slots {
    /// Empty slots with these rules. Those after the 255th are left out.
    pub fn new(mut rules: Vec<SlotRule>) -> Self {
        rules.truncate(usize::from(u8::MAX));
        Self {
            stacks: vec![None; rules.len()],
            rules,
        }
    }

    /// Takes over what is in the slots.
    pub fn assign(&mut self, stacks: &[Option<ItemStack>]) {
        for (slot, there) in self.stacks.iter_mut().enumerate() {
            *there = stacks.get(slot).copied().flatten();
        }
    }
}

impl Container for Slots {
    fn len(&self) -> usize {
        self.stacks.len()
    }

    fn get(&self, slot: usize) -> Option<ItemStack> {
        *self.stacks.get(slot)?
    }

    fn set(&mut self, slot: usize, stack: Option<ItemStack>) {
        if let Some(there) = self.stacks.get_mut(slot) {
            *there = stack;
        }
    }

    fn rule(&self, slot: usize) -> SlotRule {
        self.rules.get(slot).copied().unwrap_or(SlotRule::Output)
    }
}
