//! What the player has chosen, kept as RON between starts.
//!
//! Every field may be left out, and fields that are not known are passed over, so that a file of
//! another version of the game still works. A file that cannot be read is moved aside, not
//! written over, and the game starts with the defaults.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind, Read as _};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Action, Bindings, Button, MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE};

/// The file's name, in the folder that holds `worlds`.
pub const SETTINGS_FILE: &str = "settings.ron";

/// No file of settings is this large. Anything larger is damage.
const MOST_BYTES: u64 = 64 << 10;

/// Columns of 32 blocks.
pub const VIEW_DISTANCE: RangeInclusive<u32> = MIN_VIEW_DISTANCE as u32..=MAX_VIEW_DISTANCE as u32;
/// Degrees from the top of the picture to the bottom.
pub const FIELD_OF_VIEW: RangeInclusive<u32> = 30..=110;
/// Pixels per pixel of the interface. 0 takes the largest that leaves room for the menus.
pub const UI_SCALE: RangeInclusive<u32> = 0..=6;
/// Percent.
pub const VOLUME: RangeInclusive<u32> = 0..=100;
/// Percent of the usual speed of the view.
pub const SENSITIVITY: RangeInclusive<u32> = 10..=300;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub video: Video,
    pub audio: Audio,
    pub controls: Controls,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub view_distance: u32,
    pub field_of_view: u32,
    pub vsync: bool,
    pub ui_scale: u32,
}

impl Default for Video {
    fn default() -> Self {
        Self {
            view_distance: 16,
            field_of_view: 70,
            vsync: true,
            ui_scale: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    pub master: u32,
    pub blocks: u32,
    pub creatures: u32,
    pub ambience: u32,
    pub interface: u32,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            master: 100,
            blocks: 100,
            creatures: 100,
            ambience: 100,
            interface: 100,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Controls {
    pub sensitivity: u32,
    /// Buttons by the name of an [`Action`], for those that the player has changed. Entries for
    /// actions and buttons that this version does not know are kept.
    pub keys: BTreeMap<String, Vec<String>>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            sensitivity: 100,
            keys: BTreeMap::new(),
        }
    }
}

impl Controls {
    /// The buttons of this action: the player's, or else the usual ones.
    ///
    /// An action that came after the player chose their keys does not take one of them away, so
    /// it may be left without any.
    pub fn buttons(&self, action: Action) -> Vec<Button> {
        let chosen: Vec<_> = self.chosen(action).collect();
        // Nothing that the player had may be left without a button.
        if !chosen.is_empty() && Action::REBINDABLE.contains(&action) {
            return chosen;
        }
        let gives_way = action == Action::Inventory
            || action == Action::Drop
            || Action::SLOTS.contains(&action);
        let defaults = Bindings::default().buttons.into_iter();
        defaults
            .filter_map(|(button, of)| (of == action).then_some(button))
            .filter(|&button| !(gives_way && self.is_taken(button)))
            .collect()
    }

    /// The buttons that the player has named for an action, as far as they are known.
    fn chosen(&self, action: Action) -> impl Iterator<Item = Button> {
        let names = self.keys.get(action.name()).into_iter().flatten();
        names.filter_map(|name| Button::from_name(name))
    }

    /// Whether the player has given this button to something.
    fn is_taken(&self, button: Button) -> bool {
        (Action::REBINDABLE.iter())
            .any(|&action| self.chosen(action).any(|chosen| chosen == button))
    }

    /// Gives the action this button alone. Does nothing if either cannot be changed.
    pub fn bind(&mut self, action: Action, button: Button) {
        if let Some(name) = button.name()
            && Action::REBINDABLE.contains(&action)
        {
            self.keys.insert(action.name().to_owned(), vec![name]);
        }
    }

