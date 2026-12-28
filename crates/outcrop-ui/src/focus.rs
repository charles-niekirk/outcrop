//! Which widget the player means.
//!
//! What was drawn in the last frame decides what the input of this one does: by then every widget
//! is known, so the focus can go to one that has not been called yet. A widget then asks whether
//! it was used. In each frame at most one is. What comes after that waits for the next frame,
//! because what was used may have changed the screen.

use crate::{EditKey, PointerButton, Rect, Ui, UiEvent, Way, field::Editing};

/// Virtual pixels per notch of the wheel.
const NOTCH: f32 = 24.0;
/// How far the content of a list without widgets moves at a time.
const LINE: i32 = 24;
/// Kept visible around the widget that a list scrolls to, for the mark of the focus.
const MARGIN: i32 = 2;

/// Tells widgets apart from one frame to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Id(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Button,
    /// Whether there is room to either side of its value.
    Slider {
        less: bool,
        more: bool,
    },
    Field,
    /// A list without any widget in it, which has the focus itself in order to be read.
    Reader,
}

/// A widget as it was drawn.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Widget {
    pub id: Id,
    pub rect: Rect,
    pub clip: Rect,
    pub list: Option<Id>,
    /// Only those of the highest layer can be used.
    pub layer: u8,
    pub kind: Kind,
}

impl Widget {
    fn seen(&self) -> Rect {
        self.rect.intersect(self.clip)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct List {
    pub id: Id,
    /// Where its content shows.
    pub view: Rect,
    /// How far the content has moved up.
    pub offset: i32,
    /// The height of all of it.
    pub content: i32,
    /// Whether every widget in it is known, and not only those near the view.
    pub complete: bool,
}

impl List {
    pub fn furthest(&self) -> i32 {
        (self.content - self.view.h).max(0)
    }
}

/// What happened to the widget with the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fired {
    Confirm,
    Alternate,
    Less,
    More,
    /// The pointer went down on it or drags it, at this x.
    At(i32),
}

/// What a screen keeps from one frame to the next.
#[derive(Debug, Default)]
pub(crate) struct Memory {
    pub widgets: Vec<Widget>,
    pub lists: Vec<List>,
    pub focus: Option<Id>,
    /// Where that was, in case it goes away.
    pub focus_rect: Rect,
    /// What a button of the pointer went down on.
    pub held: Option<(Id, PointerButton)>,
    pub editing: Option<Editing>,
    /// Something was used in the last frame, so the screen may have other widgets by now than
    /// those it had then. They are only known after a frame without input.
    pub used: bool,
}

impl Memory {
    pub fn find(&self, id: Id) -> Option<&Widget> {
        self.widgets.iter().find(|widget| widget.id == id)
    }

    fn top_layer(&self) -> u8 {
        top_layer(&self.widgets)
    }

    /// The widget that can be seen at this place.
    fn at(&self, place: Option<(i32, i32)>) -> Option<Widget> {
        let (x, y) = place?;
        let top = self.top_layer();
        let mut widgets = self.widgets.iter().rev();
        widgets
            .find(|widget| widget.layer == top && widget.seen().contains(x, y))
            .copied()
    }

    /// Ends typing and keeps what was typed.
    fn stop_typing(&mut self) {
        if let Some(editing) = self.editing.take() {
            self.focus = Some(editing.id);
        }
    }

    /// Moves the content of a list. Whether it went anywhere.
    fn scroll(&mut self, list: Id, by: i32) -> bool {
        let Some(list) = self.lists.iter_mut().find(|l| l.id == list) else {
            return false;
        };
        let to = list.offset.saturating_add(by).clamp(0, list.furthest());
        std::mem::replace(&mut list.offset, to) != to
    }

    /// Gives a widget the focus and scrolls to it. Whether that moved anything.
    fn focus_on(&mut self, widget: Widget) -> bool {
        self.focus = Some(widget.id);
        let siblings = || self.widgets.iter().filter(|w| w.list == widget.list);
        let is_first = siblings().next().is_some_and(|w| w.id == widget.id);
        let is_last = siblings().next_back().is_some_and(|w| w.id == widget.id);
        let Some(list) = self.lists.iter().find(|l| Some(l.id) == widget.list) else {
            return false;
        };
        let top = widget.rect.y - list.view.y + list.offset;
        let bottom = top + widget.rect.h;
        // What is above the first widget can only be read if the list goes there with it.
        let to = if list.complete && is_first && bottom <= list.view.h {
            0
        } else if list.complete && is_last && list.content - top <= list.view.h {
            list.furthest()
        } else {
            let lowest = bottom + MARGIN - list.view.h;
            // The top counts if there is no room for all of it.
            list.offset.max(lowest).min(top - MARGIN)
        };
        let (list, by) = (list.id, to - list.offset);
        self.scroll(list, by)
    }

    /// Where the focus goes from `from`.
    fn neighbour(&self, from: &Widget, way: Way) -> Option<Widget> {
        let candidates = self.reachable(from);
        let score = |to: &Widget| distance(from.rect, to.rect, way);
        let scored = candidates.filter_map(|to| Some((score(&to)?, to)));
        scored.min_by_key(|(score, _)| *score).map(|(_, to)| to)
    }

