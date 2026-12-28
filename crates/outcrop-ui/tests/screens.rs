//! Focus, pointer, lists, typing and the stack of screens.

mod common;

use std::{cell::RefCell, collections::BTreeSet, ops::RangeInclusive, rc::Rc};

use common::{Closure, DOWN, LEFT, OK, PRESS, RELEASE, RIGHT, Table, UP, note};
use outcrop_ui::{
    Anchor, EditKey, Lang, PointerButton, Screen, ScreenAction, ScreenCtx, Slot, Text, Ui, UiEvent,
    Way, Width, art, raw,
};
use proptest::prelude::*;

/// Buttons `a`, `b` and `c` below each other in the top left corner: at y 4, 28 and 52.
fn three_buttons(ui: &mut Ui, log: &mut Vec<String>) -> ScreenAction {
    ui.place(Anchor::TopLeft, 100, |ui| {
        for name in ["a", "b", "c"] {
            if ui.button(raw(name)) {
                log.push(name.to_owned());
            }
        }
    });
    ScreenAction::Stay
}

#[test]
fn the_focus_begins_at_the_first_and_goes_around() {
    let mut table = Table::new(three_buttons);
    assert_eq!(table.after([OK]), ["a"]);
    assert_eq!(table.after([DOWN, OK, DOWN, OK]), ["b", "c"]);
    // There is nothing further down, or to the side.
    assert_eq!(table.after([DOWN, LEFT, RIGHT, OK]), ["c"]);
    assert_eq!(table.after([UiEvent::Next, OK]), ["a"]);
    assert_eq!(table.after([UiEvent::Previous, OK, UP, OK]), ["c", "b"]);
}

#[test]
fn a_click_counts_where_it_began() {
    let mut table = Table::new(three_buttons);
    let (a, b) = (Table::point(10, 10), Table::point(10, 34));
    assert_eq!(table.after([b, PRESS, RELEASE]), ["b"]);
    // The pointer took the focus along.
    assert_eq!(table.after([OK]), ["b"]);
    assert_eq!(table.after([a, PRESS, b, RELEASE]), [""; 0]);
    assert_eq!(table.after([RELEASE]), [""; 0]);
    let outside = Table::point(300, 200);
    assert_eq!(table.after([outside, PRESS, RELEASE]), [""; 0]);
    // The focus stays when the pointer goes elsewhere.
    assert_eq!(table.after([OK]), ["a"]);
    // The gap between two belongs to neither.
    assert_eq!(table.after([Table::point(10, 25), PRESS, RELEASE]), [""; 0]);
    let odd = UiEvent::Pointer {
        x: f32::NAN,
        y: f32::INFINITY,
    };
    assert_eq!(table.after([odd, PRESS, RELEASE]), [""; 0]);
}

#[test]
fn a_slot_can_be_used_in_two_ways() {
    let mut table = Table::new(|ui, log| {
        ui.place(Anchor::TopLeft, 100, |ui| {
            ui.row(&[Width::Px(20); 2], |ui| {
                for i in 0..2 {
                    note(log, &i.to_string(), ui.slot(i, &Default::default()));
                }
            });
        });
        ScreenAction::Stay
    });
    let right = PointerButton::Secondary;
    let second = Table::point(35, 10);
    let events = [second, UiEvent::Press(right), UiEvent::Release(right)];
    assert_eq!(table.after(events), ["1 alternate"]);
    // Another button than the one that went down.
    assert_eq!(table.after([UiEvent::Press(right), RELEASE]), [""; 0]);
    assert_eq!(
        table.after([LEFT, UiEvent::Alternate, OK]),
        ["0 alternate", "0"]
    );
}

#[test]
fn two_with_the_same_name_are_two() {
    let mut table = Table::new(|ui, log| {
        for i in 0..3 {
            if ui.button(raw("same")) {
                log.push(i.to_string());
            }
        }
        // Numbers are names as well, and a hash of zeros must not be one without an end.
        for i in 3..6 {
            note(log, &i.to_string(), ui.slot(0, &Slot::default()));
        }
        ScreenAction::Stay
    });
    let events = [DOWN, OK, DOWN, OK, DOWN, OK, DOWN, DOWN, OK];
    assert_eq!(table.after(events), ["1", "2", "3", "5"]);
}

