//! The nine slots at the bottom of the screen, and the name of what has just been taken in the hand.

use outcrop_types::ItemId;

use super::vitals;
use crate::{Anchor, Rect, Slot, Tone, Ui, Width, ui::LINE};

/// Slots in the row at the bottom of the screen.
pub const HOTBAR: usize = 9;
const SLOT: i32 = 20;
/// Between two slots.
const GAP: i32 = 4;
const WIDTH: i32 = HOTBAR as i32 * (SLOT + GAP) - GAP;
/// From the lower edge of the screen to that of the name: over the bars, which are over the slots.
/// Creative mode has no bars, and the name stays where it is.
const NAME_ABOVE: i32 = vitals::TOP + 1;
/// Seconds that a name shows, of which the last ones are spent fading.
const SHOWN: f32 = 2.0;
const FADE: f32 = 0.4;

pub(super) fn draw(ui: &mut Ui, slots: &[Slot; HOTBAR]) {
    ui.place(Anchor::Bottom, WIDTH, |ui| {
        ui.row(&[Width::Px(SLOT); HOTBAR], |ui| {
            for (i, slot) in slots.iter().enumerate() {
                ui.slot(i, slot);
            }
        });
    });
}

/// The name of what the player holds, which shows for a moment after it has changed.
#[derive(Debug, Default)]
pub struct HeldName {
    /// Written over, so that nothing is allocated once it is long enough.
    name: String,
    /// The slot and what was in it, when they were last looked at.
    of: Option<(u8, Option<ItemId>)>,
    /// Seconds that it goes on showing.
    left: f32,
}

impl HeldName {
    /// What the player holds now, `elapsed` seconds after the last call. An empty hand has no
    /// name. What is held at the first call is not news.
    pub fn update(&mut self, slot: u8, item: Option<ItemId>, name: &str, elapsed: f32) {
        self.left = (self.left - elapsed).max(0.0);
        let now = (slot, item);
        if self.of.replace(now).is_some_and(|before| before != now) {
            self.name.clear();
            self.name.push_str(name);
            self.left = SHOWN;
        }
    }

    /// Forgets all, for another world.
    pub fn clear(&mut self) {
        self.of = None;
        self.left = 0.0;
    }

    /// The name, while it shows.
    pub fn shown(&self) -> Option<&str> {
        (self.left > 0.0 && !self.name.is_empty()).then_some(&*self.name)
    }

    pub(super) fn draw(&self, ui: &mut Ui) {
        let Some(name) = self.shown() else { return };
        let screen = ui.screen();
        let width = ui.text_width(name);
        let at = Rect::new(
            screen.x + (screen.w - width) / 2,
            screen.bottom() - NAME_ABOVE - LINE,
            width,
            LINE,
        );
        let [r, g, b, a] = Tone::Normal.colour(true);
        let opacity = (f32::from(a) * (self.left / FADE).min(1.0)) as u8;
        ui.draw_text(name, at.x, at.y, 1, [r, g, b, opacity], true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_shows_for_a_moment_after_a_change() {
        let mut held = HeldName::default();
        let (stone, dirt) = (Some(ItemId(1)), Some(ItemId(2)));
        held.update(0, stone, "Stone", 0.1);
        assert_eq!(held.shown(), None, "what is there at first is not news");
        held.update(1, dirt, "Dirt", 0.1);
        assert_eq!(held.shown(), Some("Dirt"));
        held.update(1, dirt, "Dirt", 1.9);
        assert_eq!(held.shown(), Some("Dirt"));
        held.update(1, dirt, "Dirt", 0.2);
        assert_eq!(held.shown(), None);
        // Another slot, and the same in it.
        held.update(2, dirt, "Dirt", 0.1);
        assert_eq!(held.shown(), Some("Dirt"));
        // Another thing in the same slot.
        held.update(2, stone, "Stone", 0.1);
        assert_eq!(held.shown(), Some("Stone"));
        // An empty hand has no name.
        held.update(3, None, "", 0.1);
        assert_eq!(held.shown(), None);
        held.clear();
        held.update(4, stone, "Stone", 0.1);
        assert_eq!(held.shown(), None);
    }
}
