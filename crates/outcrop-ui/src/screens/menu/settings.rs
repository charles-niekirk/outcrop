//! Video, audio and controls. They change [`Values`](super::Values) at once, and the game applies
//! them as they change.

use super::{DIM, KeyRow, Menu, Request, button, dim};
use crate::{
    Anchor, Arg, Screen, ScreenAction, ScreenCtx, TextStyle, Tone, Ui, Width, key, raw, ui::LINE,
};

const PANEL: i32 = 260;
/// How high a line of the keys is.
const KEY_LINE: i32 = 20;

/// A panel with a heading, what `contents` puts in it, and a button that goes back.
fn page(
    ui: &mut Ui,
    menu: &mut Menu,
    title: &str,
    width: i32,
    contents: impl FnOnce(&mut Ui, &mut Menu, &mut ScreenAction),
) -> ScreenAction {
    ui.backdrop(DIM);
    let mut action = ScreenAction::Stay;
    ui.panel(Anchor::Center, width, |ui| {
        ui.label_with(TextStyle::HEADING, title);
        contents(ui, menu, &mut action);
        if button(ui, menu, "menu.settings.done") {
            action = ScreenAction::Pop;
        }
    });
    if ui.cancelled() {
        return ScreenAction::Pop;
    }
    action
}

/// The settings, one screen for each kind.
#[derive(Clone, Copy, Debug, Default)]
pub struct SettingsMenu;

