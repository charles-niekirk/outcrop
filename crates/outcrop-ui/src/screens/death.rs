//! What a player who has died sees: the world where it happened, and the way back.

use super::menu::{Request, button, dim};
use crate::{Anchor, Screen, ScreenAction, ScreenCtx, TextStyle, Ui};

/// Behind it, so that there is no mistaking what has happened.
const VEIL: [u8; 4] = [0x3D, 0x0C, 0x18, 0xA8];

/// Stays until the game takes it away. There is no going back from it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Death;

impl Screen for Death {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let menu = &mut ctx.menu;
        ui.backdrop(VEIL);
        ui.panel(Anchor::Center, 220, |ui| {
            ui.label_with(TextStyle::HEADING, "death.title");
            ui.label_with(dim(), "death.text");
            if button(ui, menu, "death.respawn") {
                menu.request(Request::Respawn);
            }
            if button(ui, menu, "death.leave") {
                menu.request(Request::Leave);
            }
        });
        ScreenAction::Stay
    }

    fn covers(&self) -> bool {
        false
    }
}
