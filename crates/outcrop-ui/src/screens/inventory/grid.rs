//! Grids of item slots, and what the player does with them: the part that every screen with slots
//! has in common.

use std::ops::Range;

use outcrop_protocol::{ContainerId, InventoryAction, Slot as SlotRef, SlotRule};
use outcrop_types::ItemStack;

use super::Items;
use crate::{Gesture, PointerButton, Rect, Ui, Width, raw};

/// Seconds within which a second click on a slot gathers.
const DOUBLE: f32 = 0.35;
/// The most slots that stand next to each other in a grid.
pub const MOST_COLUMNS: usize = 16;
/// Pixels from one slot of a grid to the next.
pub const PITCH: i32 = 24;

/// A drag that has not ended: the slots that the stack on the pointer is to be dealt out to.
#[derive(Debug)]
struct Drag {
    button: PointerButton,
    /// Where the button went down.
    from: SlotRef,
    slots: Vec<SlotRef>,
}

/// What one screen keeps about what is done with its grids. One of these for all of them:
/// [`begin`](Self::begin), then [`slot_grid`](Self::slot_grid) as often as there are grids, then
/// [`end`](Self::end).
///
/// - A click takes a stack on the pointer, and the next puts it down. With the other button it
///   takes half, and puts down one.
/// - Dragged over several slots, the stack is dealt out to them at release, in one action: alike,
///   or one each with the other button.
/// - With [`UiEvent::Shift`](crate::UiEvent::Shift) a click sends a stack across.
/// - A second click soon after taking a stack gathers more of the same.
/// - A click next to the screen throws what is on the pointer: all of it, or one with the other
///   button.
///
/// Without a pointer: Confirm and Alternate click, [`UiEvent::Mark`](crate::UiEvent::Mark) marks
/// the slots to deal out to before Confirm or Alternate deals, and
/// [`UiEvent::Throw`](crate::UiEvent::Throw) throws one item, or with Shift the whole stack.
#[derive(Debug, Default)]
pub struct Gestures {
    drag: Option<Drag>,
    marks: Vec<SlotRef>,
    /// The slot whose stack the last click took, and how long ago.
    taken: Option<(SlotRef, f32)>,
}

impl Gestures {
    /// Call before the first grid, in every frame.
    pub fn begin(&mut self, items: &Items, elapsed: f32) {
        if let Some((_, ago)) = &mut self.taken {
            *ago += elapsed;
        }
        self.taken.take_if(|(_, ago)| *ago > DOUBLE);
        if items.own.cursor.is_none() {
            self.drag = None;
            self.marks.clear();
        }
    }

    /// Calls off what is half done. Whether there was something, so that Cancel should not do
    /// anything more.
    pub fn cancel(&mut self) -> bool {
        let was = !self.marks.is_empty() || self.drag.is_some();
        self.marks.clear();
        self.drag = None;
        was
    }

    /// Something else than a slot of a grid has used the pointer.
    pub(super) fn forget(&mut self) {
        self.taken = None;
        self.marks.clear();
    }

    /// The slots `slots` of a container, `columns` next to each other. Slots of the player's own
    /// are numbered as [`ContainerId::PLAYER`] numbers them, and the one that they hold is marked.
    pub fn slot_grid(
        &mut self,
        ui: &mut Ui,
        items: &mut Items,
        container: ContainerId,
        slots: Range<u8>,
        columns: usize,
    ) {
        let columns = columns.clamp(1, MOST_COLUMNS);
        let widths = [Width::Px(PITCH - 4); MOST_COLUMNS];
        ui.scope(container.0, |ui| {
            ui.row(&widths[..columns], |ui| {
                for index in slots {
                    self.slot(ui, items, SlotRef::new(container, index));
                }
            });
        });
    }

    fn slot(&mut self, ui: &mut Ui, items: &mut Items, slot: SlotRef) {
        let stack = items.get(slot);
        let mut view = items.catalog.slot(stack);
        view.selected = slot == SlotRef::own(items.held);
        let response = ui.item_slot(slot.index.into(), &view, self.is_marked(slot));
        if let Some(stack) = stack
            && items.own.cursor.is_none()
        {
            ui.tooltip(raw(items.catalog.name(stack.item)));
        }
        if let Some(gesture) = response.gesture {
            self.act(items, slot, gesture, ui.shift());
        }
    }

    fn is_marked(&self, slot: SlotRef) -> bool {
        // A drag that has not left its slot is still a click.
        let dragged = self.drag.as_ref().is_some_and(|drag| {
            drag.slots.contains(&slot) && drag.slots.iter().any(|s| *s != drag.from)
        });
        dragged || self.marks.contains(&slot)
    }