    pub fn bindings(&self) -> Bindings {
        let usual = Bindings::default();
        // What the player has chosen is theirs: it no longer does what only a developer wants.
        let buttons = Action::ALL.into_iter().flat_map(|action| {
            let debug = matches!(action, Action::CullingView | Action::NextTimeOfDay);
            let buttons = self.buttons(action).into_iter();
            let buttons = buttons.filter(move |button| !(debug && self.is_taken(*button)));
            buttons.map(move |button| (button, action))
        });
        Bindings {
            buttons: buttons.collect(),
            sensitivity: usual.sensitivity * self.sensitivity as f32 / 100.0,
        }
    }
}

impl Settings {
    /// Brings every number into its range.
    pub fn clamp(&mut self) {
        let clamp = |value: &mut u32, range: RangeInclusive<u32>| {
            *value = (*value).clamp(*range.start(), *range.end());
        };
        clamp(&mut self.video.view_distance, VIEW_DISTANCE);
        clamp(&mut self.video.field_of_view, FIELD_OF_VIEW);
        clamp(&mut self.video.ui_scale, UI_SCALE);
        let audio = &mut self.audio;
        for volume in [
            &mut audio.master,
            &mut audio.blocks,
            &mut audio.creatures,
            &mut audio.ambience,
            &mut audio.interface,
        ] {
            clamp(volume, VOLUME);
        }
        clamp(&mut self.controls.sensitivity, SENSITIVITY);
    }

    fn from_ron(text: &str) -> Result<Self, ron::error::SpannedError> {
        let mut settings: Self = ron::from_str(text)?;
        settings.clamp();
        Ok(settings)
    }

    fn to_ron(&self) -> String {
        let pretty = ron::ser::PrettyConfig::default();
        let text = ron::ser::to_string_pretty(self, pretty);
        text.expect("settings are numbers, booleans and strings")
    }
}

/// Where the settings are kept, and whether they may be written there.
#[derive(Clone, Debug)]
pub struct SettingsFile {
    path: PathBuf,
    /// Set if a file is there that could not be moved aside: it is not to be written over.
    keep: bool,
}

impl SettingsFile {
    /// Reads the settings in the folder `dir`. A missing file gives the defaults. A damaged one
    /// is moved aside and logged, and gives the defaults too.
    pub fn load(dir: &Path) -> (Self, Settings) {
        let path = dir.join(SETTINGS_FILE);
        let mut file = Self { path, keep: false };
        let damage = match read(&file.path) {
            Ok(None) => return (file, Settings::default()),
            Ok(Some(text)) => match Settings::from_ron(&text) {
                Ok(settings) => return (file, settings),
                Err(error) => error.to_string(),
            },
            Err(Failure::Damaged(why)) => why,
            Err(Failure::Unreadable(error)) => {
                tracing::warn!(
                    path = %file.path.display(),
                    "the settings cannot be read, so the defaults are used: {error}"
                );
                file.keep = true;
                return (file, Settings::default());
            }
        };
        match set_aside(&file.path) {
            Ok(aside) => tracing::warn!(
                path = %file.path.display(),
                moved_to = %aside.display(),
                "the settings are damaged and set aside, so the defaults are used: {damage}"
            ),
            Err(error) => {
                tracing::warn!(
                    path = %file.path.display(),
                    "the settings are damaged ({damage}) and cannot be moved aside ({error}): \
                     the defaults are used, and nothing is saved"
                );
                file.keep = true;
            }
        }
        (file, Settings::default())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes the settings, through a file beside the old one, so that a crash never leaves half
    /// of them.
    ///
    /// # Errors
    /// If they cannot be written, or if there is a damaged file that must not be written over.
    pub fn save(&self, settings: &Settings) -> io::Result<()> {
        if self.keep {
            return Err(io::Error::other(
                "the file there could not be read, so it is left as it is",
            ));
        }
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = self.path.with_extension("ron.new");
        fs::write(&new, settings.to_ron())?;
        fs::rename(&new, &self.path)
    }
}

enum Failure {
    Damaged(String),
    Unreadable(io::Error),
}

/// The text of the file, or `None` if there is none.
fn read(path: &Path) -> Result<Option<String>, Failure> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Failure::Unreadable(error)),
    };
    let mut bytes = Vec::new();
    file.take(MOST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(Failure::Unreadable)?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err(Failure::Damaged("the file is far too large".into()));
    }
    let text = String::from_utf8(bytes);
    text.map(Some)
        .map_err(|_| Failure::Damaged("the file is not text".into()))
}

