//! The widgets, all but the text field.

use std::ops::RangeInclusive;

use crate::{
    PointerButton, Rect, Response, Sheet, Text, TextStyle, Tone, Ui, art,
    draw::WHITE,
    focus::{Fired, Id, Kind},
    text::key,
    ui::{Align, CONTROL, LINE},
};

/// Between the edge of a button and its text.
const TEXT_EDGE: i32 = 6;
/// The side of an item slot, and of the picture in it.
const SLOT: i32 = 20;
const ICON: i32 = 16;

/// A part of the icon texture, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Icon {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

/// What the player did with an item slot of a container screen. See [`Ui::item_slot`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// A button of the pointer went down on it.
    Press(PointerButton),
    /// The pointer came over it with a button still down that went down on a slot.
    DragOver,
    /// The button that went down on it came up again, wherever.
    Release,
    /// The same as a click, without the pointer.
    Confirm,
    /// The same as a click with the other button.
    Alternate,
    /// [`UiEvent::Mark`](crate::UiEvent::Mark)
    Mark,
    /// [`UiEvent::Throw`](crate::UiEvent::Throw)
    Throw,
}

/// How an item slot is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlotResponse {
    /// At most one slot of a screen has one in a frame.
    pub gesture: Option<Gesture>,
    /// It has the focus, which the pointer takes along.
    pub focused: bool,
}

/// What an item slot shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    pub icon: Option<Icon>,
    /// Written into the corner if it is more than one.
    pub count: u32,
    /// Marked as the one that is in use, which is something else than the focus.
    pub selected: bool,
    /// How much of a tool is used up, in parts of 255, which a bar shows. 0 for one that is as
    /// new, and for what does not wear.
    pub wear: u8,
}