#[test]
fn what_is_disabled_is_passed_over() {
    let mut table = Table::new(|ui, log| {
        for (i, name) in ["a", "b", "c"].into_iter().enumerate() {
            ui.enabled(i != 1, |ui| {
                // Inside, nothing can be enabled again.
                ui.enabled(true, |ui| {
                    if ui.button(raw(name)) {
                        log.push(name.to_owned());
                    }
                });
            });
        }
        ScreenAction::Stay
    });
    assert_eq!(table.after([DOWN, OK]), ["c"]);
    assert_eq!(
        table.after([Table::point(10, 34), PRESS, RELEASE, OK]),
        ["c"]
    );
}

#[test]
fn a_slider_is_dragged_and_stepped() {
    let mut value = 40;
    let mut table = Table::new(move |ui, log| {
        ui.place(Anchor::TopLeft, 112, |ui| {
            // The handle is 4 wide and stays 2 from the edges: its middle goes from x 8 to 112.
            if ui.slider("value", &mut value, -50..=150, 20) {
                log.push(value.to_string());
            }
            ui.button(raw("below"));
        });
        ScreenAction::Stay
    });
    assert_eq!(table.after([RIGHT, LEFT, LEFT]), ["60", "40", "20"]);
    let at = |x| Table::point(x, 10);
    assert_eq!(table.after([at(8), PRESS]), ["-50"]);
    // Drags on where nothing else is, and takes the last place of a frame.
    assert_eq!(table.after([at(90), at(29)]), ["-10"]);
    assert_eq!(table.after([Table::point(500, 90)]), ["150"]);
    assert_eq!(table.after([RELEASE, at(12)]), [""; 0]);
    // The end of the range counts even if no step leads there.
    assert_eq!(table.after([at(102), PRESS, RELEASE]), ["130"]);
    assert_eq!(table.after([RIGHT, RIGHT]), ["150"]);
}

#[test]
fn typing_goes_into_the_field_with_the_caret() {
    let mut text = "Hut".to_owned();
    let mut table = Table::new(move |ui, log| {
        ui.place(Anchor::TopLeft, 100, |ui| {
            let field = ui.text_field(raw("hint"), &mut text, 6);
            if field.changed {
                log.push(text.clone());
            }
            if field.submitted {
                log.push(format!("{text}!"));
            }
            if ui.button(raw("next")) {
                log.push("next".to_owned());
            }
        });
        if ui.cancelled() {
            return ScreenAction::Pop;
        }
        ScreenAction::Stay
    });
    // Nobody is typing yet.
    table.ui.push_text("x");
    assert_eq!(table.after([]), [""; 0]);
    assert_eq!(table.ui.text_area(), None);

    table.ui.push(OK);
    table.ui.push_text("té\r\u{8}\n語");
    assert_eq!(table.after([]), ["Hutté語"]);
    let [x, y, w, h] = table.ui.text_area().expect("typing");
    assert!(x > 30 && y >= 12 && w == 3 && h > 20, "{x} {y} {w} {h}");
    // It is full.
    table.ui.push_text("x");
    assert_eq!(table.after([]), [""; 0]);
    let back = UiEvent::Edit(EditKey::Backspace);
    assert_eq!(table.after([back, back, back, LEFT, back]), ["Ht"]);
    let edits = [
        UiEvent::Edit(EditKey::Home),
        UiEvent::Edit(EditKey::Delete),
        back,
        UiEvent::Text('W'),
        UiEvent::Edit(EditKey::End),
        UiEvent::Edit(EditKey::Delete),
        UiEvent::Text('g'),
    ];
    assert_eq!(table.after(edits), ["Wtg"]);

    // What the input method has not finished is no part of the text.
    table.ui.set_preedit("né");
    assert_eq!(table.after([]), [""; 0]);
    table.ui.set_preedit("");
    assert_eq!(table.after([OK]), ["Wtg!"]);
    assert_eq!(table.ui.text_area(), None);

    // Cancel puts back what was there, and closes nothing.
    assert_eq!(
        table.after([OK, UiEvent::Text('s'), UiEvent::Cancel]),
        ["Wtgs", "Wtg"]
    );
    assert_eq!(table.stack.len(), 1);
    // Down leaves the field and keeps the text.
    assert_eq!(
        table.after([OK, UiEvent::Text('s'), DOWN, OK]),
        ["Wtgs", "next"]
    );

    // A click puts the caret between two letters: `W` is 6 wide, from x 10.
    let events = [Table::point(15, 10), PRESS, RELEASE, UiEvent::Text('o')];
    assert_eq!(table.after(events), ["Wotgs"]);
    // The pointer does not take the focus away while somebody types, but a click does.
    let next = Table::point(10, 34);
    assert_eq!(table.after([next, UiEvent::Text('l')]), ["Woltgs"]);
    assert_eq!(table.after([PRESS, RELEASE]), ["next"]);
    assert_eq!(table.ui.text_area(), None);
    table.ui.push(UiEvent::Cancel);
    table.run();
    assert!(table.stack.is_empty());
}

