//! A form filled in with direction, confirm and cancel alone, as from a controller.

mod common;

use std::{cell::RefCell, rc::Rc};

use common::{DOWN, LEFT, OK, PRESS, RELEASE, RIGHT, Table, UP, run, ui};
use outcrop_ui::{
    Anchor, Screen, ScreenAction, ScreenCtx, ScreenStack, Ui, UiEvent, Way, Width, raw,
};
use proptest::prelude::*;

#[derive(Clone, Debug, Default, PartialEq)]
struct World {
    name: String,
    flat: bool,
    size: i32,
    kind: usize,
}

#[derive(Default)]
struct Form {
    world: World,
    sent: Rc<RefCell<Vec<World>>>,
}

impl Screen for Form {
    fn ui(&mut self, ui: &mut Ui, _: &mut ScreenCtx) -> ScreenAction {
        if ui.cancelled() {
            return ScreenAction::Pop;
        }
        ui.panel(Anchor::Center, 240, |ui| {
            ui.text_field(raw("name"), &mut self.world.name, 8);
            ui.toggle(raw("flat"), &mut self.world.flat);
            ui.slider("size", &mut self.world.size, 0..=10, 5);
            ui.list("kinds", 50, 30, 16, |ui, i| {
                if ui.card("kind", 16, self.world.kind == i, |_| ()).clicked {
                    self.world.kind = i;
                }
            });
            ui.row(&[Width::Share(1), Width::Share(1)], |ui| {
                let back = ui.button(raw("back"));
                if ui.button(raw("create")) {
                    self.sent.borrow_mut().push(self.world.clone());
                    return ScreenAction::Pop;
                }
                if back {
                    return ScreenAction::Pop;
                }
                ScreenAction::Stay
            })
        })
    }
}

fn open(form: Form) -> (ScreenStack, Ui) {
    let mut ui = ui((1280, 720));
    ui.set_keyboard(false);
    let mut stack = ScreenStack::new();
    stack.push(form);
    run(&mut stack, &mut ui);
    (stack, ui)
}

const BACK: UiEvent = UiEvent::Cancel;

#[test]
fn a_form_is_filled_in_without_a_keyboard_or_a_pointer() {
    let mut events = vec![
        // The field is first. The letters open with the focus on `1`: below it are `q`, `a`, `z`.
        OK, DOWN, DOWN, OK, // a
        DOWN, OK, // z
    ];
    // Below `z` is Shift, with its middle under `x`. Beside that are Space, Delete and Done.
    events.extend([DOWN, OK, UP, OK]); // X
    events.extend([DOWN, RIGHT, RIGHT, RIGHT, OK]);
    // The toggle, then the slider, one step up and past the end of it.
    events.extend([DOWN, OK, DOWN, RIGHT, RIGHT, LEFT]);
    // The list: the first line that shows, and nine further down.
    events.extend([DOWN; 10]);
    events.push(OK);
    // All the way to its end and out of it.
    events.extend([DOWN; 21]);
    events.extend([RIGHT, OK]);

    let sent = [false, true].map(|all_at_once| {
        let sent = Rc::default();
        let form = Form {
            sent: Rc::clone(&sent),
            ..Form::default()
        };
        let (mut stack, mut ui) = open(form);
        for event in &events {
            assert!(!stack.is_empty());
            ui.push(*event);
            if !all_at_once {
                run(&mut stack, &mut ui);
            }
        }
        run(&mut stack, &mut ui);
        assert!(stack.is_empty(), "the form was sent and has closed");
        sent.borrow().clone()
    });
    let expected = World {
        name: "azX".to_owned(),
        flat: true,
        size: 5,
        kind: 9,
    };
    assert_eq!(sent[0], std::slice::from_ref(&expected));
    // Even if a slow frame gets everything at once, nothing is lost and nothing happens twice.
    assert_eq!(sent[1], [expected]);
}

#[test]
fn cancel_goes_back_one_step_at_a_time() {
    let sent = Rc::default();
    let form = Form {
        world: World {
            name: "old".to_owned(),
            ..World::default()
        },
        sent: Rc::clone(&sent),
    };
    let (mut stack, mut ui) = open(form);
    // Types a letter, and gives up on the letters, not on the form.
    for event in [OK, OK, BACK] {
        ui.push(event);
    }
    run(&mut stack, &mut ui);
    assert_eq!(stack.len(), 1);
    assert_eq!(ui.text_area(), None);
    // To the last button, over everything in between.
    let out = [DOWN; 33].into_iter().chain([RIGHT, OK]);
    out.for_each(|event| ui.push(event));
    run(&mut stack, &mut ui);
    assert_eq!(sent.borrow()[0].name, "old", "the letter is gone again");

    let (mut stack, mut ui) = open(Form::default());
    ui.push(BACK);
    run(&mut stack, &mut ui);
    assert!(stack.is_empty());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Whatever somebody does, it does not matter how it is spread over frames.
    #[test]
    fn frames_do_not_matter(
        events in prop::collection::vec((0..14_usize, any::<bool>(), 0..427_i32, 0..240_i32), 0..80)
    ) {
        // Mostly what somebody does with a keyboard, and drags, clicks and the wheel.
        let mut events: Vec<_> = (events.into_iter())
            .map(|(kind, wait, x, y)| {
                let at = Table::point(x, y);
                let kinds = [
                    UP, DOWN, LEFT, RIGHT, OK, OK, UiEvent::Next, UiEvent::Repeat(Way::Right),
                    at, at, PRESS, RELEASE, UiEvent::Scroll(1.0), UiEvent::Scroll(-1.5),
                ];
                (kinds[kind], wait)
            })
            .collect();
        // What the pointer passes within a frame does not count, and is not meant to.
        let is_place = |event: &UiEvent| matches!(event, UiEvent::Pointer { .. });
        events.dedup_by(|next, last| is_place(&next.0) && is_place(&last.0));
        let mut ends = vec![];
        for spread in [true, false] {
            let sent = Rc::default();
            let form = Form { sent: Rc::clone(&sent), ..Form::default() };
            let (mut stack, mut ui) = open(form);
            for (event, wait) in &events {
                ui.push(*event);
                if spread && *wait {
                    run(&mut stack, &mut ui);
                }
                if stack.is_empty() {
                    break;
                }
            }
            run(&mut stack, &mut ui);
            let end = sent.borrow().clone();
            ends.push((end, stack.len(), ui.draw_list().quads().to_vec()));
        }
        prop_assert_eq!(&ends[0], &ends[1]);
    }
}

#[test]
fn every_way_is_a_way() {
    assert_eq!([UP, DOWN, LEFT, RIGHT], Way::ALL.map(UiEvent::Move));
}
