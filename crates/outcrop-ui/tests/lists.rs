//! Everything in a list can be reached and read with directions alone, and the focus stays in
//! sight.

mod common;

use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use common::{DOWN, LEFT, OK, RIGHT, Table, UP, note};
use outcrop_ui::{Anchor, ScreenAction, Ui, UiEvent, Width, art, raw};
use proptest::prelude::*;

fn button(ui: &mut Ui, log: &mut Vec<String>, name: &str) {
    if ui.button(raw(name)) {
        log.push(name.to_owned());
    }
}

fn paragraph(ui: &mut Ui, lines: usize) {
    for _ in 0..lines {
        ui.label(raw("some words"));
    }
}

/// Goes one way, confirming after each step. What was used, in order, without repeats.
fn on_the_way(table: &mut Table, way: UiEvent, steps: usize) -> Vec<String> {
    let mut used: Vec<String> = vec![];
    for _ in 0..steps {
        used.extend(table.after([OK]));
        table.after([way]);
    }
    used.dedup();
    used
}

#[test]
fn a_button_below_a_long_text_is_reached() {
    for outside in [false, true] {
        let mut table = Table::new(move |ui, log| {
            ui.place(Anchor::TopLeft, 200, |ui| {
                ui.scroll("terms", 80, |ui| {
                    paragraph(ui, 20);
                    button(ui, log, "agree");
                });
                if outside {
                    button(ui, log, "back");
                }
            });
            ScreenAction::Stay
        });
        let expected = if outside {
            vec!["agree", "back"]
        } else {
            vec!["agree"]
        };
        assert_eq!(on_the_way(&mut table, DOWN, 40), expected);
        let expected = if outside {
            vec!["back", "agree"]
        } else {
            vec!["agree"]
        };
        assert_eq!(on_the_way(&mut table, UP, 40), expected);
        // Tab goes to it at once, whatever is between.
        table.after([UiEvent::Next]);
        assert_eq!(table.after([OK]), ["agree"]);
    }
}

#[test]
fn lines_that_cannot_be_used_are_no_barrier() {
    let mut table = Table::new(|ui, log| {
        ui.place(Anchor::TopLeft, 200, |ui| {
            button(ui, log, "above");
            // Five lines of text, some lines, a long gap, and more lines.
            ui.list("lines", 100, 45, 20, |ui, i| match i {
                0..5 => ui.label(raw("a heading")),
                _ => ui.enabled(!(8..26).contains(&i), |ui| {
                    note(log, &i.to_string(), ui.card("line", 20, false, |_| ()));
                }),
            });
            button(ui, log, "below");
        });
        ScreenAction::Stay
    });
    let mut expected = vec!["above".to_owned()];
    expected.extend((5..8).chain(26..45).map(|i| i.to_string()));
    expected.push("below".to_owned());
    assert_eq!(on_the_way(&mut table, DOWN, 80), expected);
    expected.reverse();
    assert_eq!(on_the_way(&mut table, UP, 80), expected);

    // In reading order as well.
    expected.reverse();
    let used = on_the_way(&mut table, UiEvent::Next, 60);
    assert_eq!(used[..expected.len()], expected);
    while table.after([OK]) != ["below"] {
        table.after([UiEvent::Next]);
    }
    expected.reverse();
    let used = on_the_way(&mut table, UiEvent::Previous, 60);
    assert_eq!(used[..expected.len()], expected);
}

#[test]
fn a_list_in_a_list_is_reached_below_the_fold() {
    for last in [true, false] {
        let mut table = Table::new(move |ui, log| {
            ui.place(Anchor::TopLeft, 200, |ui| {
                ui.scroll("outer", 100, |ui| {
                    button(ui, log, "a");
                    paragraph(ui, 8);
                    ui.list("inner", 60, 12, 20, |ui, i| {
                        note(log, &i.to_string(), ui.card("line", 20, false, |_| ()));
                    });
                    if !last {
                        button(ui, log, "b");
                    }
                });
                button(ui, log, "c");
            });
            ScreenAction::Stay
        });
        let mut expected = vec!["a".to_owned()];
        expected.extend((0..12).map(|i| i.to_string()));
        if !last {
            expected.push("b".to_owned());
        }
        expected.push("c".to_owned());
        assert_eq!(on_the_way(&mut table, DOWN, 60), expected);
        expected.reverse();
        assert_eq!(on_the_way(&mut table, UP, 60), expected);
    }
}