#[test]
fn a_long_list_follows_the_focus_and_the_wheel() {
    let mut table = Table::new(|ui, log| {
        ui.place(Anchor::TopLeft, 200, |ui| {
            ui.list("lines", 100, 1_000_000, 20, |ui, i| {
                note(log, &i.to_string(), ui.card("line", 20, false, |_| ()));
            });
            if ui.button(raw("below")) {
                log.push("below".to_owned());
            }
        });
        ScreenAction::Stay
    });
    let count = table.ui.draw_list().quads().len();
    assert!(count < 200, "only what shows is drawn, not {count}");
    let mut events = vec![DOWN; 250];
    events.push(OK);
    events.extend([UP; 100]);
    events.push(OK);
    assert_eq!(table.after(events), ["250", "150"]);
    // Ten notches are 240 pixels, and each line takes 24 of them.
    let wheel = [Table::point(20, 40), UiEvent::Scroll(-10.0), OK];
    let line: usize = table.after(wheel)[0].parse().unwrap();
    assert!((155..=161).contains(&line), "{line}");
    let wheel = [UiEvent::Scroll(1e9), UiEvent::Scroll(f32::NAN), OK];
    let line: usize = table.after(wheel)[0].parse().unwrap();
    assert!(line < 5, "{line}");
    // Straight to the end with the wheel, and then out of it with the focus.
    table.after([UiEvent::Scroll(-1e9)]);
    let mut events = vec![DOWN; 6];
    events.push(OK);
    assert_eq!(table.after(events), ["below"]);
    let back = table.after([UP, OK]);
    assert_eq!(back, ["999999"]);
}

#[test]
fn a_list_shows_what_is_above_its_first_widget_again() {
    let mut table = Table::new(|ui, log| {
        ui.place(Anchor::TopLeft, 200, |ui| {
            ui.scroll("settings", 80, |ui| {
                ui.label(raw("one\ntwo"));
                for name in ["a", "b", "c", "d", "e"] {
                    if ui.button(raw(name)) {
                        log.push(name.to_owned());
                    }
                }
                ui.label(raw("three\nfour"));
            });
        });
        ScreenAction::Stay
    });
    let start = table.ui.draw_list().quads().to_vec();
    assert_eq!(table.after([DOWN, DOWN, DOWN, DOWN, OK]), ["e"]);
    assert_ne!(table.ui.draw_list().quads(), start);
    assert_eq!(table.after([UP, UP, UP, UP, OK]), ["a"]);
    assert_eq!(table.ui.draw_list().quads(), start);
}

#[test]
fn text_without_widgets_can_be_read_to_its_end() {
    let mut table = Table::new(|ui, _| {
        ui.place(Anchor::TopLeft, 200, |ui| {
            ui.scroll("credits", 60, |ui| {
                for _ in 0..20 {
                    ui.label(raw("somebody"));
                }
            });
            ui.button(raw("back"));
        });
        ScreenAction::Stay
    });
    let mut views = BTreeSet::new();
    for _ in 0..20 {
        table.after([DOWN]);
        views.insert(format!("{:?}", table.ui.draw_list().quads()));
    }
    // 20 lines of 16 pixels in a view of 50, 24 pixels at a time, and then the button.
    assert!((10..=16).contains(&views.len()), "{}", views.len());
}