    /// What the focus may go to: what can be seen, and in its own list also what cannot.
    fn reachable(&self, from: &Widget) -> impl Iterator<Item = Widget> + use<'_> {
        let from = *from;
        let own = move |to: &Widget| to.list.is_some() && to.list == from.list;
        self.widgets
            .iter()
            .filter(move |to| to.layer == from.layer && to.id != from.id)
            .filter(move |to| own(to) || !to.seen().is_empty())
            .copied()
    }

    /// The one after `from` in the order in which they are called, or before it.
    fn following(&self, from: &Widget, forward: bool) -> Option<Widget> {
        let place = |id| self.widgets.iter().position(|w| w.id == id).unwrap_or(0);
        let (count, start) = (self.widgets.len(), place(from.id));
        self.reachable(from).min_by_key(|to| {
            let ahead = (place(to.id) + count - start) % count;
            if forward { ahead } else { count - ahead }
        })
    }
}

pub(crate) fn top_layer(widgets: &[Widget]) -> u8 {
    widgets.iter().map(|w| w.layer).max().unwrap_or(0)
}

/// How far `to` is from `from` for somebody who goes this way. None if it does not lie there. What
/// is straight ahead is nearer than what is off to a side.
fn distance(from: Rect, to: Rect, way: Way) -> Option<(i32, i32)> {
    let ahead = match way {
        Way::Up => from.y - to.bottom(),
        Way::Down => to.y - from.bottom(),
        Way::Left => from.x - to.right(),
        Way::Right => to.x - from.right(),
    };
    if ahead < 0 {
        return None;
    }
    // Along the other axis: how far apart they are, and their middles, doubled.
    let ([a, a_end], [b, b_end]) = match way {
        Way::Up | Way::Down => ([from.x, from.right()], [to.x, to.right()]),
        Way::Left | Way::Right => ([from.y, from.bottom()], [to.y, to.bottom()]),
    };
    let aside = (b - a_end).max(a - b_end).max(0);
    let middles = (a + a_end - b - b_end).abs();
    Some((ahead + 2 * aside, middles))
}

impl Ui {
    /// Goes through what the player did, up to the first thing that a widget has to act on.
    pub(crate) fn take_input(&mut self) {
        while let Some(&event) = self.queue.front() {
            // A drag goes on to the last place that is known. Everything else waits.
            let drags = matches!(event, UiEvent::Pointer { .. });
            if self.ended.is_some() || (self.fired.is_some() && !drags) {
                return;
            }
            // The field takes these when it is called.
            let is_text = matches!(event, UiEvent::Text(_) | UiEvent::Edit(_));
            let is_caret = matches!(event, UiEvent::Move(Way::Left | Way::Right));
            if is_text && self.memory.editing.is_some() || is_caret && self.is_typing() {
                return;
            }
            self.queue.pop_front();
            if self.handle(event) {
                return;
            }
        }
    }

    /// Whether letters come from a keyboard, so that the arrows belong to the caret.
    fn is_typing(&self) -> bool {
        let editing = self.memory.editing.as_ref();
        editing.is_some_and(|editing| editing.picker.is_none())
    }

    /// Whether the rest has to wait for the next frame.
    fn handle(&mut self, event: UiEvent) -> bool {
        let typing = self.is_typing();
        match event {
            UiEvent::Move(way) => {
                if typing {
                    self.memory.stop_typing();
                }
                self.go(way)
            }
            UiEvent::Next | UiEvent::Previous => {
                self.memory.stop_typing();
                let memory = &mut self.memory;
                let from = memory.focus.and_then(|id| memory.find(id));
                let to = from.and_then(|from| memory.following(from, event == UiEvent::Next));
                to.is_some_and(|to| memory.focus_on(to))
            }
            UiEvent::Confirm if typing => self.end_typing(true),
            UiEvent::Confirm => self.fire(Fired::Confirm),
            UiEvent::Alternate if typing => false,
            UiEvent::Alternate => self.fire(Fired::Alternate),
            UiEvent::Cancel => {
                if self.memory.editing.is_some() {
                    return self.end_typing(false);
                }
                self.cancelled = true;
                true
            }
            UiEvent::Pointer { x, y } => {
                // A cast limits what is out of range, and makes 0 of what is not a number.
                let scale = self.list.scale.max(1) as f32;
                let place = ((x / scale).floor() as i32, (y / scale).floor() as i32);
                self.pointer = Some(place);
                self.point_to(place, typing);
                false
            }
            UiEvent::PointerGone => {
                self.pointer = None;
                self.memory.held = None;
                false
            }
            UiEvent::Press(button) => self.press(button),
            UiEvent::Release(button) => {
                let held = self.memory.held.take();
                let hit = self.memory.at(self.pointer);
                match hit {
                    Some(hit) if held == Some((hit.id, button)) && hit.kind == Kind::Button => self
                        .fire(match button {
                            PointerButton::Primary => Fired::Confirm,
                            PointerButton::Secondary => Fired::Alternate,
                        }),
                    _ => false,
                }
            }
            UiEvent::Scroll(notches) => {
                let whole = self.scroll_rest + notches * NOTCH;
                // Not a number and infinities end here.
                let whole = if whole.is_finite() { whole } else { 0.0 };
                self.scroll_rest = whole.fract();
                let memory = &mut self.memory;
                let over =
                    |list: &&List| self.pointer.is_some_and(|(x, y)| list.view.contains(x, y));
                let list = memory.lists.iter().rev().find(over).map(|list| list.id);
                let of_focus = || memory.focus.and_then(|id| memory.find(id)?.list);
                let list = list.or_else(of_focus);
                list.is_some_and(|list| {
                    memory.scroll(list, (whole.trunc() as i32).saturating_neg())
                })
            }
            // Nobody is typing.
            UiEvent::Text(_) | UiEvent::Edit(_) => false,
        }
    }