#[test]
fn text_after_the_last_widget_can_be_read() {
    let mut table = Table::new(|ui, log| {
        ui.place(Anchor::TopLeft, 200, |ui| {
            ui.scroll("notes", 80, |ui| {
                button(ui, log, "a");
                paragraph(ui, 20);
            });
            button(ui, log, "b");
        });
        ScreenAction::Stay
    });
    let mut views = BTreeSet::new();
    let mut steps = 0;
    while table.after([OK]) != ["b"] {
        views.insert(format!("{:?}", table.ui.draw_list().quads()));
        table.after([DOWN]);
        steps += 1;
        assert!(steps < 40, "never leaves the list");
    }
    // 20 + 20 × 16 pixels and gaps in a view of 70, 24 pixels at a time.
    assert!(views.len() >= 12, "{}", views.len());
}

#[test]
fn the_wheel_does_not_leave_the_focus_behind() {
    let mut table = Table::new(|ui, log| {
        ui.place(Anchor::TopLeft, 200, |ui| {
            ui.scroll("settings", 100, |ui| {
                for name in ["a", "b", "c", "d", "e", "f", "g", "h"] {
                    button(ui, log, name);
                }
                paragraph(ui, 20);
            });
        });
        ScreenAction::Stay
    });
    // Two notches are 48 pixels, which is two buttons.
    assert_eq!(table.after([UiEvent::Scroll(-2.0), OK]), ["c"]);
    assert_eq!(table.after([UiEvent::Scroll(-2.0), OK]), ["e"]);
    // Among the text there is nothing to use, and the focus is on the list.
    assert_eq!(table.after([UiEvent::Scroll(-8.0), OK]), [""; 0]);
    assert_eq!(table.after([UiEvent::Scroll(100.0), OK]).len(), 1);
}

#[test]
fn a_slider_out_of_sight_is_not_changed() {
    let mut value = 5;
    let mut table = Table::new(move |ui, log| {
        ui.place(Anchor::TopLeft, 200, |ui| {
            ui.scroll("settings", 60, |ui| {
                if ui.slider("s", &mut value, 0..=10, 1) {
                    log.push(value.to_string());
                }
                paragraph(ui, 20);
            });
        });
        ScreenAction::Stay
    });
    assert_eq!(table.after([RIGHT]), ["6"]);
    assert_eq!(table.after([UiEvent::Scroll(-5.0), RIGHT, LEFT]), [""; 0]);
    assert_eq!(table.after([UiEvent::Scroll(5.0), RIGHT]), ["7"]);
}

/// After a change of size, the list goes to where the focus is, and not the other way round.
#[test]
fn the_focus_survives_another_size() {
    let mut table = Table::new(|ui, log| {
        let height = ui.area().h - 40;
        ui.place(Anchor::TopLeft, 200, |ui| {
            ui.scroll("settings", height, |ui| {
                for i in 0..30 {
                    button(ui, log, &i.to_string());
                }
            });
        });
        ScreenAction::Stay
    });
    table.ui.resize((400, 900), Some(1));
    table.after(vec![DOWN; 25]);
    assert_eq!(table.after([OK]), ["25"]);
    table.ui.resize((400, 240), Some(1));
    // Even if it is used right away.
    assert_eq!(table.after([OK]), ["25"]);
    table.ui.resize((1280, 720), None);
    assert_eq!(table.after([UP, OK]), ["24"]);
}

/// Whatever the sizes, a button is all there when the focus comes to it, and is not used any more
/// when most of it has gone.
#[test]
fn a_button_that_is_cut_off_is_not_used() {
    // How many rows of the mark can be seen, which goes 2 pixels further than the button.
    let seen = |table: &Table| {
        let slice = art::FOCUS;
        let columns = slice.x..slice.x + slice.w;
        let rows = slice.y..slice.y + slice.h;
        let quads = table.ui.draw_list().quads().iter();
        let mark = quads.filter(|q| columns.contains(&q.from[0]) && rows.contains(&q.from[1]));
        let top = mark.clone().map(|q| q.min[1].max(q.clip_min[1])).min();
        let bottom = mark
            .map(|q| (q.min[1] + q.size[1]).min(q.clip_max[1]))
            .max();
        bottom.expect("a mark") - top.expect("a mark")
    };
    for height in 34..90 {
        for (way, back) in [(DOWN, UP), (UP, DOWN)] {
            let mut table = Table::new(move |ui, log| {
                ui.place(Anchor::TopLeft, 200, |ui| {
                    ui.scroll("notes", height, |ui| {
                        paragraph(ui, 9);
                        ui.space(height % 7);
                        button(ui, log, "a");
                        paragraph(ui, 9);
                    });
                });
                ScreenAction::Stay
            });
            table.after(vec![back; 30]);
            let mut rows = vec![];
            for _ in 0..30 {
                if table.after([OK]) == ["a"] {
                    rows.push(seen(&table));
                }
                table.after([way]);
            }
            assert_eq!(rows.first(), Some(&24), "{height}, {way:?}: {rows:?}");
            assert!(
                rows.iter().all(|rows| *rows >= 12),
                "{height}, {way:?}: {rows:?}"
            );
        }
    }
}

