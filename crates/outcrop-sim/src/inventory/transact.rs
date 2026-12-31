//! The one way for items to go from slot to slot.

use outcrop_content::{ItemProps, ItemRegistry};
use outcrop_protocol::{ContainerId, HOTBAR_SLOTS, InventoryAction, Slot, SlotRule};
use outcrop_types::ItemStack;

use super::{Container, FIRST_ARMOUR, Inventory, SLOTS, fill, more, of, room, takes};

/// The action was not possible, and nothing has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

/// All slots that a player can reach.
pub struct Reach<'a> {
    pub own: &'a mut Inventory,
    /// What is open, and the number by which this player knows it.
    pub open: Option<(ContainerId, &'a mut dyn Container)>,
}

/// Does what a player asks with the items in reach, all of it or nothing. Returns what has left
/// the slots, which the caller has to put on the ground.
///
/// Nothing is believed: neither the slots nor the counts have to exist.
/// [`Close`](InventoryAction::Close) only empties the pointer. The caller closes the container.
pub fn transact(
    reach: &mut Reach,
    action: &InventoryAction,
    items: &ItemRegistry,
    creative: bool,
) -> Result<Option<ItemStack>, Refused> {
    match *action {
        InventoryAction::Move { from, to, count } => {
            let stack = reach.get(from)?.ok_or(Refused)?;
            if count == 0 || count > stack.count.get() {
                return Err(Refused);
            }
            reach.shift(from, to, stack, count, items)?;
        }
        InventoryAction::Split { from, to } => {
            let stack = reach.get(from)?.ok_or(Refused)?;
            reach.shift(from, to, stack, stack.count.get().div_ceil(2), items)?;
        }
        InventoryAction::Swap { a, b } => {
            let (in_a, in_b) = (reach.get(a)?, reach.get(b)?);
            if a == b || in_a == in_b {
                return Err(Refused);
            }
            for (stack, to) in [(in_a, b), (in_b, a)] {
                if let Some(stack) = stack
                    && !takes(reach.rule(to), props(stack, items)?)
                {
                    return Err(Refused);
                }
            }
            reach.set(a, in_b);
            reach.set(b, in_a);
        }
        InventoryAction::QuickMove { from } => {
            let stack = reach.get(from)?.ok_or(Refused)?;
            let props = props(stack, items)?;
            let left = match &mut reach.open {
                Some((_, open)) if from.container == ContainerId::PLAYER => {
                    let all = 0..open.len();
                    fill(*open, all, stack, props)
                }
                _ => {
                    let from_hotbar = from.container == ContainerId::PLAYER
                        && usize::from(from.index) < HOTBAR_SLOTS;
                    let from_main = from.container == ContainerId::PLAYER && !from_hotbar;
                    let to = if from_hotbar {
                        HOTBAR_SLOTS..FIRST_ARMOUR
                    } else if from_main {
                        0..HOTBAR_SLOTS
                    } else {
                        0..FIRST_ARMOUR
                    };
                    fill(reach.own, to, stack, props)
                }
            };
            if left == Some(stack) {
                return Err(Refused);
            }
            reach.set(from, left);
        }
        InventoryAction::Drop { from, count } => {
            let stack = reach.get(from)?.ok_or(Refused)?;
            // On the ground nobody could see it, or pick it up.
            props(stack, items)?;
            let left = stack.count.get().checked_sub(count).ok_or(Refused)?;
            let thrown = of(stack, count).ok_or(Refused)?;
            reach.set(from, of(stack, left));
            return Ok(Some(thrown));
        }
        InventoryAction::Collect { to } => {
            let first = reach.get(to)?.ok_or(Refused)?;
            let props = props(first, items)?;
            if !takes(reach.rule(to), props) {
                return Err(Refused);
            }
            let mut stack = first;
            // Full stacks last, so that few of them are broken.
            for full in [false, true] {
                for from in reach.slots() {
                    let Some(there) = reach.get(from)?.filter(|_| from != to) else {
                        continue;
                    };
                    let is_full = there.count >= props.max_stack;
                    let output = reach.rule(from) == SlotRule::Output;
                    let count = room(Some(stack), there, props).min(there.count.get());
                    if is_full != full || output || count == 0 {
                        continue;
                    }
                    reach.set(from, of(there, there.count.get() - count));
                    stack = more(Some(stack), stack, count).unwrap_or(stack);
                }
            }
            if stack == first {
                return Err(Refused);
            }
            reach.set(to, Some(stack));
        }
        InventoryAction::Spread {
            from,
            ref to,
            one_each,
        } => {
            let stack = reach.get(from)?.ok_or(Refused)?;
            let props = props(stack, items)?;
            // No more than there are. This also bounds the search for doubles.
            if to.len() > SLOTS + usize::from(u8::MAX) {
                return Err(Refused);
            }
            let mut takers = 0;
            for (i, &slot) in to.iter().enumerate() {
                let there = reach.get(slot)?;
                if slot == from || to[..i].contains(&slot) {
                    return Err(Refused);
                }
                takers += usize::from(reach.room(slot, there, stack, props) > 0);
            }
            let mut left = stack.count.get();
            let share = match takers {
                0 => return Err(Refused),
                _ if one_each => 1,
                // More slots than items: the first ones get one.
                takers => (usize::from(left) / takers).max(1) as u8,
            };
            for &slot in to {
                let there = reach.get(slot)?;
                let count = (reach.room(slot, there, stack, props)).min(share).min(left);
                if count > 0 {
                    reach.set(slot, more(there, stack, count));
                    left -= count;
                }
            }
            reach.set(from, of(stack, left));
        }
        InventoryAction::Create { to, stack } => {
            let own = [ContainerId::PLAYER, ContainerId::CURSOR].contains(&to.container);
            let there = reach.get(to)?;
            if !creative || !own || there == stack {
                return Err(Refused);
            }
            if let Some(stack) = stack {
                let props = props(stack, items)?;
                if stack.count > props.max_stack || !takes(reach.rule(to), props) {
                    return Err(Refused);
                }
            }
            reach.set(to, stack);
        }
        InventoryAction::Close => {
            let Some(stack) = reach.own.cursor() else {
                return Ok(None);
            };
            reach.own.set_cursor(None);
            let left = reach.own.add(stack, items);
            if props(stack, items).is_err() {
                // Without room it stays on the pointer.
                reach.own.set_cursor(left);
                return Ok(None);
            }
            return Ok(left);
        }
        // Newer than this server.
        _ => return Err(Refused),
    }
    Ok(None)
}

