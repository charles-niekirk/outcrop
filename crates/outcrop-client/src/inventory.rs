//! What the player carries, ahead of the server.
//!
//! What the player does with items is seen at once. [`Carried`] keeps what the server last said
//! and, in order, everything that it has not answered. What is shown is always the one with the
//! other done to it, by the rules that the server goes by. So if the server saw it otherwise, such
//! as somebody else having been faster, the next word from it puts all of that right.

use std::collections::VecDeque;

use outcrop_content::Content;
use outcrop_physics::is_breakable;
use outcrop_protocol::{
    ContainerId, HOTBAR_SLOTS, InventoryAction, InventorySlots, Slot, SlotRule,
};
use outcrop_sim::inventory::{Container, Inventory, Reach, Slots, transact};
use outcrop_sim::wear_tool;
use outcrop_types::{ItemId, ItemStack, Result};

use crate::{Action, ActionState, Client};

impl Client {
    /// The buttons that hold a slot of the hotbar, and the one that throws what is held.
    pub(crate) fn use_hotbar(&mut self, actions: &ActionState) -> Result<()> {
        for (action, slot) in Action::SLOTS.into_iter().zip(0..) {
            if actions.pressed(action) {
                self.hold(slot)?;
            }
        }
        if actions.pressed(Action::Drop) {
            let from = Slot::own(self.items().own().held_slot());
            self.act(InventoryAction::Drop { from, count: 1 })?;
        }
        Ok(())
    }
}

/// More than anybody does before the server answers. After that they have to wait.
const MOST_WAITING: usize = 256;

/// Everything within reach.
#[derive(Clone, Debug, Default)]
struct Stock {
    own: Inventory,
    open: Option<(ContainerId, Slots)>,
}

impl Stock {
    /// Returns whether anything came of it. What is thrown away is the server's from then on.
    fn apply(&mut self, doing: &Doing, content: &Content, creative: bool) -> bool {
        match doing {
            Doing::Action(action) => {
                let mut reach = Reach {
                    own: &mut self.own,
                    open: (self.open.as_mut())
                        .map(|(id, slots)| (*id, slots as &mut dyn Container)),
                };
                let done = transact(&mut reach, action, &content.items, creative);
                if done.is_ok() && *action == InventoryAction::Close {
                    self.open = None;
                }
                done.is_ok()
            }
            Doing::Place { slot, item } => self.own.use_one(*slot, *item),
            Doing::Wear { slot, item } => wear_tool(&mut self.own, *slot, *item, &content.tools),
        }
    }
}

/// Something that the server has not answered.
#[derive(Clone, Debug)]
enum Doing {
    Action(InventoryAction),
    /// A block out of this slot was placed.
    Place {
        slot: u8,
        item: ItemId,
    },
    /// The tool in this slot has dug a block.
    Wear {
        slot: u8,
        item: ItemId,
    },
}

/// The player's items as they see them.
#[derive(Debug, Default)]
pub struct Carried {
    /// What the server said last.
    told: Stock,
    /// The same with all that waits done to it.
    shown: Stock,
    /// With the numbers under which the server knows them, oldest first.
    waiting: VecDeque<(u32, Doing)>,
    creative: bool,
    /// Whether the server has said for the first time what there is, and nobody has looked.
    news: bool,
    known: bool,
    /// Whether the server has said which slot the player held, which it does when they join.
    told_slot: bool,
    /// Whether they have chosen one themselves.
    chose_slot: bool,
    /// Items that place a block which can be taken back, in their order.
    palette: Vec<ItemId>,
}

impl Carried {
    pub(crate) fn new(content: &Content) -> Self {
        let items = (0..content.items.len()).map(|i| ItemId(i as u16));
        let palette = items.filter(|item| {
            let places = content.items.get(*item).and_then(|item| item.places);
            // What can neither be broken nor built over could never be taken back.
            places.is_some_and(|state| {
                let props = content.blocks.props(state);
                is_breakable(props) || props.replaceable
            })
        });
        Self {
            palette: palette.collect(),
            ..Self::default()
        }
    }

    /// What the player carries.
    pub fn own(&self) -> &Inventory {
        &self.shown.own
    }

    /// What is open, and the number to use for its slots.
    pub fn open(&self) -> Option<(ContainerId, &Slots)> {
        self.shown.open.as_ref().map(|(id, slots)| (*id, slots))
    }

    /// The nine slots at the bottom of the screen.
    pub fn hotbar(&self) -> &[Option<ItemStack>; HOTBAR_SLOTS] {
        &self.shown.own.items().hotbar
    }

    /// What the player holds.
    pub fn held(&self) -> Option<ItemStack> {
        self.shown.own.held()
    }

    /// How many things the server has not answered.
    pub fn unanswered(&self) -> usize {
        self.waiting.len()
    }

    /// Whether items are free.
    pub fn is_creative(&self) -> bool {
        self.creative
    }

    /// The items that place a block which can be taken back, which are those that creative mode
    /// offers of all that place something.
    pub fn palette(&self) -> &[ItemId] {
        &self.palette
    }

    /// Whether the player starts with nothing at all in a world where that makes no sense. True
    /// at most once.
    pub(crate) fn needs_a_block(&mut self) -> bool {
        std::mem::take(&mut self.news)
            && self.creative
            && self.waiting.is_empty()
            && self.shown.own.has_nothing()
    }

