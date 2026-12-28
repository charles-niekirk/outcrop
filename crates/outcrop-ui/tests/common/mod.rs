//! Shared by the tests and the benchmark, neither of which uses all of it.
#![allow(dead_code)]

use std::path::PathBuf;

use outcrop_ui::{
    Anchor, Art, Icon, Lang, Screen, ScreenAction, ScreenCtx, ScreenStack, Slot, Ui, UiEvent, Way,
    Width, raw,
};

pub fn packs() -> [PathBuf; 1] {
    [PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/base")]
}

pub fn ui(size: (u32, u32)) -> Ui {
    let art = Art::load(&packs()).expect("the base pack has the art");
    let mut ui = Ui::new(&art, Lang::load(&packs(), "en").expect("and the texts"));
    ui.resize(size, None);
    ui
}

/// Runs frames until everything that was pushed has been acted on, and one more.
pub fn run(stack: &mut ScreenStack, ui: &mut Ui) {
    for _ in 0..1000 {
        let was_busy = ui.is_busy();
        stack.frame(ui, &mut ScreenCtx::default());
        if !was_busy {
            return;
        }
    }
    panic!("some events are never acted on");
}

pub const UP: UiEvent = UiEvent::Move(Way::Up);
pub const DOWN: UiEvent = UiEvent::Move(Way::Down);
pub const LEFT: UiEvent = UiEvent::Move(Way::Left);
pub const RIGHT: UiEvent = UiEvent::Move(Way::Right);

pub const ICON: Icon = Icon {
    x: 0,
    y: 0,
    w: 16,
    h: 16,
};

/// As much as fits: settings on one side, items on the other, and text everywhere.
pub struct Full {
    pub on: [bool; 20],
    pub values: [i32; 20],
    pub picked: usize,
}

impl Default for Full {
    fn default() -> Self {
        Self {
            on: [true; 20],
            values: [50; 20],
            picked: 0,
        }
    }
}

impl Screen for Full {
    fn ui(&mut self, ui: &mut Ui, _: &mut ScreenCtx) -> ScreenAction {
        let width = ui.area().w;
        let height = ui.area().h - 16;
        ui.panel(Anchor::Center, width, |ui| {
            ui.row(&[Width::Share(1), Width::Px(9 * 24 - 4)], |ui| {
                ui.scroll("settings", height, |ui| {
                    for (i, (on, value)) in self.on.iter_mut().zip(&mut self.values).enumerate() {
                        ui.scope(i, |ui| {
                            ui.toggle("gallery.toggle", on);
                            ui.slider("gallery.slider", value, 0..=100, 1);
                            ui.label("gallery.words");
                        });
                    }
                });
                ui.row(&[Width::Px(20); 9], |ui| {
                    for i in 0..81 {
                        let slot = Slot {
                            icon: Some(ICON),
                            count: 64,
                            selected: self.picked == i,
                        };
                        if ui.slot(i, &slot).clicked {
                            self.picked = i;
                        }
                        ui.tooltip(raw("An item with a rather long name"));
                    }
                });
            });
        });
        ScreenAction::Stay
    }
}