/// Items that nothing is known about stay where they are.
fn props(stack: ItemStack, items: &ItemRegistry) -> Result<&ItemProps, Refused> {
    items.get(stack.item).ok_or(Refused)
}

impl Reach<'_> {
    /// What is in a slot, if there is such a slot.
    fn get(&self, Slot { container, index }: Slot) -> Result<Option<ItemStack>, Refused> {
        let slot = usize::from(index);
        match &self.open {
            _ if container == ContainerId::CURSOR && slot == 0 => Ok(self.own.cursor()),
            _ if container == ContainerId::PLAYER && slot < SLOTS => Ok(self.own.get(slot)),
            Some((id, open)) if *id == container && slot < open.len() => Ok(open.get(slot)),
            _ => Err(Refused),
        }
    }

    /// Only for slots that [`Self::get`] has found.
    fn set(&mut self, Slot { container, index }: Slot, stack: Option<ItemStack>) {
        match &mut self.open {
            _ if container == ContainerId::CURSOR => self.own.set_cursor(stack),
            _ if container == ContainerId::PLAYER => self.own.set(index.into(), stack),
            Some((_, open)) => open.set(index.into(), stack),
            None => {}
        }
    }

    fn rule(&self, Slot { container, index }: Slot) -> SlotRule {
        match &self.open {
            _ if container == ContainerId::CURSOR => SlotRule::Any,
            _ if container == ContainerId::PLAYER => self.own.rule(index.into()),
            Some((_, open)) => open.rule(index.into()),
            None => SlotRule::Output,
        }
    }

    /// How many of a stack a slot takes.
    fn room(
        &self,
        slot: Slot,
        there: Option<ItemStack>,
        stack: ItemStack,
        props: &ItemProps,
    ) -> u8 {
        if takes(self.rule(slot), props) {
            room(there, stack, props)
        } else {
            0
        }
    }

    /// All slots but the pointer, those of the open container first.
    fn slots(&self) -> impl Iterator<Item = Slot> + use<> {
        let open = self.open.as_ref().map(|(id, open)| (*id, open.len()));
        let (id, len) = open.unwrap_or((ContainerId::PLAYER, 0));
        let open = (0..len).map(move |index| Slot::new(id, index as u8));
        open.chain((0..SLOTS).map(|index| Slot::own(index as u8)))
    }

    /// Moves up to `count` of the stack that is in `from`.
    fn shift(
        &mut self,
        from: Slot,
        to: Slot,
        stack: ItemStack,
        count: u8,
        items: &ItemRegistry,
    ) -> Result<(), Refused> {
        let there = self.get(to)?;
        let count = (self.room(to, there, stack, props(stack, items)?)).min(count);
        if from == to || count == 0 {
            return Err(Refused);
        }
        self.set(from, of(stack, stack.count.get() - count));
        self.set(to, more(there, stack, count));
        Ok(())
    }
}
