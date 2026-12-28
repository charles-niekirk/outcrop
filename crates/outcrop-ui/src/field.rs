//! The text field, and the letters to pick from where there is no keyboard.

use crate::{
    Anchor, EditKey, Rect, Text, TextStyle, Tone, Ui, UiEvent, Width, art,
    draw::Colour,
    focus::{Edit, Fired, Id, Kind},
    text::{key, raw},
    ui::{CONTROL, GAP, LINE},
};

/// How long the caret shows, and then does not, in seconds.
const BLINK: f32 = 0.5;
const TEXT_EDGE: i32 = 6;
/// Letters in a row, and at most in all.
const ACROSS: usize = 10;
const MOST_LETTERS: usize = 60;
const LETTER: i32 = 18;

/// The field that is being typed into.
#[derive(Debug)]
pub(crate) struct Editing {
    pub id: Id,
    /// In bytes from the beginning. The text belongs to the caller, so it is checked every time.
    caret: usize,
    /// What Cancel puts back.
    before: String,
    /// The panel of letters, if there is one.
    pub picker: Option<Picker>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Picker {
    capitals: bool,
}

/// How typing ended.
#[derive(Debug)]
pub(crate) enum Ended {
    Confirmed,
    Cancelled(String),
}

/// What happened to a text field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FieldResponse {
    /// The text is not what it was.
    pub changed: bool,
    /// The player has confirmed it. Leaving the field in another way does not say so.
    pub submitted: bool,
}

