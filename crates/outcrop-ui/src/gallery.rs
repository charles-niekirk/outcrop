//! One of every widget on one screen: for the tests, and to look at when building another.

use crate::{
    Align, Anchor, Icon, Screen, ScreenAction, ScreenCtx, Slot, TextStyle, Tone, Ui, Width, key,
};

/// See the [module](self).
#[derive(Clone, Debug)]
pub struct Gallery {
    pub icons: Vec<Icon>,
    pub clicks: i32,
    pub clouds: bool,
    pub fullscreen: bool,
    pub distance: i32,
    pub name: String,
    /// Which line of the list is chosen, and which slot.
    pub line: usize,
    pub slot: usize,
}

impl Gallery {
    pub fn new(icons: Vec<Icon>) -> Self {
        Self {
            icons,
            clicks: 3,
            clouds: true,
            fullscreen: false,
            distance: 16,
            name: String::new(),
            line: 1,
            slot: 2,
        }
    }

    fn controls(&mut self, ui: &mut Ui) -> ScreenAction {
        // The text changes, so the button gets a name that does not.
        let clicks = [self.clicks.into()];
        if ui.scope("clicks", |ui| {
            ui.button(key("gallery.button").with(&clicks))
        }) {
            self.clicks += 1;
        }
        ui.tooltip("gallery.tip");
        let ask = ui.row(&[Width::Share(3), Width::Share(2)], |ui| {
            let ask = ui.button("gallery.dialog");
            ui.enabled(false, |ui| ui.button("gallery.disabled"));
            ask
        });
        ui.toggle("gallery.toggle", &mut self.clouds);
        ui.toggle("gallery.toggle_off", &mut self.fullscreen);
        ui.slider("gallery.slider", &mut self.distance, 2..=32, 1);
        ui.text_field("gallery.field", &mut self.name, 32);
        if ask {
            return ScreenAction::push(Question);
        }
        ScreenAction::Stay
    }

    fn things(&mut self, ui: &mut Ui) {
        ui.list("layers", 92, 40, 28, |ui, i| {
            let number = [(i as i32 + 1).into()];
            let deep = [(i as i32 * 32).into()];
            let card = ui.card("layer", 28, self.line == i, |ui| {
                ui.row(&[Width::Share(1), Width::Share(1)], |ui| {
                    ui.label(key("gallery.line").with(&number));
                    let style = TextStyle {
                        tone: Tone::Dim,
                        align: Align::End,
                        ..TextStyle::default()
                    };
                    ui.label_with(style, key("gallery.line_info").with(&deep));
                });
            });
            if card.clicked {
                self.line = i;
            }
        });
        ui.row(&[Width::Px(20); 7], |ui| {
            for i in 0..14 {
                let icon = self.icons.get(i).copied();
                let slot = Slot {
                    icon,
                    // Nothing is in those without one.
                    count: if icon.is_some() {
                        [1, 64, 7, 12][i % 4]
                    } else {
                        0
                    },
                    selected: self.slot == i,
                    wear: 0,
                };
                if ui.slot(i, &slot).clicked {
                    self.slot = i;
                }
            }
        });
    }
}

impl Screen for Gallery {
    fn ui(&mut self, ui: &mut Ui, _: &mut ScreenCtx) -> ScreenAction {
        if ui.cancelled() {
            return ScreenAction::Pop;
        }
        ui.panel(Anchor::Center, 384, |ui| {
            ui.label_with(TextStyle::HEADING, "gallery.title");
            let action = ui.row(&[Width::Share(1), Width::Share(1)], |ui| {
                let action = ui.column(|ui| self.controls(ui));
                ui.column(|ui| self.things(ui));
                action
            });
            let style = TextStyle {
                tone: Tone::Dim,
                ..TextStyle::default()
            };
            ui.label_with(style, "gallery.words");
            action
        })
    }
}

/// A question over the gallery.
#[derive(Clone, Copy, Debug)]
struct Question;

impl Screen for Question {
    fn ui(&mut self, ui: &mut Ui, _: &mut ScreenCtx) -> ScreenAction {
        ui.backdrop([0x12, 0x0C, 0x18, 0xA0]);
        let done = ui.panel(Anchor::Center, 220, |ui| {
            let style = TextStyle {
                align: Align::Center,
                ..TextStyle::default()
            };
            ui.label_with(style, "gallery.question");
            ui.row(&[Width::Share(1), Width::Share(1)], |ui| {
                // The first widget has the focus, so the harmless answer comes first.
                let no = ui.button("gallery.no");
                let yes = ui.button("gallery.yes");
                no || yes
            })
        });
        if done || ui.cancelled() {
            return ScreenAction::Pop;
        }
        ScreenAction::Stay
    }

    fn covers(&self) -> bool {
        false
    }
}
