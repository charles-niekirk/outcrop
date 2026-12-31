//! The inventory, and what every screen with item slots is made of.
//!
//! The screens show what is in [`Items`], which the game keeps in [`ScreenCtx::items`], and ask
//! for what is to be done with them as [`InventoryAction`]s. A screen of a container, such as a
//! chest, is a panel with a [`Gestures::slot_grid`] for the container and two for the player, as
//! [`Inventory`] does it.
//!
//! [`ScreenCtx::items`]: crate::ScreenCtx

mod catalog;
mod grid;
mod palette;

use outcrop_protocol::{
    ContainerId, HOTBAR_SLOTS, InventoryAction, MAIN_SLOTS, PlayerItems, Slot as SlotRef, SlotRule,
};
use outcrop_types::ItemStack;

pub use catalog::{Catalog, Category};
pub use grid::{Gestures, MOST_COLUMNS, PITCH};

use crate::{
    Align, Anchor, Arg, Rect, Screen, ScreenAction, ScreenCtx, TextStyle, Tone, Ui, art, key,
    screens::menu::DIM,
    ui::{GAP, LINE},
};
use palette::Palette;

/// Columns of the player's own slots.
pub const COLUMNS: usize = 9;
/// Between the edge of a panel and what is in it.
pub const PADDING: i32 = 6;
/// The width of the player's own slots.
pub const OWN_WIDTH: i32 = COLUMNS as i32 * PITCH - GAP;
/// The height of [`own_slots`].
pub const OWN_HEIGHT: i32 = 4 * PITCH - GAP + 4;

/// What the screens with slots show of the player's items, and what they ask for.
#[derive(Debug, Default)]
pub struct Items {
    pub own: PlayerItems,
    /// The slot of the hotbar that the player holds.
    pub held: u8,
    /// Whether items are free, so that there is a palette.
    pub creative: bool,
    /// What is open besides the player's own slots.
    pub open: Open,
    pub catalog: Catalog,
    /// The game wants the screen to close, as by the key that opened it.
    pub leave: bool,
    /// What the key that throws is called, or nothing if there is none. For [`hint`].
    pub throw_key: String,
    /// A screen with slots has set this in the frames that it was drawn in. The game clears it,
    /// and so learns that the screen has closed.
    pub shown: bool,
    requests: Vec<InventoryAction>,
}

/// The container that is open, if one is.
#[derive(Debug, Default)]
pub struct Open {
    pub container: Option<ContainerId>,
    pub slots: Vec<Option<ItemStack>>,
    pub rules: Vec<SlotRule>,
}

impl Items {
    /// What is in a slot. Nothing in one that is not there.
    pub fn get(&self, slot: SlotRef) -> Option<ItemStack> {
        let index = usize::from(slot.index);
        if slot.container == ContainerId::CURSOR {
            self.own.cursor
        } else if slot.container == ContainerId::PLAYER {
            let PlayerItems {
                hotbar,
                main,
                armour,
                ..
            } = &self.own;
            *hotbar.iter().chain(main).chain(armour).nth(index)?
        } else if self.open.container == Some(slot.container) {
            *self.open.slots.get(index)?
        } else {
            None
        }
    }

    /// What a slot takes.
    pub fn rule(&self, slot: SlotRef) -> SlotRule {
        let index = usize::from(slot.index);
        if slot.container == ContainerId::CURSOR {
            SlotRule::Any
        } else if slot.container == ContainerId::PLAYER {
            if index < HOTBAR_SLOTS + MAIN_SLOTS {
                SlotRule::Any
            } else {
                SlotRule::Armour
            }
        } else {
            let rules = &self.open.rules;
            rules.get(index).copied().unwrap_or(SlotRule::Output)
        }
    }

    pub fn request(&mut self, action: InventoryAction) {
        self.requests.push(action);
    }

    /// What was asked for since the last call, in order.
    pub fn take_requests(&mut self) -> std::vec::Drain<'_, InventoryAction> {
        self.requests.drain(..)
    }

    /// Whether more of this would come to the pointer by gathering.
    fn can_gather(&self, cursor: ItemStack) -> bool {
        let same = |there: ItemStack| there.item == cursor.item && there.damage == cursor.damage;
        let open = (self.open.container).map(|id| {
            let slots = 0..self.open.slots.len().min(u8::MAX.into()) as u8;
            slots.map(move |index| SlotRef::new(id, index))
        });
        let own = (0..(HOTBAR_SLOTS + MAIN_SLOTS) as u8).map(SlotRef::own);
        cursor.count.get() < self.catalog.max_stack(cursor.item)
            && open
                .into_iter()
                .flatten()
                .chain(own)
                .any(|slot| self.rule(slot) != SlotRule::Output && self.get(slot).is_some_and(same))
    }
}

