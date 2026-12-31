//! The creative palette: every item there is to have, to search and to scroll through.

use outcrop_protocol::{HOTBAR_SLOTS, InventoryAction, MAIN_SLOTS, Slot as SlotRef};
use outcrop_types::{ItemId, ItemStack};

use super::{Category, Gestures, Items, PITCH};
use crate::{Gesture, PointerButton, Slot, TextStyle, Ui, Width, raw, text::key, ui::GAP};

const COLUMNS: usize = 6;
const ROWS: i32 = 6;
const SLOT: i32 = PITCH - GAP;
/// The slots, the list's border and its bar.
pub(super) const WIDTH: i32 = COLUMNS as i32 * PITCH - GAP + 19;
/// The list shows whole rows.
const HEIGHT: i32 = ROWS * PITCH - GAP + 10;
const ALL_TAB: i32 = 28;

#[derive(Debug, Default)]
pub(super) struct Palette {
    search: String,
    category: Option<Category>,
    /// What is shown, and what it was found by, so that it is only searched again when that
    /// changes.
    found: Vec<ItemId>,
    searched: Option<(String, Option<Category>, usize)>,
}

impl Palette {
    pub fn ui(&mut self, ui: &mut Ui, gestures: &mut Gestures, items: &mut Items) {
        ui.text_field("inventory.search", &mut self.search, 32);
        self.tabs(ui, items);
        self.find(items);
        let rows = self.found.len().div_ceil(COLUMNS);
        ui.list("palette", HEIGHT, rows, SLOT, |ui, row| {
            ui.row(&[Width::Px(SLOT); COLUMNS], |ui| {
                for column in 0..COLUMNS {
                    let item = self.found.get(row * COLUMNS + column);
                    let Some(&item) = item else {
                        ui.space(SLOT);
                        continue;
                    };
                    let view = items.catalog.slot(ItemStack::new(item, 1));
                    let response = ui.item_slot(column, &view, false);
                    if items.own.cursor.is_none() {
                        ui.tooltip(raw(items.catalog.name(item)));
                    }
                    if let Some(gesture) = response.gesture {
                        use_item(gestures, items, item, gesture, ui.shift());
                    }
                }
            });
        });
    }

    fn tabs(&mut self, ui: &mut Ui, items: &Items) {
        let mut widths = [Width::Px(SLOT); 1 + Category::ALL.len()];
        widths[0] = Width::Px(ALL_TAB);
        ui.row(&widths, |ui| {
            let all = ui.card("all", SLOT, self.category.is_none(), |ui| {
                let style = TextStyle {
                    align: crate::Align::Center,
                    ..TextStyle::default()
                };
                ui.label_with(style, "inventory.category.all");
            });
            if all.clicked {
                self.category = None;
            }
            for (i, category) in Category::ALL.into_iter().enumerate() {
                // The first item of a category stands for it.
                let first = items.catalog.find(Some(category), "").next();
                let view = Slot {
                    selected: self.category == Some(category),
                    ..items
                        .catalog
                        .slot(first.and_then(|item| ItemStack::new(item, 1)))
                };
                if ui.slot(i, &view).clicked {
                    self.category = Some(category);
                }
                ui.tooltip(key(category.key()));
            }
        });
    }

    fn find(&mut self, items: &Items) {
        let len = items.catalog.len();
        let is_current = self.searched.as_ref().is_some_and(|(query, category, of)| {
            *query == self.search && *category == self.category && *of == len
        });
        if !is_current {
            let query = self.search.to_lowercase();
            self.found.clear();
            self.found
                .extend(items.catalog.find(self.category, query.trim()));
            self.searched = Some((self.search.clone(), self.category, len));
        }
    }
}

/// What a gesture on an item of the palette does. Items are free here: what is on the pointer is
/// put away by clicking on another item.
fn use_item(
    gestures: &mut Gestures,
    items: &mut Items,
    item: ItemId,
    gesture: Gesture,
    shift: bool,
) {
    let button = match gesture {
        Gesture::Press(button) => button,
        Gesture::Confirm => PointerButton::Primary,
        Gesture::Alternate => PointerButton::Secondary,
        Gesture::Throw => {
            if let Some(cursor) = items.own.cursor {
                let count = if shift { cursor.count.get() } else { 1 };
                items.request(InventoryAction::Drop {
                    from: SlotRef::CURSOR,
                    count,
                });
            }
            return;
        }
        Gesture::DragOver | Gesture::Release | Gesture::Mark => return,
    };
    gestures.forget();
    let most = items.catalog.max_stack(item);
    let create = |to, count| InventoryAction::Create {
        to,
        stack: ItemStack::new(item, count),
    };
    let action = if shift {
        // Straight into the first free slot, or into the hand if there is none.
        let slots = 0..(HOTBAR_SLOTS + MAIN_SLOTS) as u8;
        let free = slots
            .map(SlotRef::own)
            .find(|&slot| items.get(slot).is_none());
        create(free.unwrap_or(SlotRef::own(items.held)), most)
    } else {
        match items.own.cursor {
            None if button == PointerButton::Primary => create(SlotRef::CURSOR, most),
            None => create(SlotRef::CURSOR, 1),
            Some(cursor) if cursor.item == item && cursor.damage == 0 => create(
                SlotRef::CURSOR,
                cursor.count.get().saturating_add(1).min(most),
            ),
            Some(_) => InventoryAction::Create {
                to: SlotRef::CURSOR,
                stack: None,
            },
        }
    };
    items.request(action);
}
