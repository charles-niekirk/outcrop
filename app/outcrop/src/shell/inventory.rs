//! The inventory in the game: opening its screen, showing it what the player has and doing what it
//! asks for. What is done with a slot is up to the screen, and what comes of it to the client.

use outcrop_client::{Action, Button};
use outcrop_protocol::InventoryAction;
use outcrop_sim::inventory::Container;
use outcrop_ui::{
    UiEvent,
    screens::inventory::{Catalog, Inventory},
};

use super::{Running, Shell, State};

impl Shell {
    /// Opens the inventory, if the key for it was pressed in the world.
    pub(super) fn open_inventory(&mut self) {
        let asked = self.state == State::Playing
            && self.screens.is_empty()
            && self.input.actions().pressed(Action::Inventory);
        let joined = matches!(&self.running, Some(Running { game, title: false })
            if game.client().has_joined());
        if !(asked && joined) {
            return;
        }
        // Whatever the keys did in the world, they stop doing.
        self.input.release_all();
        self.wants_mouse = false;
        self.inventory = true;
        self.ctx.items.leave = false;
        self.screens.push(Inventory::default());
        self.ui.push(UiEvent::Shift(self.shift));
        self.point();
    }

    /// Before the screens run: what the open one is to show.
    pub(super) fn fill_items(&mut self) {
        if !self.inventory {
            return;
        }
        self.name_items();
        let Some(Running { game, title: false }) = &mut self.running else {
            return;
        };
        let icons = game.icons(self.ui.draw_list().scale());
        let scale = self.ui.draw_list().scale();
        let shown = &mut self.ctx.items;
        shown.catalog.set_icons(scale, |item| icons.get(item));
        let items = game.client().items();
        shown.own = *items.own().items();
        shown.held = items.own().held_slot();
        shown.creative = items.is_creative();
        shown.open.slots.clear();
        shown.open.rules.clear();
        shown.open.container = items.open().map(|(id, slots)| {
            let all = 0..slots.len();
            shown.open.slots.extend(all.clone().map(|i| slots.get(i)));
            shown.open.rules.extend(all.map(|i| slots.rule(i)));
            id
        });
        shown.shown = false;
    }

    /// After the screens have run: what they asked for, and whether the inventory is still there.
    pub(super) fn use_items(&mut self) {
        if !self.inventory {
            return;
        }
        if let Some(Running { game, title: false }) = &mut self.running {
            let client = game.client_mut();
            for action in self.ctx.items.take_requests() {
                // What cannot be done now changes nothing, and the screen goes on showing that.
                if let Err(error) = client.act(action) {
                    tracing::warn!("the items cannot be used: {error}");
                }
            }
        }
        if !self.ctx.items.shown {
            self.close_inventory();
        }
    }

    /// Tells the server that the screen has gone, so that nothing stays on the pointer. If it
    /// cannot be told now, it is told in a later frame.
    pub(super) fn close_inventory(&mut self) {
        if !self.inventory {
            return;
        }
        self.ctx.items.take_requests();
        if let Some(Running { game, title: false }) = &mut self.running {
            let client = game.client_mut();
            if client.has_joined() && matches!(client.act(InventoryAction::Close), Ok(false)) {
                return;
            }
        }
        self.inventory = false;
    }

    /// Reads the names of the items, once. The palette offers what places nothing, and of the
    /// rest what can be taken back.
    pub(super) fn name_items(&mut self) {
        let Some(Running { game, title: false }) = &self.running else {
            return;
        };
        if !self.ctx.items.catalog.is_empty() {
            return;
        }
        let content = &self.content;
        let palette = game.client().items().palette();
        self.ctx.items.catalog = Catalog::new(content, self.ui.lang(), |item| {
            let places = content.items.get(item).and_then(|item| item.places);
            places.is_none() || palette.contains(&item)
        });
    }

    /// A button that, with the inventory open, does what it does in the world: it closes the
    /// inventory or throws. Whether it was one of these.
    pub(super) fn inventory_button(&mut self, button: Button, repeat: bool) -> bool {
        if !self.inventory {
            return false;
        }
        let controls = &self.settings.controls;
        if controls.buttons(Action::Inventory).contains(&button) {
            // A held key must not close what it has just opened.
            self.ctx.items.leave |= !repeat;
        } else if controls.buttons(Action::Drop).contains(&button) {
            self.ui.push(UiEvent::Throw);
        } else {
            return false;
        }
        true
    }
}
