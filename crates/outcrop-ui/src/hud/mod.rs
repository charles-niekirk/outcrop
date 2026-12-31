//! What is on the screen while the player is in the world. It only shows: nothing here has the
//! focus or hears what the player does.

mod vitals;

use outcrop_protocol::Vitals;

use crate::focus::Memory;
use crate::{Anchor, Slot, Ui, Width};

/// Slots in the row at the bottom of the screen.
pub const HOTBAR: usize = 9;
const SLOT: i32 = 20;
/// Between two slots.
const GAP: i32 = 4;
const WIDTH: i32 = HOTBAR as i32 * (SLOT + GAP) - GAP;

/// Fill it in and draw it in each frame in which no screen is open.
#[derive(Default)]
pub struct Hud {
    /// What the player can hold, with the one that they do marked.
    pub hotbar: [Slot; HOTBAR],
    /// How the player is, if that is something to show.
    pub vitals: Option<Vitals>,
    /// How far they are with what they eat, from 0 to 1.
    pub eating: Option<f32>,
    memory: Memory,
}

impl Hud {
    /// Adds it to what the frame has drawn. Call after
    /// [`ScreenStack::frame`](crate::ScreenStack::frame), which begins the frame.
    pub fn draw(&mut self, ui: &mut Ui) {
        // The first widget of a screen begins with the focus, and a slot with that glows.
        self.memory.focus = None;
        ui.begin(&mut self.memory, false);
        if let Some(shown) = self.vitals {
            vitals::draw(ui, shown, self.eating);
        }
        ui.place(Anchor::Bottom, WIDTH, |ui| {
            ui.row(&[Width::Px(SLOT); HOTBAR], |ui| {
                for (i, slot) in self.hotbar.iter().enumerate() {
                    ui.slot(i, slot);
                }
            });
        });
        ui.end(&mut self.memory);
    }
}

impl std::fmt::Debug for Hud {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hud").field("hotbar", &self.hotbar).finish()
    }
}
