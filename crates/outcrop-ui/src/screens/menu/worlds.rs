//! The list of worlds, a new one, and putting one away.

use std::{ffi::OsString, time::Duration};

use super::{DIM, Menu, Request, RowProblem, WorldRow, button, dim, line};
use crate::{
    Align, Anchor, Arg, Rect, Screen, ScreenAction, ScreenCtx, TextStyle, Tone, Ui, Width, key,
    ui::LINE,
};

/// Every world, the one played last first.
#[derive(Clone, Copy, Debug, Default)]
pub struct Worlds;

const PANEL: i32 = 380;
/// Two lines of text and the button's border around them.
const CARD: i32 = 36;
/// Of what is on the screen besides the list: the heading, the buttons and the padding.
const AROUND: i32 = 80;

impl Screen for Worlds {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let menu = &mut ctx.menu;
        let height = ui.area().h - AROUND;
        let mut action = ScreenAction::Stay;
        ui.panel(Anchor::Center, PANEL, |ui| {
            ui.label_with(TextStyle::HEADING, "menu.worlds.title");
            if menu.worlds.is_empty() {
                // As high as the list would be, with the words in the middle of it.
                let centred = TextStyle {
                    align: Align::Center,
                    ..dim()
                };
                ui.space(height / 2 - LINE);
                ui.label_with(centred, "menu.worlds.none");
                ui.space(height - height / 2 - LINE);
            } else {
                let count = menu.worlds.len();
                let (mut play, mut delete) = (None, None);
                ui.list("worlds", height, count, CARD, |ui, i| {
                    let Some(world) = menu.worlds.get(i) else {
                        return;
                    };
                    ui.row(&[Width::Share(1), Width::Px(52)], |ui| {
                        let card = ui.card("world", CARD, false, |ui| describe(ui, world));
                        if card.clicked {
                            play = Some(i);
                        }
                        ui.column(|ui| {
                            ui.space((CARD - 20) / 2);
                            // A world that cannot be moved says why when asked to.
                            if ui.button("menu.worlds.delete") {
                                delete = Some(i);
                            }
                        });
                    });
                });
                if let Some(world) = play.map(|i| &menu.worlds[i]) {
                    let id = world.id.clone();
                    menu.request(Request::Play(id));
                    menu.clicked();
                }
                if let Some(world) = delete.map(|i| &menu.worlds[i]) {
                    let question = ConfirmDelete {
                        id: world.id.clone(),
                        name: world.name.clone(),
                    };
                    action = ScreenAction::push(question);
                    menu.clicked();
                }
            }
            // With no world, the first of these has the focus.
            ui.row(&[Width::Share(1), Width::Share(1)], |ui| {
                if button(ui, menu, "menu.worlds.new") {
                    action = ScreenAction::push(CreateWorld::default());
                }
                if button(ui, menu, "menu.worlds.back") {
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

/// The name, and below it what is known of the world.
fn describe(ui: &mut Ui, world: &WorldRow) {
    line(ui, TextStyle::default(), &world.name);
    if let Some(problem) = world.problem {
        let text = match problem {
            RowProblem::InUse => "menu.worlds.in_use",
            RowProblem::NotClosed => "menu.worlds.not_closed",
            RowProblem::Newer => "menu.worlds.newer",
            RowProblem::Damaged => "menu.worlds.damaged",
        };
        let style = TextStyle {
            tone: Tone::Warning,
            ..TextStyle::default()
        };
        ui.label_with(style, text);
        return;
    }
    let mode = match world.survival {
        Some(true) => "menu.mode.survival",
        Some(false) => "menu.mode.creative",
        None => "menu.mode.unknown",
    };
    let (ago, number) = world.played.map_or(("menu.ago.never", 0), ago);
    let (size, tenths, unit) = size(world.bytes);
    // Three things on one line.
    let rect = ui.take(LINE);
    let part = |from: i32, sevenths: i32| Rect {
        x: rect.x + rect.w * from / 7,
        w: rect.w * sevenths / 7,
        ..rect
    };
    ui.with_words(mode.into(), |ui, words| {
        ui.draw_line(words, part(0, 2), dim());
    });
    ui.with_words(key(ago).with(&[number.into()]), |ui, words| {
        ui.draw_line(words, part(2, 3), dim());
    });
    let args = [size.into(), tenths.into(), Arg::Key(unit)];
    ui.with_words(key("menu.worlds.size").with(&args), |ui, words| {
        let style = TextStyle {
            align: Align::End,
            ..dim()
        };
        ui.draw_line(words, part(5, 2), style);
    });
}

/// The text that says how long ago, and the number in it.
fn ago(since: Duration) -> (&'static str, i64) {
    let minutes = i64::try_from(since.as_secs() / 60).unwrap_or(i64::MAX);
    match minutes {
        0 => ("menu.ago.now", 0),
        1..60 => ("menu.ago.minutes", minutes),
        60..1440 => ("menu.ago.hours", minutes / 60),
        1440..2880 => ("menu.ago.yesterday", 1),
        _ => ("menu.ago.days", minutes / 1440),
    }
}

/// Whole units, tenths of one, and the text of the unit.
fn size(bytes: u64) -> (i64, i64, &'static str) {
    const UNITS: [&str; 3] = ["menu.unit.kb", "menu.unit.mb", "menu.unit.gb"];
    let mut tenths = bytes.saturating_mul(10) / 1024;
    let mut unit = 0;
    while tenths >= 10_000 && unit + 1 < UNITS.len() {
        tenths /= 1024;
        unit += 1;
    }
    let tenths = i64::try_from(tenths).unwrap_or(i64::MAX);
    (tenths / 10, tenths % 10, UNITS[unit])
}

/// The name, seed and mode of a world to be made.
#[derive(Clone, Debug, Default)]
pub struct CreateWorld {
    pub name: String,
    pub seed: String,
    pub survival: bool,
}

/// Letters of a name, which has to fit a line of the list.
const NAME_CHARS: usize = 32;
/// More than the largest number that a seed can be.
const SEED_CHARS: usize = 32;

impl Screen for CreateWorld {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let menu = &mut ctx.menu;
        let mut action = ScreenAction::Stay;
        ui.panel(Anchor::Center, 300, |ui| {
            ui.label_with(TextStyle::HEADING, "menu.create.title");
            ui.label_with(dim(), "menu.create.name");
            ui.text_field("menu.create.name_hint", &mut self.name, NAME_CHARS);
            ui.label_with(dim(), "menu.create.seed");
            ui.text_field("menu.create.seed_hint", &mut self.seed, SEED_CHARS);
            let (mode, note) = if self.survival {
                ("menu.mode.survival", "menu.create.survival_note")
            } else {
                ("menu.mode.creative", "menu.create.creative_note")
            };
            if button(ui, menu, key("menu.create.mode").with(&[Arg::Key(mode)])) {
                self.survival ^= true;
            }
            ui.label_with(dim(), note);
            ui.row(&[Width::Share(1), Width::Share(1)], |ui| {
                if button(ui, menu, "menu.create.cancel") {
                    action = ScreenAction::Pop;
                }
                if button(ui, menu, "menu.create.create") {
                    create(self, menu);
                }
            });
        });
        if ui.cancelled() {
            return ScreenAction::Pop;
        }
        action
    }
}

fn create(screen: &CreateWorld, menu: &mut Menu) {
    menu.request(Request::Create {
        name: screen.name.clone(),
        seed: screen.seed.clone(),
        survival: screen.survival,
    });
}

/// Asks before a world is moved away.
#[derive(Clone, Debug)]
pub struct ConfirmDelete {
    pub id: OsString,
    pub name: String,
}

impl Screen for ConfirmDelete {
    fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
        let menu = &mut ctx.menu;
        ui.backdrop(DIM);
        let mut action = ScreenAction::Stay;
        ui.panel(Anchor::Center, 260, |ui| {
            let heading = TextStyle {
                size: 1,
                ..TextStyle::HEADING
            };
            ui.label_with(heading, "menu.delete.title");
            let centred = TextStyle {
                align: Align::Center,
                ..TextStyle::default()
            };
            line(ui, centred, &self.name);
            ui.label_with(dim(), "menu.delete.note");
            // The first widget has the focus, so the harmless answer comes first.
            ui.row(&[Width::Share(1), Width::Share(1)], |ui| {
                if button(ui, menu, "menu.delete.keep") {
                    action = ScreenAction::Pop;
                }
                if button(ui, menu, "menu.delete.delete") {
                    menu.request(Request::Delete(self.id.clone()));
                    action = ScreenAction::Pop;
                }
            });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_sizes_are_said_in_round_numbers() {
        let after = |seconds| ago(Duration::from_secs(seconds));
        assert_eq!(after(59), ("menu.ago.now", 0));
        assert_eq!(after(60), ("menu.ago.minutes", 1));
        assert_eq!(after(3599), ("menu.ago.minutes", 59));
        assert_eq!(after(7200), ("menu.ago.hours", 2));
        assert_eq!(after(90_000), ("menu.ago.yesterday", 1));
        assert_eq!(after(10 * 86_400), ("menu.ago.days", 10));
        assert_eq!(size(0), (0, 0, "menu.unit.kb"));
        assert_eq!(size(1536), (1, 5, "menu.unit.kb"));
        assert_eq!(size(3 << 20), (3, 0, "menu.unit.mb"));
        assert_eq!(size(5 << 30), (5, 0, "menu.unit.gb"));
        assert_eq!(size(u64::MAX).2, "menu.unit.gb");
    }
}