impl Ui {
    /// Text, over as many lines as it takes. In a row, one line is as high as a button.
    pub fn label<'a>(&mut self, text: impl Into<Text<'a>>) {
        self.label_with(TextStyle::default(), text);
    }

    pub fn label_with<'a>(&mut self, style: TextStyle, text: impl Into<Text<'a>>) {
        self.with_words(text.into(), |ui, words| ui.lines(style, words));
    }

    fn lines(&mut self, style: TextStyle, words: &str) {
        let size = style.size.clamp(1, 4);
        let place = self.take(0);
        let (mut rest, mut lines) = (words, 0);
        while self.next_line(&mut rest, place.w / size).is_some() {
            lines += 1;
        }
        let height = LINE * size * lines.max(1);
        // Next to a button, the middle of a line belongs next to the middle of that.
        let whole = if self.is_in_row() {
            height.max(CONTROL)
        } else {
            height
        };
        self.grow(whole);
        let mut rest = words;
        let mut line = Rect {
            y: place.y + (whole - height) / 2,
            h: LINE * size,
            ..place
        };
        while let Some(words) = self.next_line(&mut rest, place.w / size) {
            self.draw_line(words, line, style);
            line.y += line.h;
        }
    }

    /// Whether it was used.
    pub fn button<'a>(&mut self, text: impl Into<Text<'a>>) -> bool {
        let text = text.into();
        let id = self.id_of(text);
        self.button_as(id, text)
    }

    pub(crate) fn button_as(&mut self, id: Id, text: Text<'_>) -> bool {
        let rect = self.take(CONTROL);
        let response = self.register(id, rect, Kind::Button);
        self.button_face(rect, response);
        // It goes down with the face.
        let words = rect.grown(-TEXT_EDGE).moved(response.held.into());
        let style = TextStyle {
            align: Align::Center,
            ..TextStyle::default()
        };
        self.with_words(text, |ui, text| {
            ui.draw_line(text, middle(words), style);
        });
        response.clicked
    }

    fn button_face(&mut self, rect: Rect, response: Response) {
        let face = if !self.enabled {
            art::BUTTON_DISABLED
        } else if response.held {
            art::BUTTON_HELD
        } else if response.focused {
            art::BUTTON_FOCUSED
        } else {
            art::BUTTON
        };
        self.slice(rect, face);
    }

    /// Something that is on or off. Whether the player has just changed it.
    pub fn toggle<'a>(&mut self, text: impl Into<Text<'a>>, on: &mut bool) -> bool {
        let text = text.into();
        let rect = self.take(CONTROL);
        let id = self.id_of(text);
        let response = self.register(id, rect, Kind::Button);
        *on ^= response.clicked;
        self.button_face(rect, response);
        let picture = if *on { art::SWITCH_ON } else { art::SWITCH_OFF };
        let (w, h) = (i32::from(picture.w), i32::from(picture.h));
        let switch = Rect::new(rect.right() - w - 4, rect.y + (rect.h - h) / 2, w, h);
        // Pale while it cannot be used.
        let colour = if self.enabled { WHITE } else { FADED };
        self.list.slice(switch, picture, colour, self.clip);
        let words = Rect {
            x: rect.x + TEXT_EDGE,
            w: switch.x - rect.x - 2 * TEXT_EDGE,
            ..rect
        };
        self.with_words(text, |ui, text| {
            ui.draw_line(text, words, TextStyle::default());
        });
        response.clicked
    }

    /// A whole number in a range, changed by `step` at a time. The text of `name` gets it as `{0}`.
    /// Whether the player has just changed it. Nothing else changes it: a value outside of the
    /// range stays until then.
    ///
    /// Left and right change it, and go on to what is beside it only when they are pressed anew at
    /// the end of the range.
    pub fn slider(
        &mut self,
        name: &str,
        value: &mut i32,
        range: RangeInclusive<i32>,
        step: i32,
    ) -> bool {
        let (min, max) = (*range.start(), (*range.end()).max(*range.start()));
        let step = step.max(1);
        let before = *value;
        let rect = self.take(CONTROL);
        let id = self.id_of(key(name));
        let kind = |value: i32| Kind::Slider {
            less: value > min,
            more: value < max,
        };
        let response = self.register(id, rect, kind(before));

        let knob = art::KNOB;
        let (w, h) = (i32::from(knob.w), i32::from(knob.h));
        // Where its left edge can go.
        let from = rect.x + 2;
        let room = i64::from((rect.w - 4 - w).max(1));
        let span = i64::from(max) - i64::from(min);
        let changed = match self.fired_on(id) {
            Some(Fired::Less) => Some(before.saturating_sub(step)),
            Some(Fired::More) => Some(before.saturating_add(step)),
            Some(Fired::At(x)) => {
                let at = i64::from(x - from - w / 2).clamp(0, room);
                Some(if at == room {
                    // Also where the steps do not end there.
                    max
                } else {
                    let step = i64::from(step);
                    // To the nearest step.
                    let steps = (2 * at * span + room * step) / (2 * room * step);
                    (i64::from(min) + steps * step).min(max.into()) as i32
                })
            }
            _ => None,
        };
        if let Some(changed) = changed {
            *value = changed.clamp(min, max);
            // The next frame goes by this, and may get more to do than one thing.
            if let Some(widget) = self.widgets.last_mut() {
                widget.kind = kind(*value);
            }
        }

        self.slice(rect, art::INSET);
        let share = i64::from((*value).clamp(min, max)) - i64::from(min);
        let at = (room * share / span.max(1)) as i32;
        // Filled up to the handle, which is thin, so that the text over it can be read.
        let filled = Rect::new(from, rect.y + 2, at, h);
        let fill = if response.focused {
            FILLED_FOCUSED
        } else {
            FILLED
        };
        self.list.fill(filled, fill, self.clip);
        let knob = if response.focused {
            art::KNOB_FOCUSED
        } else {
            knob
        };
        let colour = if self.enabled { WHITE } else { FADED };
        let place = Rect::new(from + at, rect.y + 2, w, h);
        self.list.slice(place, knob, colour, self.clip);
        let style = TextStyle {
            align: Align::Center,
            shadow: true,
            ..TextStyle::default()
        };
        self.with_words(key(name).with(&[(*value).into()]), |ui, text| {
            ui.draw_line(text, middle(rect.grown(-TEXT_EDGE)), style);
        });
        *value != before
    }

    /// A button with anything in it that is not a widget itself, one below the other, such as a
    /// line of a list with a name and a date. `name` tells it from others and is not shown.
    pub fn card<R>(
        &mut self,
        name: &str,
        height: i32,
        selected: bool,
        contents: impl FnOnce(&mut Self) -> R,
    ) -> Response {
        let rect = self.take(height);
        let id = self.id(&name);
        let response = self.register(id, rect, Kind::Button);
        if selected {
            self.slice(rect, art::SLOT_SELECTED);
        } else {
            self.button_face(rect, response);
        }
        self.inside(rect.grown(-4), contents);
        response
    }

    /// A place for an item. `number` tells it from the others next to it.
    pub fn slot(&mut self, number: usize, slot: &Slot) -> Response {
        let (id, rect) = self.slot_place(number);
        let response = self.register(id, rect, Kind::Button);
        self.draw_slot(rect, slot, response.focused, false);
        response
    }

    /// A place for an item in a screen where items are moved about: it hears of a button as it
    /// goes down, of being dragged over, and of the other gestures of [`Gesture`]. A `marked` one
    /// is tinted, as one that a stack is about to be dealt out to.
    pub fn item_slot(&mut self, number: usize, slot: &Slot, marked: bool) -> SlotResponse {
        let (id, rect) = self.slot_place(number);
        let response = self.register(id, rect, Kind::Slot);
        self.draw_slot(rect, slot, response.focused, marked);
        let gesture = self.fired_on(id).and_then(|fired| match fired {
            Fired::Press(button) => Some(Gesture::Press(button)),
            Fired::Over => Some(Gesture::DragOver),
            Fired::Release => Some(Gesture::Release),
            Fired::Confirm => Some(Gesture::Confirm),
            Fired::Alternate => Some(Gesture::Alternate),
            Fired::Mark => Some(Gesture::Mark),
            Fired::Throw => Some(Gesture::Throw),
            Fired::Less | Fired::More | Fired::At(_) => None,
        });
        SlotResponse {
            gesture,
            focused: response.focused,
        }
    }

    fn slot_place(&mut self, number: usize) -> (Id, Rect) {
        let place = self.take(SLOT);
        let rect = Rect { w: SLOT, ..place };
        (self.id(&number), rect)
    }

    fn draw_slot(&mut self, rect: Rect, slot: &Slot, focused: bool, marked: bool) {
        let face = if slot.selected {
            art::SLOT_SELECTED
        } else {
            art::SLOT
        };
        self.slice(rect, face);
        let inside = rect.grown((ICON - SLOT) / 2);
        if marked {
            self.list.fill(inside, MARKED, self.clip);
        }
        if focused {
            self.list.fill(inside, GLOW, self.clip);
        }
        self.draw_stack(rect, slot);
    }

    /// The picture and the number of what is in a slot at `rect`.
    pub(crate) fn draw_stack(&mut self, rect: Rect, slot: &Slot) {
        let inside = rect.grown((ICON - SLOT) / 2);
        if let Some(Icon { x, y, w, h }) = slot.icon {
            let colour = if self.enabled { WHITE } else { FADED };
            self.list
                .push(inside, Sheet::Icons, [x, y, w, h], colour, self.clip);
        }
        if slot.count > 1 {
            let mut digits = [0; 10];
            let count = digits_of(slot.count, &mut digits);
            let x = rect.right() - 2 - self.text_width(count);
            // Its feet stand on the edge of the picture.
            let y = rect.bottom() - LINE;
            // A line around it, because a picture can have any colour.
            for (dx, dy) in (0..9).map(|i| (i % 3 - 1, i / 3 - 1)) {
                if (dx, dy) != (0, 0) {
                    self.draw_text(count, x + dx, y + dy, 1, OUTLINE, false);
                }
            }
            self.draw_text(count, x, y, 1, Tone::Normal.colour(self.enabled), false);
        }
        if slot.wear > 0 {
            self.draw_wear(rect, slot.wear);
        }
    }

    /// What is left of a worn tool: a bar along the foot of its slot that gets shorter, and turns
    /// from green over amber to red.
    fn draw_wear(&mut self, rect: Rect, wear: u8) {
        let left = (WEAR * (255 - i32::from(wear)) / 255).max(1);
        let colour = match wear {
            ..128 => WEAR_GOOD,
            128..192 => WEAR_LOW,
            192.. => WEAR_LAST,
        };
        let back = Rect::new(rect.x + 2, rect.bottom() - 6, WEAR + 2, 4);
        self.list.fill(back, WEAR_EDGE, self.clip);
        let bar = Rect::new(back.x + 1, back.y + 1, left, 2);
        self.list.fill(bar, colour, self.clip);
    }

    /// A thin line across, to keep things apart.
    pub fn divider(&mut self) {
        let rect = self.take(1);
        let [r, g, b, _] = Tone::Dim.colour(true);
        self.list.fill(rect, [r, g, b, 0x50], self.clip);
    }
}