#[test]
fn when_a_line_goes_the_one_beside_it_gets_the_focus() {
    let mut names = vec!["a", "b", "c", "d"];
    let mut table = Table::new(move |ui, log| {
        let mut gone = None;
        for (i, name) in names.iter().enumerate() {
            if ui.button(raw(name)) {
                gone = Some(i);
            }
        }
        if let Some(i) = gone {
            log.push(names.remove(i).to_owned());
        }
        ScreenAction::Stay
    });
    assert_eq!(table.after([DOWN, OK, OK]), ["b", "c"]);
    assert_eq!(table.after([OK, OK, OK]), ["d", "a"]);
}

#[test]
fn a_screen_below_keeps_its_focus_and_hears_nothing() {
    struct Over;
    impl Screen for Over {
        fn ui(&mut self, ui: &mut Ui, _: &mut ScreenCtx) -> ScreenAction {
            if ui.button(raw("a")) || ui.cancelled() {
                return ScreenAction::Pop;
            }
            ScreenAction::Stay
        }
        fn covers(&self) -> bool {
            false
        }
    }
    let mut table = Table::new(|ui, log| {
        three_buttons(ui, log);
        if ui.cancelled() {
            log.push("cancelled".to_owned());
        }
        if log.last().is_some_and(|name| name == "b") {
            return ScreenAction::push(Over);
        }
        ScreenAction::Stay
    });
    assert_eq!(table.after([DOWN, OK]), ["b"]);
    assert_eq!(table.stack.len(), 2);
    let below = Table::point(10, 58);
    assert_eq!(table.after([below, UiEvent::Next]), [""; 0]);
    assert_eq!(table.after([UiEvent::Cancel]), [""; 0]);
    assert_eq!(table.stack.len(), 1);
    // It is still on `b`: what the pointer did on top does not count here.
    assert_eq!(table.after([DOWN, OK]), ["c"]);
}

#[test]
fn replacing_and_clearing() {
    let mut table = Table::new(|ui, _| {
        if ui.button(raw("go")) {
            return ScreenAction::replace(Closure(|ui: &mut Ui| {
                ui.button(raw("there"));
                ScreenAction::Stay
            }));
        }
        ScreenAction::Stay
    });
    table.after([OK]);
    assert_eq!(table.stack.len(), 1);
    assert!(!table.ui.draw_list().quads().is_empty());
    table.stack.clear(&mut table.ui);
    table.run();
    assert!(table.stack.is_empty());
    assert!(table.ui.draw_list().quads().is_empty());
}

#[test]
fn odd_sizes_do_no_harm() {
    let draw = |ui: &mut Ui, _: &mut Vec<String>| {
        for (width, height) in [(-5, -5), (0, 0), (1, 1), (13, 3), (100_000, 100_000)] {
            ui.panel(Anchor::Center, width, |ui| {
                ui.row(
                    &[Width::Px(width), Width::Share(-1), Width::Share(0)],
                    |ui| {
                        ui.button(raw("a long name"));
                        ui.scroll("s", height, |ui| ui.label(raw("some more words")));
                        ui.list("l", height, 5, width, |ui, _| {
                            ui.slider("v", &mut 5, RangeInclusive::new(7, 3), 0);
                        });
                        ui.text_field(raw(""), &mut "text".to_owned(), 0);
                    },
                );
                ui.row(&[], |ui| ui.toggle(raw("t"), &mut true));
                ui.panel(Anchor::BottomRight, height, |_| ());
            });
            ui.tooltip(raw("word ".repeat(200).as_str()));
        }
        ScreenAction::Stay
    };
    for size in [(0, 0), (1, 1), (37, 1000), (u32::MAX, u32::MAX)] {
        let mut table = Table::new(draw);
        table.ui.resize(size, Some(0));
        table.after([DOWN, RIGHT, OK, UiEvent::Next, OK, UiEvent::Next, UP]);
    }
}

