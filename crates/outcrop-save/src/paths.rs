//! Where worlds are kept, following each system's convention.

use std::ffi::OsString;
use std::path::PathBuf;

/// The folder that holds one folder per world.
///
/// | System | Folder |
/// | --- | --- |
/// | macOS | `~/Library/Application Support/Outcrop/worlds` |
/// | Windows | `%APPDATA%\Outcrop\worlds` |
/// | elsewhere | `$XDG_DATA_HOME/outcrop/worlds`, or `~/.local/share/outcrop/worlds` |
///
/// `None` if the system does not say where the user's files go.
pub fn worlds_dir() -> Option<PathBuf> {
    worlds_in(std::env::consts::OS, |name| std::env::var_os(name))
}

/// The world that the game opens when it is not told which.
pub fn default_world_dir() -> Option<PathBuf> {
    worlds_dir().map(|worlds| worlds.join("world"))
}

fn worlds_in(os: &str, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    // A relative path would put worlds wherever the game is started from.
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let data = match os {
        "macos" => absolute("HOME")?.join("Library/Application Support/Outcrop"),
        "windows" => absolute("APPDATA")?.join("Outcrop"),
        _ => match absolute("XDG_DATA_HOME") {
            Some(data) => data.join("outcrop"),
            None => absolute("HOME")?.join(".local/share/outcrop"),
        },
    };
    Some(data.join("worlds"))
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
            worlds_in("macos", set(&[("HOME", &home)])),
            Some(
                home.join("Library/Application Support/Outcrop")
                    .join("worlds")
            )
        );
        assert_eq!(
            worlds_in("windows", set(&[("APPDATA", &data)])),
            Some(data.join("Outcrop").join("worlds"))
        );
        assert_eq!(
            worlds_in("linux", set(&[("HOME", &home)])),
            Some(home.join(".local/share/outcrop").join("worlds"))
        );
        assert_eq!(
            worlds_in("linux", set(&[("HOME", &home), ("XDG_DATA_HOME", &data)])),
            Some(data.join("outcrop").join("worlds"))
        );
        let relative = PathBuf::from("data");
        for os in ["macos", "windows", "linux"] {
            assert_eq!(worlds_in(os, set(&[])), None);
            assert_eq!(worlds_in(os, set(&[("HOME", &relative)])), None);
        }
    }
}