    pub(crate) fn set_creative(&mut self, creative: bool) {
        self.creative = creative;
    }

    /// What to do to have this item in the hand, if that is possible: any at all in creative
    /// mode, but none that places what could not be taken back, and otherwise one that is there.
    pub(crate) fn take(&self, item: ItemId, content: &Content) -> Option<Take> {
        let own = &self.shown.own;
        if own.held().is_some_and(|held| held.item == item) {
            return Some(Take::Nothing);
        }
        let hand = Slot::own(own.held_slot());
        if self.creative {
            let places = content.items.get(item)?.places.is_some();
            let stack = ItemStack::new(item, 1);
            return (!places || self.palette.contains(&item))
                .then_some(Take::Do(InventoryAction::Create { to: hand, stack }));
        }
        let is_it = |slot: &usize| own.get(*slot).is_some_and(|stack| stack.item == item);
        let slot = (0..own.len()).find(is_it)?;
        Some(if slot < HOTBAR_SLOTS {
            Take::Hold(slot as u8)
        } else {
            Take::Do(InventoryAction::Swap {
                a: Slot::own(slot as u8),
                b: hand,
            })
        })
    }

    /// What to do to hold the slot after the one that is held, or the one before it.
    pub(crate) fn step(&self, forwards: bool) -> Take {
        let slot = usize::from(self.shown.own.held_slot());
        let on = if forwards { 1 } else { HOTBAR_SLOTS - 1 };
        Take::Hold(((slot + on) % HOTBAR_SLOTS) as u8)
    }

    /// The player chooses a slot.
    pub(crate) fn hold(&mut self, slot: u8) {
        self.chose_slot = true;
        self.told.own.hold(slot);
        self.shown.own.hold(slot);
    }

    /// The server says which slot it is. The first time, it does not know yet what the player has
    /// chosen since they joined, and hears of that soon.
    pub(crate) fn hear_slot(&mut self, slot: u8) {
        let first = !std::mem::replace(&mut self.told_slot, true);
        if !(first && self.chose_slot) {
            self.told.own.hold(slot);
            self.shown.own.hold(slot);
        }
    }

    /// Whether the server is known to agree that this is the slot.
    pub(crate) fn is_held(&self, slot: u8) -> bool {
        (self.told_slot || self.chose_slot) && slot == self.shown.own.held_slot()
    }

    /// Whether something would come of it.
    pub(crate) fn allows(&self, action: &InventoryAction, content: &Content) -> bool {
        let doing = Doing::Action(action.clone());
        self.waiting.len() < MOST_WAITING
            && self.shown.clone().apply(&doing, content, self.creative)
    }

    /// Shows an action that is on its way to the server under this number.
    pub(crate) fn act(&mut self, seq: u32, action: InventoryAction, content: &Content) {
        self.predict(seq, Doing::Action(action), content);
    }

    /// The same for a block out of the hand. In creative mode there are always more.
    pub(crate) fn place(&mut self, seq: u32, content: &Content) {
        if let Some(held) = self.held().filter(|_| !self.creative) {
            let slot = self.shown.own.held_slot();
            let item = held.item;
            self.predict(seq, Doing::Place { slot, item }, content);
        }
    }

    /// The same for the wear of the tool in the hand, if there is one.
    pub(crate) fn wear(&mut self, seq: u32, content: &Content) {
        if let Some(held) = self.held().filter(|_| !self.creative) {
            let (slot, item) = (self.shown.own.held_slot(), held.item);
            self.predict(seq, Doing::Wear { slot, item }, content);
        }
    }

    fn predict(&mut self, seq: u32, doing: Doing, content: &Content) {
        self.shown.apply(&doing, content, self.creative);
        self.waiting.push_back((seq, doing));
    }

    /// The server says what there is.
    pub(crate) fn hear(&mut self, slots: &InventorySlots, content: &Content) {
        self.news |= !std::mem::replace(&mut self.known, true);
        self.told.own = Inventory::new(slots.own, self.told.own.held_slot());
        if let (Some((id, there)), Some((open, stacks))) = (&mut self.told.open, &slots.open)
            && id == open
        {
            there.assign(stacks);
        }
        // Numbers go round some day.
        let is_answered = |seq: u32| slots.answered.wrapping_sub(seq) < u32::MAX / 2;
        while (self.waiting.front()).is_some_and(|(seq, _)| is_answered(*seq)) {
            self.waiting.pop_front();
        }
        self.redo(content);
    }

    /// Another container is open, or none.
    pub(crate) fn hear_open(
        &mut self,
        open: Option<(ContainerId, Vec<SlotRule>)>,
        content: &Content,
    ) {
        self.told.open = open.map(|(id, rules)| (id, Slots::new(rules)));
        self.redo(content);
    }

    /// What the server last said is open.
    pub(crate) fn told_open(&self) -> Option<ContainerId> {
        self.told.open.as_ref().map(|(id, _)| *id)
    }

    fn redo(&mut self, content: &Content) {
        self.shown.clone_from(&self.told);
        for (_, doing) in &self.waiting {
            // What is not possible any more is refused by the server too.
            self.shown.apply(doing, content, self.creative);
        }
    }
}

/// How something gets into the hand.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Take {
    /// It is there.
    Nothing,
    Hold(u8),
    Do(InventoryAction),
}