    fn act(&mut self, items: &mut Items, slot: SlotRef, gesture: Gesture, shift: bool) {
        match gesture {
            Gesture::Press(button) => {
                self.marks.clear();
                if self.click(items, slot, button, shift) {
                    // What it does shows at release.
                    let slots = accepts(items, slot).then_some(slot).into_iter();
                    self.drag = Some(Drag {
                        button,
                        from: slot,
                        slots: slots.collect(),
                    });
                }
            }
            Gesture::DragOver => {
                if let Some(drag) = &mut self.drag
                    && accepts(items, slot)
                    && !drag.slots.contains(&slot)
                {
                    drag.slots.push(slot);
                }
            }
            Gesture::Release => {
                let Some(drag) = self.drag.take() else {
                    return;
                };
                let one_each = drag.button == PointerButton::Secondary;
                if drag.slots.iter().any(|slot| *slot != drag.from) {
                    deal(items, drag.slots, one_each);
                } else {
                    put(items, drag.from, drag.button);
                }
            }
            Gesture::Confirm | Gesture::Alternate => {
                let button = if gesture == Gesture::Confirm {
                    PointerButton::Primary
                } else {
                    PointerButton::Secondary
                };
                if !self.marks.is_empty() && !shift {
                    let one_each = button == PointerButton::Secondary;
                    deal(items, std::mem::take(&mut self.marks), one_each);
                } else if self.click(items, slot, button, shift) {
                    put(items, slot, button);
                }
            }
            Gesture::Mark => {
                if let Some(at) = self.marks.iter().position(|marked| *marked == slot) {
                    self.marks.remove(at);
                } else if accepts(items, slot) {
                    self.marks.push(slot);
                }
            }
            Gesture::Throw => throw(items, slot, shift),
        }
    }

    /// What a click does as it begins. Returns whether the stack on the pointer is still to be put
    /// down.
    fn click(
        &mut self,
        items: &mut Items,
        slot: SlotRef,
        button: PointerButton,
        shift: bool,
    ) -> bool {
        if shift {
            self.taken = None;
            if items.get(slot).is_some() {
                items.request(InventoryAction::QuickMove { from: slot });
            }
            return false;
        }
        let Some(cursor) = items.own.cursor else {
            self.taken = None;
            if let Some(stack) = items.get(slot) {
                let to = SlotRef::CURSOR;
                items.request(match button {
                    PointerButton::Primary => {
                        self.taken = Some((slot, 0.0));
                        InventoryAction::Move {
                            from: slot,
                            to,
                            count: stack.count.get(),
                        }
                    }
                    PointerButton::Secondary => InventoryAction::Split { from: slot, to },
                });
            }
            return false;
        };
        let again = self.taken.take().is_some_and(|(taken, _)| taken == slot);
        if again && button == PointerButton::Primary && items.can_gather(cursor) {
            items.request(InventoryAction::Collect {
                to: SlotRef::CURSOR,
            });
            return false;
        }
        true
    }

    /// Call after the last grid, in every frame. `around` is the screen's panel: a click outside
    /// of it throws. Draws the stack on the pointer.
    pub fn end(&mut self, ui: &mut Ui, items: &mut Items, around: Rect) {
        if !ui.is_held() {
            self.drag = None;
        }
        let Some(cursor) = items.own.cursor else {
            return;
        };
        if let Some(button) = ui.clicked_outside(around) {
            self.forget();
            let count = match button {
                PointerButton::Primary => cursor.count.get(),
                PointerButton::Secondary => 1,
            };
            items.request(InventoryAction::Drop {
                from: SlotRef::CURSOR,
                count,
            });
        }
        ui.carry(items.catalog.slot(Some(cursor)));
    }
}

/// Whether the stack on the pointer, or a part of it, can go into a slot.
fn accepts(items: &Items, slot: SlotRef) -> bool {
    let Some(cursor) = items.own.cursor else {
        return false;
    };
    let takes = match items.rule(slot) {
        SlotRule::Any => true,
        SlotRule::Fuel => items.catalog.burns(cursor.item),
        _ => false,
    };
    takes
        && items.get(slot).is_none_or(|there| {
            same(there, cursor) && there.count.get() < items.catalog.max_stack(cursor.item)
        })
}

/// Whether two stacks can be one.
fn same(a: ItemStack, b: ItemStack) -> bool {
    a.item == b.item && a.damage == b.damage
}

/// The end of a click with a stack on the pointer.
fn put(items: &mut Items, slot: SlotRef, button: PointerButton) {
    let Some(cursor) = items.own.cursor else {
        return;
    };
    let cursor_slot = SlotRef::CURSOR;
    let there = items.get(slot);
    let most = items.catalog.max_stack(cursor.item);
    if items.rule(slot) == SlotRule::Output {
        // What only gives goes on top of what is on the pointer, all of it or nothing.
        if let Some(there) = there
            && same(there, cursor)
            && cursor.count.get().saturating_add(there.count.get()) <= most
        {
            items.request(InventoryAction::Move {
                from: slot,
                to: cursor_slot,
                count: there.count.get(),
            });
        }
        return;
    }
    let all = button == PointerButton::Primary;
    let fits = there.is_none_or(|there| same(there, cursor) && there.count.get() < most);
    if fits {
        let count = if all { cursor.count.get() } else { 1 };
        items.request(InventoryAction::Move {
            from: cursor_slot,
            to: slot,
            count,
        });
    } else if all || !there.is_some_and(|there| same(there, cursor)) {
        items.request(InventoryAction::Swap {
            a: cursor_slot,
            b: slot,
        });
    }
}

fn deal(items: &mut Items, to: Vec<SlotRef>, one_each: bool) {
    items.request(InventoryAction::Spread {
        from: SlotRef::CURSOR,
        to,
        one_each,
    });
}

/// Throws one item to the ground, or a whole stack: off the pointer if something hangs there.
fn throw(items: &mut Items, slot: SlotRef, all: bool) {
    let (from, stack) = match items.own.cursor {
        Some(cursor) => (SlotRef::CURSOR, cursor),
        None => match items.get(slot) {
            Some(stack) => (slot, stack),
            None => return,
        },
    };
    let count = if all { stack.count.get() } else { 1 };
    items.request(InventoryAction::Drop { from, count });
}
