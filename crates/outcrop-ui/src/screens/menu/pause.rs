use super::{DIM, Request, SettingsMenu, button};
use crate::{Anchor, Screen, ScreenAction, ScreenCtx, TextStyle, Ui};

/// The menu over a world that is being played. The world goes on behind it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pause;

impl Screen for Pause {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let menu = &mut ctx.menu;
        ui.backdrop(DIM);
        let mut action = ScreenAction::Stay;
        ui.panel(Anchor::Center, 200, |ui| {
            ui.label_with(TextStyle::HEADING, "menu.pause.title");
            if button(ui, menu, "menu.pause.back") {
                action = ScreenAction::Pop;
            }
            if button(ui, menu, "menu.pause.settings") {
                action = ScreenAction::push(SettingsMenu);
            }
            if button(ui, menu, "menu.pause.leave") {
                menu.request(Request::Leave);
            }
            if button(ui, menu, "menu.pause.quit") {
                menu.request(Request::Quit);
            }
        });
        if ui.cancelled() {
            return ScreenAction::Pop;
        }
        action
    }

    fn covers(&self) -> bool {
        false
    }
}