/// The player's own slots, as every screen with slots has them below: the main ones, and a little
/// apart the hotbar.
pub fn own_slots(ui: &mut Ui, gestures: &mut Gestures, items: &mut Items) {
    let (hotbar, main) = (HOTBAR_SLOTS as u8, (HOTBAR_SLOTS + MAIN_SLOTS) as u8);
    gestures.slot_grid(ui, items, ContainerId::PLAYER, hotbar..main, COLUMNS);
    ui.space(0);
    gestures.slot_grid(ui, items, ContainerId::PLAYER, 0..hotbar, COLUMNS);
}

/// A panel of this size in the middle of the screen. Returns where it is.
pub fn panel(ui: &mut Ui, width: i32, height: i32, contents: impl FnOnce(&mut Ui)) -> Rect {
    let screen = ui.screen();
    let (x, y) = Anchor::Center.place(screen, width, height);
    let rect = Rect::new(x, y, width, height);
    ui.slice(rect, art::PANEL);
    ui.within(rect, PADDING, contents);
    rect
}

/// How the screen is used without a pointer, along its lower edge, once that is how it is used.
pub fn hint(ui: &mut Ui, items: &Items) {
    if ui.by_pointer() {
        return;
    }
    let style = TextStyle {
        tone: Tone::Dim,
        align: Align::Center,
        shadow: true,
        ..TextStyle::default()
    };
    let width = ui.area().w;
    let throw = [Arg::Raw(&items.throw_key)];
    let text = if items.throw_key.is_empty() {
        key("inventory.hint.no_throw")
    } else {
        key("inventory.hint").with(&throw)
    };
    ui.place(Anchor::Bottom, width, |ui| ui.label_with(style, text));
}

/// The player's inventory, and in creative mode the palette beside it.
#[derive(Debug, Default)]
pub struct Inventory {
    gestures: Gestures,
    palette: Palette,
}

impl Inventory {
    /// The player's own slots, and a place to throw things for whoever has no pointer to click
    /// next to the screen with.
    fn own(&mut self, ui: &mut Ui, items: &mut Items) {
        ui.label_with(
            TextStyle {
                tone: Tone::Accent,
                ..TextStyle::default()
            },
            "inventory.title",
        );
        own_slots(ui, &mut self.gestures, items);
        let throw = ui.card("throw", 20, false, |ui| {
            let style = TextStyle {
                align: Align::Center,
                ..TextStyle::default()
            };
            ui.label_with(style, "inventory.throw");
        });
        if let Some(cursor) = items.own.cursor
            && (throw.clicked || throw.alternate)
        {
            let count = if throw.clicked { cursor.count.get() } else { 1 };
            items.request(InventoryAction::Drop {
                from: SlotRef::CURSOR,
                count,
            });
        }
    }
}

impl Screen for Inventory {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let items = &mut ctx.items;
        items.shown = true;
        if std::mem::take(&mut items.leave) {
            return ScreenAction::Pop;
        }
        ui.backdrop(DIM);
        self.gestures.begin(items, ctx.elapsed);
        if ui.cancelled() && !self.gestures.cancel() {
            return ScreenAction::Pop;
        }
        // The title, the slots, the button below them, and what is between these.
        let own_height = LINE + GAP + OWN_HEIGHT + GAP + 20;
        let rect = if items.creative {
            let width = palette::WIDTH + PADDING + OWN_WIDTH + 2 * PADDING;
            // The field, the tabs and the list.
            let height = 20 + GAP + 20 + GAP + 6 * PITCH - GAP + 10;
            panel(ui, width, height + 2 * PADDING, |ui| {
                let widths = [
                    crate::Width::Px(palette::WIDTH),
                    crate::Width::Px(PADDING - GAP),
                    crate::Width::Px(OWN_WIDTH),
                ];
                ui.row(&widths[..], |ui| {
                    ui.column(|ui| self.palette.ui(ui, &mut self.gestures, items));
                    ui.space(0);
                    ui.column(|ui| self.own(ui, items));
                });
            })
        } else {
            let width = OWN_WIDTH + 2 * PADDING;
            panel(ui, width, own_height + 2 * PADDING, |ui| {
                self.own(ui, items);
            })
        };
        self.gestures.end(ui, items, rect);
        hint(ui, items);
        ScreenAction::Stay
    }

    fn covers(&self) -> bool {
        false
    }
}
