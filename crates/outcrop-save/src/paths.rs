//! Where worlds are kept, following each system's convention.

use std::ffi::OsString;
use std::path::PathBuf;

/// The folder of everything that the game keeps: worlds, settings and deleted worlds.
///
/// | System | Folder |
/// | --- | --- |
/// | macOS | `~/Library/Application Support/Outcrop` |
/// | Windows | `%APPDATA%\Outcrop` |
/// | elsewhere | `$XDG_DATA_HOME/outcrop`, or `~/.local/share/outcrop` |
///
/// `None` if the system does not say where the user's files go.
pub fn data_dir() -> Option<PathBuf> {
    data_in(std::env::consts::OS, |name| std::env::var_os(name))
}

/// The folder of the game's settings: [`data_dir`], but for the systems that keep what a player
/// chooses apart from what they make, `$XDG_CONFIG_HOME/outcrop` or `~/.config/outcrop`.
pub fn config_dir() -> Option<PathBuf> {
    config_in(std::env::consts::OS, |name| std::env::var_os(name))
}

/// The folder that holds one folder per world: `worlds` in [`data_dir`].
pub fn worlds_dir() -> Option<PathBuf> {
    data_dir().map(|data| data.join("worlds"))
}

/// The world that the game opens when it is not told which.
pub fn default_world_dir() -> Option<PathBuf> {
    worlds_dir().map(|worlds| worlds.join("world"))
}

fn data_in(os: &str, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    // A relative path would put worlds wherever the game is started from.
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    Some(match os {
        "macos" => absolute("HOME")?.join("Library/Application Support/Outcrop"),
        "windows" => absolute("APPDATA")?.join("Outcrop"),
        _ => match absolute("XDG_DATA_HOME") {
            Some(data) => data.join("outcrop"),
            None => absolute("HOME")?.join(".local/share/outcrop"),
        },
    })
}

fn config_in(os: &str, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if matches!(os, "macos" | "windows") {
        return data_in(os, var);
    }
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    Some(match absolute("XDG_CONFIG_HOME") {
        Some(config) => config.join("outcrop"),
        None => absolute("HOME")?.join(".config/outcrop"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_system_has_its_place() {
        // Absolute on the system that runs the test.
        let home = std::env::temp_dir().join("home");
        let data = std::env::temp_dir().join("data");
        let set = |pairs: &[(&'static str, &PathBuf)]| {
            let pairs: Vec<_> = (pairs.iter())
                .map(|&(name, path)| (name, OsString::from(path)))
                .collect();
            move |name: &str| {
                let found = pairs.iter().find(|(n, _)| *n == name);
                found.map(|(_, value)| value.clone())
            }
        };
        assert_eq!(
            data_in("macos", set(&[("HOME", &home)])),
            Some(home.join("Library/Application Support/Outcrop"))
        );
        assert_eq!(
            data_in("windows", set(&[("APPDATA", &data)])),
            Some(data.join("Outcrop"))
        );
        assert_eq!(
            data_in("linux", set(&[("HOME", &home)])),
            Some(home.join(".local/share/outcrop"))
        );
        assert_eq!(
            data_in("linux", set(&[("HOME", &home), ("XDG_DATA_HOME", &data)])),
            Some(data.join("outcrop"))
        );
        assert_eq!(
            config_in("linux", set(&[("HOME", &home)])),
            Some(home.join(".config/outcrop"))
        );
        assert_eq!(
            config_in("linux", set(&[("HOME", &home), ("XDG_CONFIG_HOME", &data)])),
            Some(data.join("outcrop"))
        );
        assert_eq!(
            config_in("macos", set(&[("HOME", &home)])),
            data_in("macos", set(&[("HOME", &home)]))
        );
        let relative = PathBuf::from("data");
        for os in ["macos", "windows", "linux"] {
            assert_eq!(data_in(os, set(&[])), None);
            assert_eq!(data_in(os, set(&[("HOME", &relative)])), None);
        }
    }
}