/// Something in a list.
#[derive(Clone, Debug)]
enum Line {
    Button,
    Disabled,
    Text(usize),
    Row(usize),
    Scroll(Vec<Line>),
    /// Of so many lines, with those that can be used.
    List(Vec<bool>),
}

impl Line {
    fn any() -> impl Strategy<Value = Self> {
        let leaf = prop_oneof![
            4 => Just(Self::Button),
            1 => Just(Self::Disabled),
            2 => (1..9_usize).prop_map(Self::Text),
            1 => (2..4_usize).prop_map(Self::Row),
            1 => prop::collection::vec(prop::bool::weighted(0.4), 1..12).prop_map(Self::List),
        ];
        leaf.prop_recursive(2, 10, 5, |inner| {
            prop::collection::vec(inner, 1..5).prop_map(Self::Scroll)
        })
    }

    fn count(&self) -> usize {
        match self {
            Self::Button => 1,
            Self::Disabled | Self::Text(_) => 0,
            Self::Row(count) => *count,
            Self::Scroll(lines) => lines.iter().map(Self::count).sum(),
            Self::List(lines) => lines.iter().filter(|is_on| **is_on).count(),
        }
    }

    fn draw(&self, ui: &mut Ui, id: &mut usize, next: &mut usize, focus: &Cell<Option<usize>>) {
        *id += 1;
        // No two texts are the same, so that the picture tells how far each list has moved.
        let part = *id;
        let text = |ui: &mut Ui, i: usize| ui.label(raw(&format!("{part}, {i}")));
        let card = |ui: &mut Ui, number: usize| {
            if ui.card(&number.to_string(), 20, false, |_| ()).focused {
                focus.set(Some(number));
            }
        };
        match self {
            Self::Button => card(ui, *next),
            Self::Disabled => {
                ui.enabled(false, |ui| ui.button(raw("off")));
            }
            Self::Text(lines) => (0..*lines).for_each(|i| text(ui, i)),
            Self::Row(count) => ui.row(&[Width::Share(1); 4][..*count], |ui| {
                (0..*count).for_each(|i| card(ui, *next + i));
            }),
            Self::Scroll(lines) => {
                ui.scroll("scroll", 70, |ui| {
                    lines.iter().for_each(|line| line.draw(ui, id, next, focus));
                });
                return;
            }
            Self::List(lines) => ui.list("list", 60, lines.len(), 20, |ui, i| {
                if lines[i] {
                    let before = lines[..i].iter().filter(|is_on| **is_on);
                    card(ui, *next + before.count());
                } else {
                    text(ui, i);
                }
            }),
        }
        *next += self.count();
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    /// As without lists: from everywhere, the four directions lead everywhere.
    #[test]
    fn directions_reach_everything_in_lists(lines in prop::collection::vec(Line::any(), 1..4)) {
        let count: usize = lines.iter().map(Line::count).sum();
        let focus = Rc::new(Cell::new(None));
        let table = || {
            let (lines, focus) = (lines.clone(), Rc::clone(&focus));
            let mut table = Table::new(move |ui, _| {
                focus.set(None);
                ui.place(Anchor::Top, 300, |ui| {
                    let (mut id, mut next) = (0, 0);
                    for line in &lines {
                        line.draw(ui, &mut id, &mut next, &focus);
                    }
                });
                ScreenAction::Stay
            });
            table.ui.resize((400, 2000), Some(1));
            table.run();
            table
        };
        // Every state that directions lead to, by what is seen, with what leads there.
        let look = |table: &Table| format!("{:?}", table.ui.draw_list().quads());
        let start = table();
        let mut numbers = BTreeMap::from([(look(&start), 0)]);
        let mut states = vec![(vec![], focus.get())];
        let mut from: Vec<Vec<usize>> = vec![vec![]];
        let mut at = 0;
        while at < states.len() {
            for way in [DOWN, UP, LEFT, RIGHT] {
                let mut events = states[at].0.clone();
                events.push(way);
                let mut table = table();
                table.after(events.iter().copied());
                let number = *numbers.entry(look(&table)).or_insert(states.len());
                if number == states.len() {
                    states.push((events, focus.get()));
                    from.push(vec![]);
                }
                from[number].push(at);
            }
            at += 1;
            prop_assert!(at < 400, "too many states for this test");
        }
        for wanted in 0..count {
            let mut open: Vec<usize> = (0..states.len())
                .filter(|state| states[*state].1 == Some(wanted))
                .collect();
            let mut seen: BTreeSet<usize> = open.iter().copied().collect();
            while let Some(state) = open.pop() {
                open.extend(from[state].iter().filter(|state| seen.insert(**state)));
            }
            prop_assert_eq!(seen.len(), states.len(), "{} is not reached from everywhere", wanted);
        }
    }
}
