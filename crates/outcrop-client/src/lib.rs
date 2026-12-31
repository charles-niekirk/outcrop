//! Input actions, prediction, the client's copy of the world and mesh scheduling.
//!
//! [`Client`] is one player's end of a connection. It applies what the server says to its
//! [`ClientWorld`], which has sections meshed by the job pool and hands them to a [`MeshSink`]:
//! the terrain renderer, or a stand-in in tests. Players act through an [`ActionState`], which
//! an [`Input`] fills from keys and the mouse, and a script fills by hand.

mod client;
mod clock;
mod edit;
mod falling;
mod fluid;
mod fly;
mod input;
mod inventory;
mod items;
mod meshing;
mod mining;
mod player;
mod settings;
mod sound;
mod view;
mod vitals;
mod world;

pub use client::Client;
pub use fly::{EYE_HEIGHT, Fly};
pub use input::{Action, ActionState, Axis, Bindings, Button, Input, MenuAction, Notch};
pub use inventory::Carried;
pub use meshing::MeshSink;
pub use player::Player;
pub use settings::{
    Audio, Controls, FIELD_OF_VIEW, SENSITIVITY, SETTINGS_FILE, Settings, SettingsFile, UI_SCALE,
    VIEW_DISTANCE, VOLUME, Video,
};
pub use sound::Soundscape;
pub use view::{MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE, ViewDistance};
pub use world::{ClientWorld, WorldStats};
