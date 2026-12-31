//! What is on the screen while the player is in the world. It only shows: nothing here has the
//! focus or hears what the player does.

mod hotbar;
mod vitals;

use outcrop_protocol::Vitals;

pub use hotbar::{HOTBAR, HeldName};

use crate::focus::Memory;
use crate::{Slot, Ui};

/// Fill it in and draw it in each frame in which no screen is open.
#[derive(Default)]
pub struct Hud {
    /// What the player can hold, with the one that they do marked.
    pub hotbar: [Slot; HOTBAR],
    /// What to call what the player holds.
    pub held_name: HeldName,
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
        hotbar::draw(ui, &self.hotbar);
        self.held_name.draw(ui);
        ui.end(&mut self.memory);
    }
}

impl std::fmt::Debug for Hud {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hud").field("hotbar", &self.hotbar).finish()
    }
}
