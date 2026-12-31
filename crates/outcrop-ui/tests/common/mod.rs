//! Shared by the tests and the benchmark, neither of which uses all of it.
#![allow(dead_code)]

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use outcrop_ui::{
    Anchor, Art, Icon, Lang, PointerButton, Response, Screen, ScreenAction, ScreenCtx, ScreenStack,
    Slot, Ui, UiEvent, Way, Width, raw,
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
                            wear: 0,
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

pub const SIZE: (u32, u32) = (1280, 720);
const SCALE: f32 = 3.0;

/// A screen from a closure, which keeps what it wants to say in `log`.
pub struct Closure<F>(pub F);

impl<F: FnMut(&mut Ui) -> ScreenAction> Screen for Closure<F> {
    fn ui(&mut self, ui: &mut Ui, _: &mut ScreenCtx) -> ScreenAction {
        (self.0)(ui)
    }
}

pub type Log = Rc<RefCell<Vec<String>>>;

pub struct Table {
    pub ui: Ui,
    pub stack: ScreenStack,
    pub log: Log,
}

impl Table {
    pub fn new(mut draw: impl FnMut(&mut Ui, &mut Vec<String>) -> ScreenAction + 'static) -> Self {
        let log = Log::default();
        let mut stack = ScreenStack::new();
        let kept = Rc::clone(&log);
        stack.push(Closure(move |ui: &mut Ui| draw(ui, &mut kept.borrow_mut())));
        let mut table = Self {
            ui: ui(SIZE),
            stack,
            log,
        };
        table.run();
        assert_eq!(table.said(), [""; 0], "nothing happens by itself");
        table
    }

    pub fn run(&mut self) {
        run(&mut self.stack, &mut self.ui);
    }

    /// What happened since the last call.
    pub fn said(&self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut())
    }

    pub fn after(&mut self, events: impl IntoIterator<Item = UiEvent>) -> Vec<String> {
        events.into_iter().for_each(|event| self.ui.push(event));
        self.run();
        self.said()
    }

    /// Moves the pointer to a place in virtual pixels.
    pub fn point(x: i32, y: i32) -> UiEvent {
        UiEvent::Pointer {
            x: (x as f32 + 0.5) * SCALE,
            y: (y as f32 + 0.5) * SCALE,
        }
    }
}

pub const PRESS: UiEvent = UiEvent::Press(PointerButton::Primary);
pub const RELEASE: UiEvent = UiEvent::Release(PointerButton::Primary);
pub const OK: UiEvent = UiEvent::Confirm;

pub fn note(log: &mut Vec<String>, name: &str, response: Response) {
    if response.clicked {
        log.push(name.to_owned());
    }
    if response.alternate {
        log.push(format!("{name} alternate"));
    }
}