/// Things within each other.
#[derive(Clone, Debug)]
enum Part {
    Button,
    Slider,
    Row(Vec<Part>),
    Column(Vec<Part>),
}

impl Part {
    fn any() -> impl Strategy<Value = Self> {
        let leaf = prop_oneof![4 => Just(Self::Button), 1 => Just(Self::Slider)];
        leaf.prop_recursive(3, 16, 4, |inner| {
            let some = prop::collection::vec(inner, 1..5);
            prop_oneof![
                some.clone().prop_map(Self::Row),
                some.prop_map(Self::Column)
            ]
        })
    }

    fn draw(&self, ui: &mut Ui, next: &mut usize, log: &mut Vec<String>) {
        let name = next.to_string();
        match self {
            Self::Button => {
                *next += 1;
                note(log, &name, ui.card(&name, 20, false, |_| ()));
            }
            Self::Slider => {
                *next += 1;
                // Used by its number. It has no room to change, as at the end of its range.
                ui.scope(&name, |ui| ui.slider("s", &mut 1, 1..=1, 1));
            }
            Self::Row(parts) => {
                ui.row(&[Width::Share(1); 8][..parts.len()], |ui| {
                    parts.iter().for_each(|part| part.draw(ui, next, log));
                });
            }
            Self::Column(parts) => ui.column(|ui| {
                parts.iter().for_each(|part| part.draw(ui, next, log));
            }),
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// The promise of the toolkit: from everywhere, the four directions lead everywhere.
    #[test]
    fn directions_reach_every_widget(parts in prop::collection::vec(Part::any(), 1..5)) {
        let shared = parts.clone();
        let count = Rc::new(RefCell::new(0));
        let counted = Rc::clone(&count);
        let mut table = Table::new(move |ui, log| {
            let mut next = 0;
            ui.place(Anchor::Top, 390, |ui| {
                shared.iter().for_each(|part| part.draw(ui, &mut next, log));
            });
            *counted.borrow_mut() = next;
            ScreenAction::Stay
        });
        // High enough for all of them. What does not fit on a screen belongs in a list.
        table.ui.resize((400, 1 << 14), None);
        table.run();
        let count = *count.borrow();
        let ways = common_ways(&mut table, count);
        for start in 0..count {
            let mut seen = BTreeSet::from([start]);
            let mut open = vec![start];
            while let Some(at) = open.pop() {
                for to in ways[at] {
                    if seen.insert(to) {
                        open.push(to);
                    }
                }
            }
            prop_assert_eq!(seen.len(), count, "from {}: {:?}", start, ways);
        }
    }
}

/// Where each direction leads from each widget, which are told apart by the mark of the focus.
fn common_ways(table: &mut Table, count: usize) -> Vec<[usize; 4]> {
    let mark = |table: &Table| format!("{:?}", table.ui.draw_list().quads().last_chunk::<9>());
    let mut marks = vec![];
    for _ in 0..count {
        marks.push(mark(table));
        table.after([UiEvent::Next]);
    }
    let place = |mark: &String| marks.iter().position(|m| m == mark).expect("a widget");
    (0..count)
        .map(|_| {
            let here = place(&mark(table));
            let ways = Way::ALL.map(|way| {
                table.after([UiEvent::Move(way)]);
                let there = place(&mark(table));
                // Back to where it was, in order.
                let steps = (here + count - there) % count;
                table.after(vec![UiEvent::Next; steps]);
                there
            });
            table.after([UiEvent::Next]);
            ways
        })
        .collect()
}

#[test]
fn a_text_can_come_from_anywhere() {
    fn takes<'a>(_: impl Into<Text<'a>>) {}
    takes("a.key");
    takes(raw("as it is"));
    takes(outcrop_ui::key("a.key").with(&[1.into()]));
}

#[test]
fn every_text_can_be_written_with_the_font() {
    let lang = Lang::load(&common::packs(), "en").expect("the base pack has it");
    assert!(lang.iter().count() > 10);
    // This one shows what happens to a letter that is not there.
    for (key, text) in lang.iter().filter(|(key, _)| *key != "gallery.words") {
        let missing = |c: &char| *c != '\n' && art::glyph(*c) == art::MISSING;
        assert_eq!(text.chars().find(missing), None, "in {key}");
    }
}

#[test]
fn what_was_meant_for_the_last_screen_is_not_for_the_next() {
    fn screen(log: &common::Log) -> impl Screen + use<> {
        let log = Rc::clone(log);
        Closure(move |ui: &mut Ui| {
            if ui.button(raw("a")) {
                log.borrow_mut().push("a".to_owned());
            }
            if ui.cancelled() {
                return ScreenAction::Pop;
            }
            ScreenAction::Stay
        })
    }
    let mut table = Table::new(|_, _| ScreenAction::Stay);
    let log = Rc::clone(&table.log);
    let closings: [fn(&mut Table); 3] = [
        // Two presses in one slow frame, of which the first is enough.
        |table| {
            table.ui.push(UiEvent::Cancel);
            table.ui.push(UiEvent::Cancel);
            table.ui.push(OK);
            table.run();
        },
        |table| {
            table.ui.push(OK);
            table.stack.clear(&mut table.ui);
        },
        |table| {
            table.ui.push(OK);
            assert!(table.stack.pop(&mut table.ui));
            assert!(!table.stack.pop(&mut table.ui));
        },
    ];
    for close in closings {
        table.stack.clear(&mut table.ui);
        table.stack.push(screen(&log));
        table.run();
        close(&mut table);
        assert!(table.stack.is_empty() && !table.ui.is_busy());
        table.stack.push(screen(&log));
        assert_eq!(table.after([]), [""; 0]);
        assert_eq!(table.stack.len(), 1);
        assert_eq!(table.after([OK]), ["a"], "it hears what comes from now on");
    }
}

#[test]
fn the_game_can_close_the_screen_on_top() {
    let mut table = Table::new(three_buttons);
    table.after([DOWN]);
    table.stack.push(Closure(|_: &mut Ui| ScreenAction::Stay));
    table.run();
    assert!(table.stack.pop(&mut table.ui));
    assert_eq!(table.stack.len(), 1);
    assert_eq!(table.after([OK]), ["b"]);
}

/// Sliders `p` and `q`, and a field `f`, at y 4, 28 and 52.
fn sliders() -> Table {
    let (mut p, mut q, mut text) = (5, 5, String::new());
    Table::new(move |ui, log| {
        ui.place(Anchor::TopLeft, 100, |ui| {
            if ui.slider("p", &mut p, 0..=10, 1) {
                log.push(format!("p{p}"));
            }
            if ui.slider("q", &mut q, 0..=10, 1) {
                log.push(format!("q{q}"));
            }
            if ui.text_field(raw("f"), &mut text, 9).changed {
                log.push(format!("f{text}"));
            }
        });
        ScreenAction::Stay
    })
}

#[test]
fn a_drag_belongs_to_the_slider_that_it_began_on() {
    let at = |x| Table::point(x, 10);
    for downs in [1, 2] {
        let mut table = sliders();
        assert_eq!(table.after([at(102), PRESS]), ["p10"]);
        table.after(vec![DOWN; downs]);
        assert_eq!(table.after([at(8)]), ["p0"]);
        assert_eq!(table.ui.text_area(), None);
        // The mark is where something happens.
        table.after([RELEASE]);
        assert_eq!(table.after([RIGHT]), ["p1"]);
    }
}

#[test]
fn a_drag_ends_when_a_screen_covers_it() {
    let mut table = sliders();
    let at = |x| Table::point(x, 10);
    assert_eq!(table.after([at(102), PRESS]), ["p10"]);
    table.stack.push(Closure(|ui: &mut Ui| {
        if ui.cancelled() {
            return ScreenAction::Pop;
        }
        ScreenAction::Stay
    }));
    table.after([RELEASE, UiEvent::Cancel]);
    assert_eq!(table.stack.len(), 1);
    assert_eq!(table.after([at(8)]), [""; 0]);

    // Typing ends as well, and keeps the text.
    table.after([Table::point(10, 58), PRESS, RELEASE]);
    assert_eq!(table.after([UiEvent::Text('x')]), ["fx"]);
    table.stack.push(Closure(|_: &mut Ui| ScreenAction::Stay));
    table.run();
    table.stack.pop(&mut table.ui);
    assert_eq!(table.after([UiEvent::Text('y')]), [""; 0]);
    assert_eq!(table.ui.text_area(), None);
}

/// Settings may come from a file that somebody has edited.
#[test]
fn a_value_out_of_range_is_left_alone() {
    let mut value = 64;
    let mut table = Table::new(move |ui, log| {
        if ui.slider("s", &mut value, 2..=32, 1) || value != 64 {
            log.push(value.to_string());
        }
        ScreenAction::Stay
    });
    assert_eq!(table.after([]), [""; 0]);
    assert_eq!(table.after([RIGHT]), [""; 0], "there is no more");
    assert_eq!(table.after([LEFT])[0], "32");
}

#[test]
fn unfinished_text_does_not_go_to_the_next_field() {
    let mut table = Table::new(|ui, _| {
        ui.place(Anchor::TopLeft, 100, |ui| {
            for name in ["f", "g"] {
                ui.text_field(raw(name), &mut String::new(), 9);
            }
        });
        ScreenAction::Stay
    });
    let ways: [&[UiEvent]; 3] = [
        &[OK, DOWN, OK],
        &[UiEvent::Cancel, DOWN, OK],
        &[Table::point(10, 34), PRESS, RELEASE],
    ];
    for way in ways {
        table.after([UP, OK]);
        let empty = table.ui.draw_list().quads().len();
        table.ui.set_preedit("né");
        table.after([]);
        assert!(table.ui.draw_list().quads().len() > empty);
        table.after(way.iter().copied());
        assert!(table.ui.text_area().is_some());
        assert_eq!(table.ui.draw_list().quads().len(), empty);
        table.after([UiEvent::Cancel]);
    }
}

#[test]
fn holding_a_direction_does_not_leave_the_slider() {
    let (mut p, mut q) = (8, 5);
    let mut table = Table::new(move |ui, log| {
        ui.row(&[Width::Share(1); 2], |ui| {
            if ui.slider("p", &mut p, 0..=10, 1) {
                log.push(format!("p{p}"));
            }
            if ui.slider("q", &mut q, 0..=10, 1) {
                log.push(format!("q{q}"));
            }
        });
        ScreenAction::Stay
    });
    let again = UiEvent::Repeat(Way::Right);
    let held = [RIGHT, again, again, again];
    assert_eq!(table.after(held), ["p9", "p10"]);
    // Pressed anew it goes on, and holding that changes nothing.
    assert_eq!(table.after(held), [""; 0]);
    assert_eq!(table.after(held), ["q6", "q7", "q8", "q9"]);
}

#[test]
fn a_step_right_after_a_drag_counts() {
    let mut value = 5;
    let mut table = Table::new(move |ui, log| {
        ui.place(Anchor::TopLeft, 100, |ui| {
            if ui.slider("s", &mut value, 0..=10, 1) {
                log.push(value.to_string());
            }
        });
        ScreenAction::Stay
    });
    let left = Table::point(8, 10);
    let right = Table::point(102, 10);
    assert_eq!(table.after([left, PRESS, RELEASE, LEFT, RIGHT]), ["0", "1"]);
    assert_eq!(table.after([right, PRESS, RELEASE, LEFT]), ["10", "9"]);
}

/// Settings can change the scale while the pointer rests on the button that does it.
#[test]
fn a_resting_pointer_stays_where_it_is_on_another_scale() {
    let mut table = Table::new(|ui, log| {
        ui.place(Anchor::TopLeft, 200, |ui| {
            for i in 0..8 {
                if ui.button(raw(&i.to_string())) {
                    log.push(i.to_string());
                }
            }
        });
        ScreenAction::Stay
    });
    table.ui.resize(common::SIZE, Some(1));
    // The buttons are 24 apart from 4 on. At scale 3, this is y 53.
    let place = UiEvent::Pointer { x: 30.5, y: 160.5 };
    assert_eq!(table.after([place, PRESS, RELEASE]), ["6"]);
    table.ui.resize(common::SIZE, Some(3));
    assert_eq!(table.after([PRESS, RELEASE]), ["2"]);
}