    fn fire(&mut self, fired: Fired) -> bool {
        self.fired = Some(fired);
        true
    }

    fn go(&mut self, way: Way) -> bool {
        let memory = &mut self.memory;
        let Some(from) = memory.focus.and_then(|id| memory.find(id)).copied() else {
            return false;
        };
        match (from.kind, way) {
            (Kind::Slider { less: true, .. }, Way::Left) => return self.fire(Fired::Less),
            (Kind::Slider { more: true, .. }, Way::Right) => return self.fire(Fired::More),
            (Kind::Reader, Way::Up) if memory.scroll(from.id, -LINE) => return true,
            (Kind::Reader, Way::Down) if memory.scroll(from.id, LINE) => return true,
            _ => {}
        }
        let to = memory.neighbour(&from, way);
        to.is_some_and(|to| memory.focus_on(to))
    }

    /// The pointer gives the focus to what it moves over, so that only one thing is marked.
    fn point_to(&mut self, (x, y): (i32, i32), typing: bool) {
        let memory = &mut self.memory;
        if let Some((held, button)) = memory.held {
            let is_slider = |w: &Widget| matches!(w.kind, Kind::Slider { .. });
            if button == PointerButton::Primary && memory.find(held).is_some_and(is_slider) {
                self.fired = Some(Fired::At(x));
            }
        } else if !typing && let Some(hit) = memory.at(Some((x, y))) {
            memory.focus = Some(hit.id);
        }
    }

    fn press(&mut self, button: PointerButton) -> bool {
        let memory = &mut self.memory;
        let hit = memory.at(self.pointer);
        let editing = memory.editing.as_ref();
        // A click next to the field or the letters is a way to say that it is done.
        if editing.is_some_and(|e| hit.is_none_or(|hit| e.picker.is_none() && hit.id != e.id)) {
            memory.stop_typing();
        }
        let Some(hit) = hit else {
            return false;
        };
        memory.focus = Some(hit.id);
        memory.held = Some((hit.id, button));
        let takes_place = matches!(hit.kind, Kind::Slider { .. } | Kind::Field);
        match self.pointer {
            Some((x, _)) if takes_place && button == PointerButton::Primary => {
                self.fire(Fired::At(x))
            }
            _ => false,
        }
    }

    /// The next thing that happens to the text being typed, for its field to act on.
    pub(crate) fn next_edit(&mut self, letters_only: bool) -> Option<Edit> {
        let edit = match *self.queue.front()? {
            UiEvent::Text(c) => Edit::Insert(c),
            UiEvent::Edit(key) => Edit::Key(key),
            UiEvent::Move(Way::Left) if !letters_only => Edit::Back,
            UiEvent::Move(Way::Right) if !letters_only => Edit::Forward,
            _ => return None,
        };
        self.queue.pop_front();
        Some(edit)
    }

    /// Finds the focus for the next frame, after everything was drawn.
    pub(crate) fn settle_focus(&mut self) {
        let top = top_layer(&self.widgets);
        let memory = &mut self.memory;
        let known = self.widgets.iter().find(|w| Some(w.id) == memory.focus);
        let chosen = match known {
            Some(widget) if widget.layer == top => Some(widget),
            // Something has opened above it, which is to be read from its beginning. The same goes
            // for a new screen.
            Some(_) => None,
            None if memory.focus.is_none() => None,
            // It is gone: a line that was deleted, for example. What is next to it is next.
            None => {
                let middle = |r: Rect| (2 * r.x + r.w, 2 * r.y + r.h);
                let (x, y) = middle(memory.focus_rect);
                let visible = |w: &&Widget| w.layer == top && !w.seen().is_empty();
                self.widgets.iter().filter(visible).min_by_key(|w| {
                    let (to_x, to_y) = middle(w.rect);
                    (to_x - x).abs() + (to_y - y).abs()
                })
            }
        };
        let first = || {
            let mut widgets = self.widgets.iter();
            widgets.find(|w| w.layer == top && !w.seen().is_empty())
        };
        let chosen = chosen.or_else(first);
        memory.focus = chosen.map(|w| w.id);
        memory.focus_rect = chosen.map_or(memory.focus_rect, |w| w.rect);
    }
}

/// Something that happens to the text of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    Insert(char),
    Key(EditKey),
    Back,
    Forward,
}