/// The part of a slider before its handle.
const FILLED: [u8; 4] = [0x4C, 0x41, 0x55, 0xFF];
const FILLED_FOCUSED: [u8; 4] = [0x7A, 0x4C, 0x42, 0xFF];
/// Around the number of a slot.
const OUTLINE: [u8; 4] = [0x17, 0x10, 0x1C, 0xFF];
/// How long the bar of an unworn tool would be.
const WEAR: i32 = 14;
const WEAR_EDGE: [u8; 4] = [0x17, 0x10, 0x1C, 0xFF];
const WEAR_GOOD: [u8; 4] = [0x8F, 0xC2, 0x5A, 0xFF];
const WEAR_LOW: [u8; 4] = [0xF2, 0xB5, 0x30, 0xFF];
const WEAR_LAST: [u8; 4] = [0xE0, 0x4A, 0x55, 0xFF];
/// What a picture is multiplied with where it cannot be used.
const FADED: [u8; 4] = [0xC0, 0xB8, 0xC4, 0x80];
/// Behind the picture in the slot with the focus.
const GLOW: [u8; 4] = [0xFF, 0xC4, 0x62, 0x38];
/// Behind the picture in a marked slot.
const MARKED: [u8; 4] = [0x8A, 0xD8, 0x9C, 0x60];

/// A line of the usual height in the middle of `rect`, as wide as that.
fn middle(rect: Rect) -> Rect {
    Rect {
        y: rect.y + (rect.h - LINE) / 2,
        h: LINE,
        ..rect
    }
}

/// Writes a number without allocating.
fn digits_of(mut number: u32, room: &mut [u8; 10]) -> &str {
    let mut at = room.len();
    loop {
        at -= 1;
        room[at] = b'0' + (number % 10) as u8;
        number /= 10;
        if number == 0 {
            break;
        }
    }
    std::str::from_utf8(&room[at..]).expect("digits are ASCII")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written() {
        for number in [0, 7, 64, 100, 9_876, u32::MAX] {
            assert_eq!(digits_of(number, &mut [0; 10]), number.to_string());
        }
    }
}
