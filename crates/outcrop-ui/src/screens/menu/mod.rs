//! The menus: title, worlds, pause and settings.
//!
//! The screens show what is in [`Menu`], which the game keeps in [`ScreenCtx::menu`], and ask for
//! what they cannot do themselves with a [`Request`]. They know nothing of files, worlds or
//! devices.
//!
//! [`ScreenCtx::menu`]: crate::ScreenCtx

mod pause;
mod settings;
mod title;
mod wait;
mod worlds;

use std::{ffi::OsString, ops::RangeInclusive, time::Duration};

pub use pause::Pause;
pub use settings::{Audio, Capture, Controls, Keys, SettingsMenu, Video};
pub use title::Title;
pub use wait::{Message, Wait};
pub use worlds::{ConfirmDelete, CreateWorld, Worlds};

use crate::{Text, TextStyle, Tone, Ui, ui::LINE};

/// Something that a screen asks the game to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Read the list of worlds, and then open [`Worlds`].
    ListWorlds,
    Create {
        name: String,
        /// As the player typed it. Empty for a random one.
        seed: String,
        survival: bool,
    },
    /// Open the world in the folder of this name.
    Play(OsString),
    /// Move it away. The player has said so twice.
    Delete(OsString),
    /// Save the world and go to the title.
    Leave,
    /// Stop loading a world and go back.
    Cancel,
    /// End the game.
    Quit,
    /// Take the next button for the action of this line of [`Menu::keys`].
    Rebind(usize),
    /// Take the left mouse button for it, which a click cannot say by itself.
    BindLeft,
    CancelRebind,
    ResetKeys,
    /// The player is done with the settings: write them down.
    SaveSettings,
    /// A dead player begins again.
    Respawn,
}

/// What the screens show, and what they ask for.
#[derive(Debug, Default)]
pub struct Menu {
    pub worlds: Vec<WorldRow>,
    pub values: Values,
    pub keys: Vec<KeyRow>,
    pub waiting: Waiting,
    /// The most pixels per pixel of the interface that leaves room for the menus.
    pub largest_scale: i32,
    requests: Vec<Request>,
    used: bool,
}

impl Menu {
    pub fn request(&mut self, request: Request) {
        self.requests.push(request);
    }

    /// What was asked for since the last call, in order.
    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// Whether something was used since the last call, for its sound.
    pub fn take_click(&mut self) -> bool {
        std::mem::take(&mut self.used)
    }

    pub(crate) fn clicked(&mut self) {
        self.used = true;
    }
}

/// A world in the list.
#[derive(Clone, Debug)]
pub struct WorldRow {
    /// The name of its folder.
    pub id: OsString,
    pub name: String,
    pub survival: Option<bool>,
    /// How long ago.
    pub played: Option<Duration>,
    pub bytes: u64,
    pub problem: Option<RowProblem>,
}

/// Why a world cannot be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowProblem {
    InUse,
    NotClosed,
    Newer,
    Damaged,
}

/// The settings as the screens change them. The game applies what has changed after each frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Values {
    pub view_distance: i32,
    pub field_of_view: i32,
    pub vsync: bool,
    /// 0 takes the largest.
    pub ui_scale: i32,
    pub sensitivity: i32,
    /// Master, blocks, creatures, ambience and interface, in percent.
    pub volumes: [i32; 5],
    pub limits: Limits,
}

/// The ranges of [`Values`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub view_distance: RangeInclusive<i32>,
    pub field_of_view: RangeInclusive<i32>,
    pub sensitivity: RangeInclusive<i32>,
    pub volume: RangeInclusive<i32>,
}

impl Default for Values {
    fn default() -> Self {
        Self {
            view_distance: 16,
            field_of_view: 70,
            vsync: true,
            ui_scale: 0,
            sensitivity: 100,
            volumes: [100; 5],
            limits: Limits {
                view_distance: 2..=30,
                field_of_view: 30..=110,
                sensitivity: 10..=300,
                volume: 0..=100,
            },
        }
    }
}

/// An action and what it is bound to.
#[derive(Clone, Debug)]
pub struct KeyRow {
    /// The key of the text that names the action.
    pub text: String,
    /// What the buttons are called, such as `W, Up`.
    pub buttons: String,
    /// Another action has one of these buttons too.
    pub shared: bool,
    /// The inventory needs one of these buttons for itself, so there it does not do this.
    pub kept: bool,
}

/// What the screen that waits says.
#[derive(Clone, Debug, Default)]
pub struct Waiting {
    pub what: WaitFor,
    /// Of the world, if it is about one.
    pub name: String,
    /// Whether the player may give up.
    pub cancel: bool,
    /// Whether it has taken suspiciously long.
    pub slow: bool,
    /// Hide what is behind.
    pub opaque: bool,
    /// Nothing to see yet, as it may be over before anybody could read it.
    pub quiet: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WaitFor {
    #[default]
    Listing,
    Opening,
    Loading,
    Saving,
}

/// Behind a screen that lies on the world.
pub(crate) const DIM: [u8; 4] = [0x17, 0x10, 0x1C, 0x90];
/// Behind a screen that covers it.
pub(crate) const DARK: [u8; 4] = [0x23, 0x1C, 0x2A, 0xFF];

/// One line of text, cut off with `…` if it does not fit. A label would go on to the next.
pub(crate) fn line(ui: &mut Ui, style: TextStyle, text: &str) {
    let rect = ui.take(LINE * style.size.max(1));
    ui.draw_line(text, rect, style);
}

pub(crate) fn dim() -> TextStyle {
    TextStyle {
        tone: Tone::Dim,
        ..TextStyle::default()
    }
}

/// A button that is heard.
pub(crate) fn button<'a>(ui: &mut Ui, menu: &mut Menu, text: impl Into<Text<'a>>) -> bool {
    let used = ui.button(text);
    if used {
        menu.clicked();
    }
    used
}
