//! Which widget the player means.
//!
//! What was drawn in the last frame decides what the input of this one does: by then every widget
//! is known, so the focus can go to one that has not been called yet. A widget then asks whether
//! it was used. In each frame at most one is. What comes after that waits for the next frame,
//! because what was used may have changed the screen.

use crate::{
    EditKey, PointerButton, Rect, Ui, UiEvent, Way,
    field::{Editing, Ended},
    ui::Missed,
};

/// Virtual pixels per notch of the wheel.
const NOTCH: f32 = 24.0;
/// How far the content of a list moves at a time where it has nothing for the focus to go to.
const STEP: i32 = 24;
/// Kept visible around the widget that a list scrolls to, for the mark of the focus.
const MARGIN: i32 = 2;
/// This much of a widget is enough to tell what it is, if it is not half of it.
const ENOUGH: i32 = 24;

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
    /// A place for an item. It hears of a press at once, and of being dragged over.
    Slot,
    /// A list of which no widget can be seen at the moment, and so has the focus itself in order to
    /// be read. Where lists are in each other that is the innermost one that can be seen, as only
    /// from there all of them move.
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

    /// Whether enough of it can be seen for it to have the focus.
    fn is_shown(&self) -> bool {
        shows(self.rect, self.clip)
    }

    /// The innermost list that moves when the focus goes on from here.
    fn moves(&self) -> Option<Id> {
        if self.kind == Kind::Reader {
            Some(self.id)
        } else {
            self.list
        }
    }
}