/// Renames a damaged file to a name that is free, and returns it.
fn set_aside(path: &Path) -> io::Result<PathBuf> {
    for number in 1..1000 {
        let extension = match number {
            1 => "ron.damaged".to_owned(),
            _ => format!("ron.damaged-{number}"),
        };
        let aside = path.with_extension(extension);
        match fs::symlink_metadata(&aside) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                fs::rename(path, &aside)?;
                return Ok(aside);
            }
            Err(error) => return Err(error),
            Ok(_) => {}
        }
    }
    Err(io::Error::other("too many damaged files are there"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::KeyCode;

    fn load(dir: &Path) -> Settings {
        SettingsFile::load(dir).1
    }

    #[test]
    fn what_is_saved_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("not yet there");
        let (file, mut settings) = SettingsFile::load(&folder);
        assert_eq!(settings, Settings::default());
        settings.video.view_distance = 7;
        settings.video.vsync = false;
        settings.audio.ambience = 30;
        settings.controls.sensitivity = 150;
        let jump = Button::Key(KeyCode::KeyJ);
        settings.controls.bind(Action::Jump, jump);
        file.save(&settings).unwrap();
        assert_eq!(load(&folder), settings);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn a_key_that_the_player_takes_is_no_longer_a_developers() {
        let has = |controls: &Controls, action| {
            let t = Button::Key(KeyCode::KeyT);
            controls.bindings().buttons.contains(&(t, action))
        };
        let mut controls = Controls::default();
        assert!(has(&controls, Action::NextTimeOfDay));
        controls.bind(Action::Jump, Button::Key(KeyCode::KeyT));
        assert!(has(&controls, Action::Jump));
        assert!(!has(&controls, Action::NextTimeOfDay));
    }

    #[test]
    fn keys_that_the_player_chose_are_not_taken_by_newer_actions() {
        let key = |code| Button::Key(code);
        let mut controls = Controls::default();
        // Someone who flies with E and Q keeps doing so.
        controls.bind(Action::Rise, key(KeyCode::KeyE));
        controls.bind(Action::Sink, key(KeyCode::KeyQ));
        controls.bind(Action::Jump, key(KeyCode::Digit3));
        assert_eq!(controls.buttons(Action::Rise), [key(KeyCode::KeyE)]);
        assert_eq!(controls.buttons(Action::Inventory), [key(KeyCode::KeyI)]);
        assert_eq!(controls.buttons(Action::Drop), []);
        assert_eq!(controls.buttons(Action::Slot3), []);
        assert_eq!(controls.buttons(Action::Slot4), [key(KeyCode::Digit4)]);
        let bindings = controls.bindings().buttons;
        assert!(!bindings.contains(&(key(KeyCode::KeyE), Action::Inventory)));
        assert!(!bindings.contains(&(key(KeyCode::KeyQ), Action::Drop)));
        // Once they choose a key for it, it is that.
        controls.bind(Action::Drop, key(KeyCode::KeyG));
        assert_eq!(controls.buttons(Action::Drop), [key(KeyCode::KeyG)]);
        // Who chose nothing has the new keys, and no longer rises or sinks with them.
        let usual = Controls::default();
        assert_eq!(usual.buttons(Action::Rise), [key(KeyCode::Space)]);
        assert_eq!(usual.buttons(Action::Sink), [key(KeyCode::ControlLeft)]);
        assert_eq!(usual.buttons(Action::Drop), [key(KeyCode::KeyQ)]);
    }

    #[test]
    fn missing_and_unknown_fields_are_no_damage() {
        let dir = tempfile::tempdir().unwrap();
        let text = r#"(
            video: (view_distance: 9, clouds: "fluffy"),
            gamepad: (dead_zone: 0.1),
            controls: (keys: {"fly_away": ["KeyL"], "jump": ["Nose", "KeyK"]}),
        )"#;
        fs::write(dir.path().join(SETTINGS_FILE), text).unwrap();
        let settings = load(dir.path());
        assert_eq!(settings.video.view_distance, 9);
        assert_eq!(settings.video.field_of_view, 70);
        assert_eq!(settings.audio, Audio::default());
        // What is not known is kept, and what is known of the rest is used.
        assert_eq!(settings.controls.keys.len(), 2);
        let jump = settings.controls.buttons(Action::Jump);
        assert_eq!(jump, [Button::Key(KeyCode::KeyK)]);
        assert!(dir.path().join(SETTINGS_FILE).is_file(), "left in place");
    }

    #[test]
    fn numbers_out_of_range_are_brought_into_it() {
        let dir = tempfile::tempdir().unwrap();
        let text = "(video: (view_distance: 500, field_of_view: 1, ui_scale: 99), \
                    audio: (master: 4000), controls: (sensitivity: 0))";
        fs::write(dir.path().join(SETTINGS_FILE), text).unwrap();
        let settings = load(dir.path());
        assert_eq!(settings.video.view_distance, 30);
        assert_eq!(settings.video.field_of_view, 30);
        assert_eq!(settings.video.ui_scale, 6);
        assert_eq!(settings.audio.master, 100);
        assert_eq!(settings.controls.sensitivity, 10);
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_the_defaults_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        let damaged: [&[u8]; 4] = [
            b"(video: (view_distance: \"far\"))",
            b"(video: (view_distance: -3))",
            &[0xFF, 0xFE, 0x00],
            &[b'('; 100_000],
        ];
        for (i, bytes) in damaged.into_iter().enumerate() {
            fs::write(&path, bytes).unwrap();
            let log = dir.path().join("log");
            let writer = std::sync::Arc::new(fs::File::create(&log).unwrap());
            let subscriber = tracing_subscriber::fmt().with_writer(writer).finish();
            let loaded = tracing::subscriber::with_default(subscriber, || load(dir.path()));
            assert_eq!(loaded, Settings::default(), "{i}");
            let log = fs::read_to_string(log).unwrap();
            assert!(
                log.contains("WARN") && log.contains("damaged"),
                "{i}: {log}"
            );
            assert!(!path.exists(), "{i}");
            let aside = match i {
                0 => path.with_extension("ron.damaged"),
                i => path.with_extension(format!("ron.damaged-{}", i + 1)),
            };
            assert_eq!(fs::read(aside).unwrap(), bytes, "{i}: nothing is lost");
        }
        // And saving works again.
        let (file, settings) = SettingsFile::load(dir.path());
        file.save(&settings).unwrap();
        assert_eq!(load(dir.path()), settings);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        // A folder where the file should be can be neither read nor replaced.
        fs::create_dir(dir.path().join(SETTINGS_FILE)).unwrap();
        let (file, settings) = SettingsFile::load(dir.path());
        assert_eq!(settings, Settings::default());
        assert!(file.save(&settings).is_err());
        assert!(dir.path().join(SETTINGS_FILE).is_dir());
    }

    #[test]
    fn a_new_button_takes_the_place_of_the_old_ones() {
        let mut controls = Controls::default();
        let usual = controls.bindings();
        assert_eq!(usual.buttons.len(), Bindings::default().buttons.len());
        assert_eq!(usual.sensitivity, Bindings::default().sensitivity);
        let j = Button::Key(KeyCode::KeyJ);
        controls.bind(Action::MoveForward, j);
        assert_eq!(controls.buttons(Action::MoveForward), [j]);
        // Neither the menu's key nor the click that captures can be given away.
        controls.bind(Action::Pause, j);
        controls.bind(Action::CaptureMouse, j);
        controls.bind(Action::Jump, Button::Key(KeyCode::Escape));
        assert_eq!(controls.keys.len(), 1);
        // Nor by a file that says so.
        controls.keys.insert("pause".into(), vec!["KeyJ".into()]);
        let escape = Button::Key(KeyCode::Escape);
        assert_eq!(controls.buttons(Action::Pause), [escape]);
        // A list with nothing in it that is known leaves the usual buttons.
        controls.keys.insert("jump".into(), vec!["Nose".into()]);
        assert_eq!(
            controls.buttons(Action::Jump),
            Controls::default().buttons(Action::Jump)
        );
    }
}
