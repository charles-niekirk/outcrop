use super::{Menu, Request, SettingsMenu, button, dim};
use crate::{Align, Anchor, Arg, Screen, ScreenAction, ScreenCtx, TextStyle, Ui, key};

/// The first screen, over the world that turns behind it.
#[derive(Clone, Debug)]
pub struct Title {
    /// Of the game, shown in a corner.
    pub version: String,
}

const WIDTH: i32 = 160;

impl Screen for Title {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let menu: &mut Menu = &mut ctx.menu;
        let mut action = ScreenAction::Stay;
        ui.place(Anchor::Center, WIDTH, |ui| {
            let heading = TextStyle {
                size: 4,
                ..TextStyle::HEADING
            };
            ui.label_with(heading, "menu.title.name");
            ui.space(12);
            if button(ui, menu, "menu.title.play") {
                menu.request(Request::ListWorlds);
            }
            if button(ui, menu, "menu.title.settings") {
                action = ScreenAction::push(SettingsMenu);
            }
            if button(ui, menu, "menu.title.quit") {
                menu.request(Request::Quit);
            }
        });
        let version = TextStyle {
            shadow: true,
            align: Align::End,
            ..dim()
        };
        ui.place(Anchor::BottomRight, 120, |ui| {
            let args = [Arg::Raw(&self.version)];
            ui.label_with(version, key("menu.title.version").with(&args));
        });
        // Nothing is below, so Cancel does nothing here.
        action
    }
}