impl Ui {
    /// One line of text for the player to change, of at most `most` characters. While it is empty
    /// it shows `hint` instead.
    ///
    /// Confirm begins typing in it, and ends it again. Cancel ends it as well and puts back what
    /// was there. Nobody else may change the text meanwhile, or the caret may jump.
    pub fn text_field<'a>(
        &mut self,
        hint: impl Into<Text<'a>>,
        text: &mut String,
        most: usize,
    ) -> FieldResponse {
        let hint = hint.into();
        let rect = self.take(CONTROL);
        let id = self.id_of(hint);
        self.register(id, rect, Kind::Field);
        let inside = Rect {
            x: rect.x + TEXT_EDGE,
            w: rect.w - 2 * TEXT_EDGE,
            ..rect
        };
        let mut response = FieldResponse::default();

        if let Some((_, how)) = self.ended_in(id) {
            match how {
                Ended::Confirmed => response.submitted = true,
                Ended::Cancelled(before) => {
                    response.changed = *text != before;
                    *text = before;
                }
            }
        }
        let clicked_at = match self.fired_on(id) {
            Some(Fired::Confirm) => Some(None),
            Some(Fired::At(x)) => Some(Some(x)),
            _ => None,
        };
        if let Some(x) = clicked_at {
            // Before the caret moves, because the text may lie further left than its beginning.
            let from = inside.x - self.hidden_part(id, text, inside.w);
            let caret = x.map_or(text.len(), |x| self.caret_near(text, x - from));
            self.start_typing(id, caret, text);
        }
        if self.edits(id) {
            response.changed |= self.edit(text, most);
        }
        self.draw_field(id, rect, inside, hint, text);
        response
    }

    /// How typing in this field has just ended, if it has.
    fn ended_in(&mut self, id: Id) -> Option<(Id, Ended)> {
        let is_live = self.is_live();
        let ended = &mut self.memory.ended;
        ended.take_if(|(ended, _)| is_live && *ended == id)
    }

    fn edits(&self, id: Id) -> bool {
        let editing = self.memory.editing.as_ref();
        editing.is_some_and(|editing| editing.id == id)
    }

    fn start_typing(&mut self, id: Id, caret: usize, text: &str) {
        self.caret_age = 0.0;
        match &mut self.memory.editing {
            Some(editing) if editing.id == id => editing.caret = caret,
            editing => {
                // It belongs to the field before.
                self.preedit.clear();
                *editing = Some(Editing {
                    id,
                    caret,
                    before: text.to_owned(),
                    picker: (!self.has_keyboard).then_some(Picker { capitals: false }),
                });
            }
        }
    }

    /// Ends typing, and tells the field in this frame.
    pub(crate) fn end_typing(&mut self, confirmed: bool) -> bool {
        let Some(editing) = self.memory.editing.take() else {
            return false;
        };
        self.memory.focus = Some(editing.id);
        let how = if confirmed {
            Ended::Confirmed
        } else {
            Ended::Cancelled(editing.before)
        };
        self.memory.ended = Some((editing.id, how));
        true
    }

    /// Does what was typed since the last frame. Whether the text is another one now.
    fn edit(&mut self, text: &mut String, most: usize) -> bool {
        let Some(mut editing) = self.memory.editing.take() else {
            return false;
        };
        let mut at = text.floor_char_boundary(editing.caret);
        let mut changed = false;
        let mut count = None;
        // With a panel, the arrows belong to that.
        while let Some(edit) = self.next_edit(editing.picker.is_some()) {
            self.caret_age = 0.0;
            let before = text[..at].chars().next_back().map_or(0, char::len_utf8);
            let after = text[at..].chars().next().map_or(0, char::len_utf8);
            let count = count.get_or_insert_with(|| text.chars().count());
            match edit {
                // Return and Backspace come as text, too, on some systems.
                Edit::Insert(c) if c.is_control() || *count >= most => {}
                Edit::Insert(c) => {
                    text.insert(at, c);
                    at += c.len_utf8();
                    *count += 1;
                    changed = true;
                }
                Edit::Key(EditKey::Backspace) if before > 0 => {
                    at -= before;
                    text.remove(at);
                    *count -= 1;
                    changed = true;
                }
                Edit::Key(EditKey::Delete) if after > 0 => {
                    text.remove(at);
                    *count -= 1;
                    changed = true;
                }
                Edit::Key(EditKey::Backspace | EditKey::Delete) => {}
                Edit::Key(EditKey::Home) => at = 0,
                Edit::Key(EditKey::End) => at = text.len(),
                Edit::Back => at -= before,
                Edit::Forward => at += after,
            }
        }
        editing.caret = at;
        self.memory.editing = Some(editing);
        changed
    }

    /// How much of the text lies to the left of the field, so that the caret can be seen.
    fn hidden_part(&self, id: Id, text: &str, room: i32) -> i32 {
        let editing = self.memory.editing.as_ref().filter(|e| e.id == id);
        editing.map_or(0, |editing| {
            let caret = &text[..text.floor_char_boundary(editing.caret)];
            let end = self.reach(caret) + self.reach(&self.preedit);
            (end + 1 - room).max(0)
        })
    }

    /// Where the letter behind `text` begins.
    fn reach(&self, text: &str) -> i32 {
        text.chars().map(|c| self.advance(c)).sum()
    }

    /// The gap between two letters that is nearest to `x`, counted from the beginning.
    fn caret_near(&self, text: &str, x: i32) -> usize {
        let mut left = 0;
        for (i, c) in text.char_indices() {
            let width = self.advance(c);
            if x < left + width / 2 {
                return i;
            }
            left += width;
        }
        text.len()
    }

    fn draw_field(&mut self, id: Id, rect: Rect, inside: Rect, hint: Text<'_>, text: &str) {
        let editing = self.edits(id);
        self.slice(
            rect,
            if editing {
                art::INSET_ACTIVE
            } else {
                art::INSET
            },
        );
        let line = Rect {
            y: rect.y + (rect.h - LINE) / 2,
            h: LINE,
            ..inside
        };
        if !editing {
            let style = TextStyle::default();
            if text.is_empty() {
                let tone = Tone::Dim;
                let style = TextStyle { tone, ..style };
                self.with_words(hint, |ui, hint| ui.draw_line(hint, line, style));
            } else {
                self.draw_line(text, line, style);
            }
            return;
        }

        let hidden = self.hidden_part(id, text, inside.w);
        let caret = self.memory.editing.as_ref().map_or(0, |e| e.caret);
        let (before, after) = text.split_at(text.floor_char_boundary(caret));
        let outer = self.clip;
        // The caret may stand one pixel before the text.
        let clip = Rect {
            x: inside.x - 1,
            w: inside.w + 2,
            ..rect
        };
        self.clip = outer.intersect(clip);
        let colour: Colour = Tone::Normal.colour(self.enabled);
        let accent = Tone::Accent.colour(true);
        let mut x = inside.x - hidden;
        self.draw_text(before, x, line.y, 1, colour, false);
        x += self.reach(before);
        // What the input method is still working on is underlined.
        let preedit = std::mem::take(&mut self.preedit);
        let width = self.reach(&preedit);
        self.draw_text(&preedit, x, line.y, 1, accent, false);
        let under = Rect::new(x, line.y + i32::from(art::BASELINE) + 1, width - 1, 1);
        self.list.fill(under, accent, self.clip);
        self.preedit = preedit;
        x += width;
        self.draw_text(after, x, line.y, 1, colour, false);
        let bar = Rect::new(x - 1, line.y + 1, 1, LINE - 1);
        if self.caret_age % (2.0 * BLINK) < BLINK {
            self.list.fill(bar, accent, self.clip);
        }
        self.clip = outer;
        self.caret = Some(bar);
    }

    /// The panel of letters, over everything else and away from the field that they go to.
    pub(crate) fn letters(&mut self) {
        let Some(editing) = &self.memory.editing else {
            return;
        };
        let (Some(picker), id) = (editing.picker, editing.id) else {
            return;
        };
        let field = self.widgets.iter().find(|w| w.id == id);
        let middle = field.map_or(0, |w| w.rect.y + w.rect.h / 2);
        let screen = self.screen();
        let anchor = if middle > screen.h / 2 {
            Anchor::Top
        } else {
            Anchor::Bottom
        };
        self.layer = 1;
        self.clip = screen;
        self.scope("letters", |ui| ui.letter_panel(anchor, picker));
    }

    fn letter_panel(&mut self, anchor: Anchor, mut picker: Picker) {
        let width = ACROSS as i32 * (LETTER + GAP) - GAP + 16;
        let done = self.panel(anchor, width, |ui| {
            let letters = if picker.capitals {
                "letters.capital"
            } else {
                "letters.small"
            };
            ui.with_words(key(letters), |ui, letters| {
                ui.row(&[Width::Px(LETTER); ACROSS], |ui| {
                    for (i, c) in letters.chars().take(MOST_LETTERS).enumerate() {
                        // By place, so that the focus stays where it is when they change.
                        if ui.letter(i, c) {
                            ui.queue.push_front(UiEvent::Text(c));
                        }
                    }
                });
            });
            ui.row(&[Width::Share(1); 4], |ui| {
                if ui.button("letters.shift") {
                    picker.capitals ^= true;
                }
                if ui.button("letters.space") {
                    ui.queue.push_front(UiEvent::Text(' '));
                }
                if ui.button("letters.delete") {
                    ui.queue.push_front(UiEvent::Edit(EditKey::Backspace));
                }
                ui.button("letters.done")
            })
        });
        if let Some(editing) = &mut self.memory.editing {
            editing.picker = Some(picker);
        }
        if done {
            // The field hears of it in the next frame. The letters are not in that any more, and
            // must not keep the focus from going back to the field.
            self.widgets.retain(|widget| widget.layer == 0);
            self.end_typing(true);
        }
    }

    /// Told from the others by its place, so that the focus stays there when the letters change.
    fn letter(&mut self, place: usize, c: char) -> bool {
        let id = self.id(&place);
        self.button_as(id, raw(c.encode_utf8(&mut [0; 4])))
    }
}