/// Whether so much of a rectangle is inside of the other that somebody can tell what it is. Less of
/// a widget must not have the focus, as Confirm would use something that can hardly be seen.
fn shows(rect: Rect, clip: Rect) -> bool {
    let seen = rect.intersect(clip);
    let enough = |seen: i32, of: i32| 2 * seen >= of || seen >= ENOUGH;
    !seen.is_empty() && enough(seen.w, rect.w) && enough(seen.h, rect.h)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct List {
    pub id: Id,
    /// The list that this one is in.
    pub parent: Option<Id>,
    pub layer: u8,
    /// Where its content shows.
    pub view: Rect,
    /// What the content is cut off at, which is a little further out.
    pub window: Rect,
    /// What the list itself is cut off at.
    pub clip: Rect,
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

/// A list and those around it, from the inside.
fn chain(lists: &[List], from: Option<Id>) -> impl Iterator<Item = &List> {
    let find = |id: Id| lists.iter().find(|list| list.id == id);
    std::iter::successors(from.and_then(find), move |list| list.parent.and_then(find))
}

/// What a widget is cut off at by the lists that it is in, up to but without `common`.
fn clip_below(lists: &[List], widget: &Widget, common: Option<Id>) -> Rect {
    let inner = chain(lists, widget.list).take_while(|list| Some(list.id) != common);
    inner.fold(Rect::EVERYTHING, |clip, list| clip.intersect(list.window))
}

/// Whether a widget shows in the lists that it is in, up to but without `common`. What is around
/// that may have to move first.
fn shows_below(lists: &[List], widget: &Widget, common: Option<Id>) -> bool {
    shows(widget.rect, clip_below(lists, widget, common))
}

/// Whether nothing in this list can have the focus unless it moves, or one around it. `widgets` are
/// those in it.
pub(crate) fn needs_reader(widgets: &[Widget], list: &List) -> bool {
    list.furthest() > 0 && !widgets.iter().any(Widget::is_shown)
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
    /// A button of the pointer went down on a slot.
    Press(PointerButton),
    /// The pointer came over a slot while a button is down that went down on one.
    Over,
    /// That button came up again, wherever. It is said to the slot that it went down on.
    Release,
    Mark,
    Throw,
}

/// What a screen keeps from one frame to the next.
#[derive(Debug, Default)]
pub(crate) struct Memory {
    pub widgets: Vec<Widget>,
    pub lists: Vec<List>,
    pub focus: Option<Id>,
    /// Where that was and in which list, in case it goes away.
    pub focus_rect: Rect,
    focus_list: Option<Id>,
    /// What a button of the pointer went down on.
    pub held: Option<(Id, PointerButton)>,
    /// The slot that a drag came over last.
    over: Option<Id>,
    /// A button that went down next to all widgets, and where.
    missed: Option<(PointerButton, (i32, i32))>,
    /// What had the focus when a direction was last pressed, for its repeats.
    pressed_on: Option<Id>,
    pub editing: Option<Editing>,
    pub ended: Option<(Id, Ended)>,
    /// Something was used in the last frame, so the screen may have other widgets by now than
    /// those it had then. They are only known after a frame without input.
    pub used: bool,
    /// Which list a direction has just moved, and how far, without giving the focus to anything.
    stepped: Option<(Id, i32)>,
    /// Everything may be somewhere else: the screen has another size, or was under another one.
    pub moved: bool,
}

impl Memory {
    pub fn find(&self, id: Id) -> Option<&Widget> {
        self.widgets.iter().find(|widget| widget.id == id)
    }

    /// Keeps where the widget with the focus is.
    pub fn note_focus(&mut self) {
        if let Some(&widget) = self.focus.and_then(|id| self.find(id)) {
            self.focus_rect = widget.rect;
            self.focus_list = widget.moves();
        }
    }

    /// Another screen takes over. What was going on ends, and only what was typed stays.
    pub fn cover(&mut self) {
        self.held = None;
        self.missed = None;
        self.pressed_on = None;
        self.stop_typing();
        self.moved = true;
    }

    fn top_layer(&self) -> u8 {
        self.widgets.iter().map(|w| w.layer).max().unwrap_or(0)
    }

    /// The widget that can be seen at this place.
    fn at(&self, place: Option<(i32, i32)>) -> Option<Widget> {
        let (x, y) = place?;
        let top = self.top_layer();
        let mut hits = (self.widgets.iter().rev())
            .filter(|widget| widget.layer == top && widget.seen().contains(x, y));
        let reader = hits.clone().next();
        // A list has a part of a widget in it even while it has the focus itself.
        let hit = hits.find(|widget| widget.kind != Kind::Reader);
        hit.or(reader).copied()
    }

    /// Ends typing and keeps what was typed.
    fn stop_typing(&mut self) {
        if let Some(editing) = self.editing.take() {
            self.focus = Some(editing.id);
            // The letters are still among the widgets, and are gone in the next frame.
            self.used |= editing.picker.is_some();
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

    /// Whether a widget is in a list, or in one that is in it.
    fn is_in(&self, widget: &Widget, list: Id) -> bool {
        chain(&self.lists, widget.list).any(|l| l.id == list)
    }

    /// How far a list has to move for a widget in it to be seen, which is at `rect`, and which list
    /// is around that one.
    fn scroll_for(&self, widget: Id, rect: Rect, list: Id) -> Option<(i32, Option<Id>)> {
        let list = self.lists.iter().find(|l| l.id == list)?;
        // A list comes after what is in it, but is not something of its own to go to.
        let counts = |w: &&Widget| w.kind != Kind::Reader || w.id == widget;
        let inside = || (self.widgets.iter().filter(counts)).filter(|w| self.is_in(w, list.id));
        let is_first = inside().next().is_some_and(|w| w.id == widget);
        let is_last = inside().next_back().is_some_and(|w| w.id == widget);
        let top = rect.y - list.view.y + list.offset;
        let bottom = top + rect.h;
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
        Some((to.clamp(0, list.furthest()) - list.offset, list.parent))
    }

    /// Gives a widget the focus and scrolls to it. Whether that moved anything.
    fn focus_on(&mut self, widget: Widget) -> bool {
        self.focus = Some(widget.id);
        let mut moved = false;
        let mut rect = widget.rect;
        let mut next = widget.list;
        while let Some(list) = next {
            let Some((by, around)) = self.scroll_for(widget.id, rect, list) else {
                break;
            };
            moved |= self.scroll(list, by);
            rect = rect.moved(-by);
            next = around;
        }
        moved
    }

    /// Whether nothing is passed over unseen on the way to a widget.
    fn is_near(&self, widget: Widget) -> bool {
        let mut rect = widget.rect;
        chain(&self.lists, widget.list).all(|list| {
            let by = self.scroll_for(widget.id, rect, list.id);
            let by = by.map_or(0, |(by, _)| by);
            rect = rect.moved(-by);
            by.abs() <= list.view.h
        })
    }

    /// What a step has brought into view in a list: the first there is, or it would be passed over.
    /// What is on its way out does not count, as it would hold up whoever goes on.
    fn brought_by(&self, list: Id, step: i32) -> Option<Widget> {
        let list = self.lists.iter().find(|l| l.id == list)?;
        let top = self.top_layer();
        let is_coming = |widget: &&Widget| {
            let mut rect = widget.rect;
            let mut inner =
                chain(&self.lists, widget.list).take_while(|inner| Some(inner.id) != list.parent);
            inner.all(|inner| {
                let by = self.scroll_for(widget.id, rect, inner.id);
                let by = by.map_or(0, |(by, _)| by);
                rect = rect.moved(-by);
                by.signum() * step.signum() >= 0
            })
        };
        let inside = self.widgets.iter().filter(|w| w.layer == top);
        inside
            .filter(|w| self.is_in(w, list.id) && shows_below(&self.lists, w, list.parent))
            .filter(|w| !self.has_shown(w, chain(&self.lists, w.list).next().map(|l| l.id)))
            .filter(is_coming)
            .min_by_key(|w| if step > 0 { w.rect.y } else { -w.rect.bottom() })
            .copied()
    }

    /// Whether this is a list with a widget in it that shows up to `common`. Then the focus goes to
    /// that one instead.
    fn has_shown(&self, list: &Widget, common: Option<Id>) -> bool {
        let is_widget = |w: &&Widget| w.kind != Kind::Reader && self.is_in(w, list.id);
        let mut inside = self.widgets.iter().filter(is_widget);
        list.kind == Kind::Reader && inside.any(|w| shows_below(&self.lists, w, common))
    }

    /// The innermost list that moves when the focus goes on from `from` and that `to` is in.
    fn common(&self, from: &Widget, to: &Widget) -> Option<Id> {
        let mut own = chain(&self.lists, from.moves());
        own.find(|list| self.is_in(to, list.id)).map(|list| list.id)
    }

    /// The widgets that the focus can go to from `from`: those that show, and those that would if
    /// a list moved that `from` is in as well.
    fn reachable(&self, from: Widget) -> impl Iterator<Item = Widget> + use<'_> {
        let shows = move |to: &Widget| match self.common(&from, to) {
            Some(common) => {
                let common = Some(common);
                shows_below(&self.lists, to, common) && !self.has_shown(to, common)
            }
            None => to.is_shown(),
        };
        self.widgets
            .iter()
            .filter(move |to| to.layer == from.layer && to.id != from.id && shows(to))
            .copied()
    }

    fn nearest(
        &self,
        from: &Widget,
        way: Way,
        candidates: impl Iterator<Item = Widget>,
    ) -> Option<Widget> {
        let scored = candidates.filter_map(|to| {
            let distance = if from.kind == Kind::Reader && self.is_in(&to, from.id) {
                // Its edge may show already, at the end of the list to which it is on the way.
                distance(middle(from.seen()), middle(to.rect), way)
            } else {
                // What sticks out of a list, unseen, may lie beside or behind the other one.
                let common = self.common(from, &to);
                let seen = |w: &Widget| w.rect.intersect(clip_below(&self.lists, w, common));
                distance(seen(from), seen(&to), way)
            };
            Some((distance?, to))
        });
        scored.min_by_key(|(score, _)| *score).map(|(_, to)| to)
    }

    /// Goes from a widget to the one on that side. Lists first go to their end, a step at a time
    /// where nothing is near, so that everything in them can be seen. Whether anything moved.
    fn go(&mut self, from: Widget, way: Way) -> bool {
        let step = match way {
            Way::Up => -STEP,
            Way::Down => STEP,
            Way::Left | Way::Right => {
                let shown = self.reachable(from).filter(Widget::is_shown);
                let hidden = self.reachable(from).filter(|to| self.is_near(*to));
                let to = self.nearest(&from, way, shown);
                let to = to.or_else(|| self.nearest(&from, way, hidden));
                return to.is_some_and(|to| self.focus_on(to));
            }
        };
        let mut next = from.moves();
        while let Some(list) = next {
            let inside = self.reachable(from).filter(|to| self.is_in(to, list));
            if let Some(to) = self.nearest(&from, way, inside)
                && self.is_near(to)
            {
                return self.focus_on(to);
            }
            if self.scroll(list, step) {
                self.stepped = Some((list, step));
                if from.kind == Kind::Reader && list == from.id {
                    // What is read should not lie half outside of the list around it.
                    self.focus_on(from);
                }
                return true;
            }
            next = chain(&self.lists, Some(list)).nth(1).map(|list| list.id);
        }
        let to = self.nearest(&from, way, self.reachable(from));
        to.is_some_and(|to| self.focus_on(to))
    }

    /// Where a widget comes in the order in which they are called.
    fn place_of(&self, widget: &Widget) -> usize {
        let place = self.widgets.iter().position(|w| w.id == widget.id);
        place.unwrap_or(0)
    }

    /// Goes to the widget that is called after `from`, or before it, and from the last to the
    /// first. Whether anything moved.
    fn go_on(&mut self, from: Widget, forward: bool) -> bool {
        let start = self.place_of(&from);
        let mut next = from.moves();
        while let Some(list) = next {
            let is_ahead = |to: &Widget| {
                if from.kind == Kind::Reader && self.is_in(to, from.id) {
                    // It is called after everything in it, but nothing of that shows now.
                    (middle(to.rect).y > middle(from.seen()).y) == forward
                } else {
                    (self.place_of(to) > start) == forward
                }
            };
            let to = {
                let inside = self.reachable(from).filter(|to| self.is_in(to, list));
                let mut ahead = inside.filter(is_ahead);
                if forward { ahead.next() } else { ahead.last() }
            };
            if let Some(to) = to {
                return self.focus_on(to);
            }
            // There may be more than what is known.
            let step = if forward { STEP } else { -STEP };
            let around = chain(&self.lists, Some(list)).nth(1).map(|list| list.id);
            let is_complete = chain(&self.lists, Some(list)).any(|l| l.id == list && l.complete);
            if !is_complete && self.scroll(list, step) {
                self.stepped = Some((list, step));
                return true;
            }
            next = around;
        }
        let count = self.widgets.len();
        let to = self.reachable(from).min_by_key(|to| {
            let ahead = (self.place_of(to) + count - start) % count;
            if forward { ahead } else { count - ahead }
        });
        to.is_some_and(|to| self.focus_on(to))
    }

    /// Finds the focus for the next frame, after everything was drawn. It is always on something
    /// that can be seen.
    pub fn settle_focus(&mut self) {
        let top = self.top_layer();
        let known = self.focus.and_then(|id| self.find(id)).copied();
        let can_stay = known.filter(|w| w.layer == top);
        let mut chosen = can_stay.filter(Widget::is_shown);
        if let Some(widget) = can_stay
            && chosen.is_none()
            && self.moved
            && self.focus_on(widget)
        {
            // It comes back into view in the next frame.
            self.used = true;
            chosen = Some(widget);
        }
        if let Some((list, step)) = self.stepped.take()
            && chosen.is_none()
            && let Some(widget) = self.brought_by(list, step)
        {
            // Often only its edge has come into view.
            let moved = self.focus_on(widget);
            self.used |= moved;
            chosen = Some(widget).filter(|w| moved || w.is_shown());
        }
        let shown = |w: &&Widget| w.layer == top && w.is_shown();
        // It is gone or out of sight: a line that was deleted, for example. What is next to it is
        // next, in the same list if possible. If something has opened above it, or if the screen
        // is new, that is read from its beginning.
        if chosen.is_none() && self.focus.is_some() && known.is_none_or(|w| w.layer == top) {
            let rect = known.map_or(self.focus_rect, |w| w.rect);
            let list = known.map_or(self.focus_list, |w| w.moves());
            let middle = |r: Rect| (2 * r.x + r.w, 2 * r.y + r.h);
            let (x, y) = middle(rect);
            let away = |w: &&Widget| {
                let (to_x, to_y) = middle(w.rect);
                (to_x - x).abs() + (to_y - y).abs()
            };
            let near = |list: Option<Id>| {
                let inside =
                    |w: &&Widget| list.is_none_or(|list| w.id == list || self.is_in(w, list));
                let widgets = self.widgets.iter().filter(shown).filter(inside);
                widgets.min_by_key(away).copied()
            };
            let mut lists = chain(&self.lists, list).map(|list| Some(list.id));
            chosen = lists.find_map(near).or_else(|| near(None));
        }
        let chosen = chosen.or_else(|| self.widgets.iter().find(shown).copied());
        self.focus = chosen.map(|w| w.id);
        self.note_focus();
        // Nobody types where it cannot be seen.
        let typing = self.editing.as_ref().filter(|e| e.picker.is_none());
        if typing.is_some_and(|editing| self.focus != Some(editing.id)) {
            self.editing = None;
        }
    }
}

/// The line across a rectangle at half its height.
fn middle(rect: Rect) -> Rect {
    Rect::new(rect.x, rect.y + rect.h / 2, rect.w, 0)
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
        // What the last frame knew may be wrong by now.
        let quiet = std::mem::take(&mut self.memory.used) || self.memory.moved;
        while let Some(&event) = self.queue.front() {
            // A slider follows the pointer in every frame. Everything else waits.
            let drags = matches!(event, UiEvent::Pointer { .. }) && self.held_slider().is_some();
            if self.memory.ended.is_some() || ((quiet || self.fired.is_some()) && !drags) {
                return;
            }
            // The field takes these when it is called.
            let is_text = matches!(event, UiEvent::Text(_) | UiEvent::Edit(_));
            let is_caret = matches!(
                event,
                UiEvent::Move(Way::Left | Way::Right) | UiEvent::Repeat(Way::Left | Way::Right)
            );
            if is_text && self.memory.editing.is_some() || is_caret && self.is_typing() {
                return;
            }
            self.queue.pop_front();
            if self.handle(event) || self.memory.used {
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
                self.by_pointer = false;
                if typing {
                    self.memory.stop_typing();
                }
                self.memory.pressed_on = self.memory.focus;
                self.go(way, false)
            }
            UiEvent::Repeat(way) => {
                if typing {
                    self.memory.stop_typing();
                }
                self.go(way, true)
            }
            UiEvent::Next | UiEvent::Previous => {
                self.by_pointer = false;
                self.memory.stop_typing();
                let memory = &mut self.memory;
                let from = memory.focus.and_then(|id| memory.find(id)).copied();
                from.is_some_and(|from| memory.go_on(from, event == UiEvent::Next))
            }
            UiEvent::Confirm if typing => self.end_typing(true),
            UiEvent::Confirm => {
                self.by_pointer = false;
                self.fire(self.memory.focus, Fired::Confirm)
            }
            UiEvent::Alternate if typing => false,
            UiEvent::Alternate => {
                self.by_pointer = false;
                self.fire(self.memory.focus, Fired::Alternate)
            }
            UiEvent::Shift(held) => {
                self.shift = held;
                false
            }
            UiEvent::Mark => self.fire_on_slot(Fired::Mark),
            UiEvent::Throw => self.fire_on_slot(Fired::Throw),
            UiEvent::Cancel => {
                if self.memory.editing.is_some() {
                    return self.end_typing(false);
                }
                self.cancelled = true;
                true
            }
            UiEvent::Pointer { x, y } => {
                self.pointer = Some((x, y));
                self.by_pointer = true;
                if let Some(place) = self.pointed() {
                    if self.drag_over(place) {
                        return true;
                    }
                    self.point_to(place, typing);
                }
                false
            }
            UiEvent::PointerGone => {
                self.pointer = None;
                self.memory.held = None;
                self.memory.missed = None;
                false
            }
            UiEvent::Press(button) => self.press(button),
            UiEvent::Release(button) => {
                if let Some((id, down)) = self.held_slot() {
                    if down != button {
                        return false;
                    }
                    self.memory.held = None;
                    return self.fire(Some(id), Fired::Release);
                }
                let held = self.memory.held.take();
                let hit = self.memory.at(self.pointed());
                let missed = self.memory.missed.take();
                if let (None, None, Some((down, from)), Some(to)) =
                    (held, hit, missed, self.pointed())
                    && down == button
                {
                    self.outside = Some(Missed { button, from, to });
                    return true;
                }
                match hit {
                    Some(hit) if held == Some((hit.id, button)) && hit.kind == Kind::Button => {
                        let fired = match button {
                            PointerButton::Primary => Fired::Confirm,
                            PointerButton::Secondary => Fired::Alternate,
                        };
                        self.fire(Some(hit.id), fired)
                    }
                    _ => false,
                }
            }
            UiEvent::Scroll(notches) => {
                let whole = self.scroll_rest + notches * NOTCH;
                // Not a number and infinities end here.
                let whole = if whole.is_finite() { whole } else { 0.0 };
                self.scroll_rest = whole.fract();
                let by = -(whole.trunc() as i32).max(-i32::MAX);
                let pointed = self.pointed();
                let memory = &mut self.memory;
                let top = memory.top_layer();
                let over = |list: &&List| {
                    let seen = list.view.intersect(list.clip);
                    let is_over = pointed.is_some_and(|(x, y)| seen.contains(x, y));
                    is_over && list.layer == top
                };
                let of_focus = || memory.focus.and_then(|id| memory.find(id)?.moves());
                // A list comes before the one that it is in.
                let list = memory.lists.iter().find(over).map(|list| list.id);
                let mut next = list.or_else(of_focus);
                while let Some(list) = next {
                    if memory.scroll(list, by) {
                        return true;
                    }
                    next = chain(&memory.lists, Some(list)).nth(1).map(|l| l.id);
                }
                false
            }
            // Nobody is typing.
            UiEvent::Text(_) | UiEvent::Edit(_) => false,
        }
    }

    /// Where the pointer is, in virtual pixels of the size that there is now.
    pub(crate) fn pointed(&self) -> Option<(i32, i32)> {
        let (x, y) = self.pointer?;
        let scale = self.list.scale.max(1) as f32;
        // A cast limits what is out of range, and makes 0 of what is not a number.
        Some(((x / scale).floor() as i32, (y / scale).floor() as i32))
    }

    fn fire(&mut self, widget: Option<Id>, fired: Fired) -> bool {
        self.fired = widget.map(|widget| (widget, fired));
        self.fired.is_some()
    }

    fn go(&mut self, way: Way, repeated: bool) -> bool {
        let memory = &mut self.memory;
        let Some(from) = memory.focus.and_then(|id| memory.find(id)).copied() else {
            return false;
        };
        if let (Kind::Slider { less, more }, Way::Left | Way::Right) = (from.kind, way) {
            let (has_room, fired) = match way {
                Way::Left => (less, Fired::Less),
                _ => (more, Fired::More),
            };
            // Whoever holds the direction means the widget that they began on, and not one that
            // the focus came to since, nor what is beyond the end of the slider.
            if repeated && !(has_room && memory.pressed_on == Some(from.id)) {
                return false;
            }
            if has_room {
                return self.fire(Some(from.id), fired);
            }
        }
        memory.go(from, way)
    }

    /// The slider that the pointer drags.
    fn held_slider(&self) -> Option<Id> {
        let (id, button) = self.memory.held?;
        let widget = self.memory.find(id)?;
        let is_slider = matches!(widget.kind, Kind::Slider { .. });
        (is_slider && button == PointerButton::Primary).then_some(id)
    }

    /// The pointer gives the focus to what it moves over, so that only one thing is marked.
    fn point_to(&mut self, (x, y): (i32, i32), typing: bool) {
        if let Some(slider) = self.held_slider() {
            self.memory.focus = Some(slider);
            self.fire(Some(slider), Fired::At(x));
        } else if self.memory.held.is_none()
            && !typing
            && let Some(hit) = self.memory.at(Some((x, y)))
            && hit.is_shown()
        {
            self.memory.focus = Some(hit.id);
        }
    }

    /// The slot that a button went down on and is still down on.
    fn held_slot(&self) -> Option<(Id, PointerButton)> {
        let held = self.memory.held?;
        let widget = self.memory.find(held.0)?;
        (widget.kind == Kind::Slot).then_some(held)
    }

    /// Tells a slot that a drag has come over it. Whether it did.
    fn drag_over(&mut self, place: (i32, i32)) -> bool {
        if self.held_slot().is_none() {
            return false;
        }
        let Some(hit) = self.memory.at(Some(place)) else {
            return false;
        };
        if hit.kind != Kind::Slot || !hit.is_shown() || self.memory.over == Some(hit.id) {
            return false;
        }
        self.memory.over = Some(hit.id);
        self.memory.focus = Some(hit.id);
        self.fire(Some(hit.id), Fired::Over)
    }

    fn fire_on_slot(&mut self, fired: Fired) -> bool {
        self.by_pointer = false;
        let focus = self.memory.focus.and_then(|id| self.memory.find(id));
        let slot = focus.filter(|widget| widget.kind == Kind::Slot);
        let slot = slot.map(|widget| widget.id);
        slot.is_some() && self.fire(slot, fired)
    }

    fn press(&mut self, button: PointerButton) -> bool {
        if self.held_slot().is_some() {
            return false;
        }
        let pointed = self.pointed();
        let memory = &mut self.memory;
        let hit = memory.at(pointed);
        let editing = memory.editing.as_ref();
        // A click next to the field or the letters is a way to say that it is done.
        if editing.is_some_and(|e| hit.is_none_or(|hit| e.picker.is_none() && hit.id != e.id)) {
            memory.stop_typing();
        }
        let Some(hit) = hit else {
            memory.missed = pointed.map(|place| (button, place));
            return false;
        };
        if !hit.is_shown() {
            // Too little of it shows, at the edge of a list, so the rest is shown first.
            memory.focus_on(hit);
            return true;
        }
        memory.focus = Some(hit.id);
        memory.held = Some((hit.id, button));
        if hit.kind == Kind::Slot {
            memory.over = Some(hit.id);
            return self.fire(Some(hit.id), Fired::Press(button));
        }
        let takes_place = matches!(hit.kind, Kind::Slider { .. } | Kind::Field);
        match pointed {
            Some((x, _)) if takes_place && button == PointerButton::Primary => {
                self.fire(Some(hit.id), Fired::At(x))
            }
            _ => false,
        }
    }

    /// The next thing that happens to the text being typed, for its field to act on.
    pub(crate) fn next_edit(&mut self, letters_only: bool) -> Option<Edit> {
        let edit = match *self.queue.front()? {
            UiEvent::Text(c) => Edit::Insert(c),
            UiEvent::Edit(key) => Edit::Key(key),
            UiEvent::Move(way) | UiEvent::Repeat(way) if !letters_only => match way {
                Way::Left => Edit::Back,
                Way::Right => Edit::Forward,
                Way::Up | Way::Down => return None,
            },
            _ => return None,
        };
        self.queue.pop_front();
        Some(edit)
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
