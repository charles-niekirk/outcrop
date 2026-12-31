//! Pixel UI toolkit and screens. Emits draw lists, never touches the GPU.
//!
//! A [`Screen`] draws itself anew in every frame by calling the widgets of [`Ui`], which say at once
//! what the player did with them:
//!
//! ```
//! use outcrop_ui::{Anchor, Screen, ScreenAction, ScreenCtx, TextStyle, Ui};
//!
//! struct Pause {
//!     distance: i32,
//! }
//!
//! impl Screen for Pause {
//!     fn ui(&mut self, ui: &mut Ui, ctx: &mut ScreenCtx) -> ScreenAction {
//!         ui.panel(Anchor::Center, 200, |ui| {
//!             ui.label_with(TextStyle::HEADING, "pause.title");
//!             ui.slider("settings.distance", &mut self.distance, 2..=32, 1);
//!             if ui.button("pause.back") || ui.cancelled() {
//!                 return ScreenAction::Pop;
//!             }
//!             ScreenAction::Stay
//!         })
//!     }
//! }
//! ```
//!
//! # Rules
//!
//! - Strings are keys of `lang/en.ron`. What must not be translated goes through [`raw`].
//! - Every widget works with [`UiEvent::Move`], [`UiEvent::Confirm`] and [`UiEvent::Cancel`] alone,
//!   without any work in the screen. The first widget of a screen begins with the focus.
//! - Sizes are in virtual pixels. A screen has at least 400×240 of them; [`Ui::area`] says how many.
//! - A screen reacts to its widgets, not to being called.
//!
//! [`gallery`] has one of everything.
//!
//! # In the game
//!
//! One [`Ui`] and one [`ScreenStack`] live as long as the game. While the stack is not empty,
//! window events become [`UiEvent`]s; each frame runs [`ScreenStack::frame`] and gives
//! [`Ui::draw_list`] to the renderer's `UiPass`. While it is empty, [`Hud`] adds what is seen in the
//! world.

pub mod art;
mod draw;
mod field;
mod focus;
pub mod gallery;
mod geometry;
pub mod hud;
mod input;
mod screen;
pub mod screens;
mod text;
mod ui;
mod widgets;

pub use art::Art;
pub use draw::{DrawList, Quad, Sheet};
pub use field::FieldResponse;
pub use geometry::{Anchor, Rect, Width};
pub use hud::Hud;
pub use input::{EditKey, PointerButton, UiEvent, Way};
pub use screen::{Screen, ScreenAction, ScreenCtx, ScreenStack};
pub use text::{Arg, Lang, Text, key, raw};
pub use ui::{Align, Response, TextStyle, Tone, Ui, scale_for};
pub use widgets::{Gesture, Icon, Slot, SlotResponse};