impl Screen for SettingsMenu {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let action = page(
            ui,
            &mut ctx.menu,
            "menu.settings.title",
            200,
            |ui, menu, action| {
                if button(ui, menu, "menu.settings.video") {
                    *action = ScreenAction::push(Video);
                }
                if button(ui, menu, "menu.settings.audio") {
                    *action = ScreenAction::push(Audio);
                }
                if button(ui, menu, "menu.settings.controls") {
                    *action = ScreenAction::push(Controls);
                }
            },
        );
        if matches!(action, ScreenAction::Pop) {
            ctx.menu.request(Request::SaveSettings);
        }
        action
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Video;

impl Screen for Video {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        page(
            ui,
            &mut ctx.menu,
            "menu.video.title",
            PANEL,
            |ui, menu, _| {
                let largest = menu.largest_scale;
                let values = &mut menu.values;
                let limits = values.limits.clone();
                ui.slider(
                    "menu.video.view_distance",
                    &mut values.view_distance,
                    limits.view_distance,
                    1,
                );
                ui.slider(
                    "menu.video.field_of_view",
                    &mut values.field_of_view,
                    limits.field_of_view,
                    1,
                );
                // A button, as the automatic scale has a name and not a number.
                let scale = match values.ui_scale {
                    0 => Arg::Key("menu.video.auto"),
                    scale => Arg::Number(scale.into()),
                };
                let used = button(ui, menu, key("menu.video.scale").with(&[scale]));
                let values = &mut menu.values;
                if used {
                    values.ui_scale = if values.ui_scale >= largest {
                        0
                    } else {
                        values.ui_scale + 1
                    };
                }
                if ui.toggle("menu.video.vsync", &mut values.vsync) {
                    menu.clicked();
                }
            },
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Audio;

/// The texts of the sliders, in the order of [`Values::volumes`](super::Values::volumes).
const GROUPS: [&str; 5] = [
    "menu.audio.master",
    "menu.audio.blocks",
    "menu.audio.creatures",
    "menu.audio.ambience",
    "menu.audio.interface",
];

impl Screen for Audio {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        page(
            ui,
            &mut ctx.menu,
            "menu.audio.title",
            PANEL,
            |ui, menu, _| {
                let range = menu.values.limits.volume.clone();
                for (name, volume) in GROUPS.iter().zip(&mut menu.values.volumes) {
                    ui.slider(name, volume, range.clone(), 5);
                }
            },
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Controls;

impl Screen for Controls {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        page(
            ui,
            &mut ctx.menu,
            "menu.controls.title",
            PANEL,
            |ui, menu, action| {
                let range = menu.values.limits.sensitivity.clone();
                ui.slider(
                    "menu.controls.sensitivity",
                    &mut menu.values.sensitivity,
                    range,
                    5,
                );
                if button(ui, menu, "menu.controls.keys") {
                    *action = ScreenAction::push(Keys);
                }
            },
        )
    }
}

/// Every action that can be bound, and what it is bound to.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keys;

/// Of what is on the screen besides the list: the heading, the buttons and the padding.
const AROUND: i32 = 80;

impl Screen for Keys {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let height = ui.area().h - AROUND;
        let menu = &mut ctx.menu;
        ui.backdrop(DIM);
        let mut action = ScreenAction::Stay;
        ui.panel(Anchor::Center, 340, |ui| {
            ui.label_with(TextStyle::HEADING, "menu.keys.title");
            let mut chosen = None;
            let count = menu.keys.len();
            ui.list("keys", height, count, KEY_LINE, |ui, i| {
                let Some(row) = menu.keys.get(i) else {
                    return;
                };
                let card = ui.card("key", KEY_LINE, false, |ui| describe(ui, row));
                if card.clicked {
                    chosen = Some(i);
                }
            });
            if let Some(i) = chosen {
                menu.clicked();
                menu.request(Request::Rebind(i));
                action = ScreenAction::push(Capture {
                    action: menu.keys[i].text.clone(),
                });
            }
            ui.row(&[Width::Share(1), Width::Share(1)], |ui| {
                if button(ui, menu, "menu.keys.reset") {
                    menu.request(Request::ResetKeys);
                }
                if button(ui, menu, "menu.settings.done") {
                    action = ScreenAction::Pop;
                }
            });
        });
        if ui.cancelled() {
            return ScreenAction::Pop;
        }
        action
    }
}

/// The action on the left and its buttons on the right, both on one line.
fn describe(ui: &mut Ui, row: &KeyRow) {
    let rect = ui.take(LINE);
    let name = crate::Rect {
        w: rect.w / 2,
        ..rect
    };
    ui.with_words(key(&row.text), |ui, words| {
        ui.draw_line(words, name, TextStyle::default());
    });
    let buttons = crate::Rect {
        x: rect.x + rect.w / 2,
        w: rect.w - rect.w / 2,
        ..rect
    };
    let unbound = row.buttons.is_empty();
    let tone = if row.shared || row.kept || unbound {
        Tone::Warning
    } else {
        Tone::Dim
    };
    let style = TextStyle {
        align: crate::Align::End,
        tone,
        ..TextStyle::default()
    };
    let names = [Arg::Raw(&row.buttons)];
    let text = if unbound {
        key("menu.keys.none")
    } else if row.kept {
        key("menu.keys.kept").with(&names)
    } else {
        raw(&row.buttons)
    };
    ui.with_words(text, |ui, words| ui.draw_line(words, buttons, style));
}

/// Waits for the button to bind. The game takes the next key, wheel notch or mouse button other
/// than the left one, which is what uses the menu.
#[derive(Clone, Debug)]
pub struct Capture {
    /// The key of the text that names the action.
    pub action: String,
}

impl Screen for Capture {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let menu = &mut ctx.menu;
        ui.backdrop(DIM);
        let mut action = ScreenAction::Stay;
        ui.panel(Anchor::Center, 280, |ui| {
            let centred = TextStyle {
                align: crate::Align::Center,
                ..TextStyle::default()
            };
            let args = [Arg::Key(&self.action)];
            ui.label_with(centred, key("menu.capture.press").with(&args));
            ui.label_with(dim(), "menu.capture.note");
            ui.row(&[Width::Share(1), Width::Share(1)], |ui| {
                if button(ui, menu, "menu.capture.cancel") {
                    menu.request(Request::CancelRebind);
                    action = ScreenAction::Pop;
                }
                if button(ui, menu, "menu.capture.left") {
                    menu.request(Request::BindLeft);
                    action = ScreenAction::Pop;
                }
            });
        });
        if ui.cancelled() {
            menu.request(Request::CancelRebind);
            return ScreenAction::Pop;
        }
        action
    }

    fn covers(&self) -> bool {
        false
    }
}
