//! What is shown while something takes its time, and what went wrong.

use super::{DARK, DIM, Request, WaitFor, button, dim, line};
use crate::{Align, Anchor, Arg, Screen, ScreenAction, ScreenCtx, TextStyle, Ui, key};

/// Says what the game is at, as [`Menu::waiting`](super::Menu::waiting) has it. Stays until the
/// game takes it away.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wait;

impl Screen for Wait {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let menu = &mut ctx.menu;
        if menu.waiting.quiet {
            return ScreenAction::Stay;
        }
        ui.backdrop(if menu.waiting.opaque { DARK } else { DIM });
        ui.panel(Anchor::Center, 260, |ui| {
            let centred = TextStyle {
                align: Align::Center,
                ..TextStyle::default()
            };
            let text = match menu.waiting.what {
                WaitFor::Listing => "menu.wait.listing",
                WaitFor::Opening => "menu.wait.opening",
                WaitFor::Loading => "menu.wait.loading",
                WaitFor::Saving => "menu.wait.saving",
            };
            ui.label_with(centred, text);
            if !menu.waiting.name.is_empty() {
                line(ui, centred, &menu.waiting.name);
            }
            if menu.waiting.slow {
                ui.label_with(dim(), "menu.wait.slow");
            }
            if menu.waiting.cancel && button(ui, menu, "menu.wait.cancel") {
                menu.request(Request::Cancel);
            }
        });
        if ui.cancelled() && menu.waiting.cancel {
            menu.request(Request::Cancel);
        }
        ScreenAction::Stay
    }

    /// An opaque one hides what is below by what it draws, so that a quiet one hides nothing.
    fn covers(&self) -> bool {
        false
    }
}

/// Something that the player should know, until they say that they have read it.
#[derive(Clone, Debug)]
pub struct Message {
    /// The key of the heading.
    pub title: &'static str,
    /// The key of a sentence about it.
    pub text: &'static str,
    /// What went wrong or where something went, as it is.
    pub details: String,
}

impl Screen for Message {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let menu = &mut ctx.menu;
        ui.backdrop(DIM);
        let mut action = ScreenAction::Stay;
        let height = ui.area().h - 100;
        ui.panel(Anchor::Center, 340, |ui| {
            let heading = TextStyle {
                size: 1,
                ..TextStyle::HEADING
            };
            ui.label_with(heading, self.title);
            ui.label(self.text);
            if !self.details.is_empty() {
                // It may be long: a path, or all that a database has to say.
                let lines = 1 + self.details.chars().count() / 48;
                let needed = (lines as i32 * 12 + 16).min(height);
                ui.scroll("details", needed, |ui| {
                    let args = [Arg::Raw(&self.details)];
                    ui.label_with(dim(), key("menu.message.details").with(&args));
                });
            }
            if button(ui, menu, "menu.message.ok") {
                action = ScreenAction::Pop;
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
