//! The worlds in a folder: what a list of them shows, a new folder for one, and putting one away.
//!
//! A world is a folder directly inside the worlds folder that holds a [`FILE_NAME`]. Its folder
//! is its identity: names may repeat. Listing only reads, so it never changes a world.
//!
//! Nothing here deletes a file. [`delete_world`] moves the folder aside.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use outcrop_protocol::WorldMeta;
use outcrop_types::{Error, Result};
use redb::{DatabaseError, ReadableDatabase, ReadableTable, TableDefinition};

use crate::store::{FILE_NAME, FORMAT, LOCK_NAME};
use crate::{format, store::builder};

const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");

/// Longer names are cut: what a file says is not to fill the screen, nor to grow without end.
const MAX_NAME_CHARS: usize = 64;
/// Of a folder that a new world gets, before any number.
const MAX_FOLDER_CHARS: usize = 32;
/// Folders inside a world's folder that count towards its size. A world has none.
const DEPTH: u32 = 4;
/// So many folders with the same name that something else must be wrong.
const MOST_NUMBERS: u32 = 10_000;

/// A world as a list shows it.
#[derive(Clone, Debug)]
pub struct WorldEntry {
    /// The name of its folder, which tells it from all others.
    pub id: OsString,
    pub folder: PathBuf,
    /// `None` if it cannot be read, see `problem`, or if it was never saved.
    pub meta: Option<WorldMeta>,
    /// Why the world cannot be read right now.
    pub problem: Option<Problem>,
    /// When its file was last written.
    pub last_played: Option<SystemTime>,
    /// Of all files in the folder.
    pub bytes: u64,
}

impl WorldEntry {
    /// The world's own name, or that of its folder.
    pub fn name(&self) -> String {
        match &self.meta {
            Some(meta) if !meta.name.trim().is_empty() => {
                meta.name.chars().take(MAX_NAME_CHARS).collect()
            }
            _ => (self.id.to_string_lossy().chars())
                .take(MAX_NAME_CHARS)
                .collect(),
        }
    }
}

/// Why a world's facts cannot be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Some process has it open.
    InUse,
    /// It was not closed properly. Opening it to play repairs it.
    NotClosed,
    /// A newer version of the game wrote it.
    Newer,
    /// The file is damaged, or cannot be read.
    Unreadable(String),
}

/// All worlds in `worlds`, the one played last first. A folder that is not there holds none.
pub fn list_worlds(worlds: &Path) -> Result<Vec<WorldEntry>> {
    let entries = match fs::read_dir(worlds) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io_error(worlds, source)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| io_error(worlds, source))?;
        let folder = entry.path();
        let file = folder.join(FILE_NAME);
        // Following links: a world that the player has linked into the folder can be played.
        if !file.is_file() {
            continue;
        }
        let (meta, problem) = match peek(&file) {
            Ok(meta) => (meta, None),
            Err(problem) => (None, Some(problem)),
        };
        found.push(WorldEntry {
            id: entry.file_name(),
            meta,
            problem,
            last_played: fs::metadata(&file).and_then(|file| file.modified()).ok(),
            bytes: size_of(&folder, DEPTH),
            folder,
        });
    }
    found.sort_by(|a, b| {
        b.last_played
            .cmp(&a.last_played)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(found)
}

/// Reads the facts of a world without changing anything.
fn peek(file: &Path) -> std::result::Result<Option<WorldMeta>, Problem> {
    let read = || -> std::result::Result<Option<WorldMeta>, Problem> {
        let unreadable = |error: redb::Error| Problem::Unreadable(error.to_string());
        let db = builder()
            .open_read_only(file)
            .map_err(|error| match error {
                DatabaseError::DatabaseAlreadyOpen => Problem::InUse,
                DatabaseError::RepairAborted => Problem::NotClosed,
                other => unreadable(other.into()),
            })?;
        let transaction = db.begin_read().map_err(|e| unreadable(e.into()))?;
        let table = (transaction.open_table(META)).map_err(|e| unreadable(e.into()))?;
        let format = table.get("format").map_err(|e| unreadable(e.into()))?;
        let format = format
            .and_then(|value| <[u8; 4]>::try_from(value.value()).ok())
            .map(u32::from_le_bytes)
            .ok_or_else(|| Problem::Unreadable("the file is no Outcrop world".into()))?;
        if format > FORMAT {
            return Err(Problem::Newer);
        }
        let world = table.get("world").map_err(|e| unreadable(e.into()))?;
        world
            .map(|value| format::decode_meta(value.value()))
            .transpose()
            .map_err(|error| match error {
                Error::SaveTooNew { .. } => Problem::Newer,
                other => Problem::Unreadable(other.to_string()),
            })
    };
    // redb may panic on a damaged file.
    catch_unwind(AssertUnwindSafe(read))
        .unwrap_or_else(|_| Err(Problem::Unreadable("the database code panicked".into())))
}

/// Of the files under `folder`, without following links.
fn size_of(folder: &Path, depth: u32) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    let size = |entry: fs::DirEntry| match entry.metadata() {
        Ok(found) if found.is_file() => found.len(),
        Ok(found) if found.is_dir() && depth > 0 => size_of(&entry.path(), depth - 1),
        _ => 0,
    };
    entries.filter_map(io::Result::ok).map(size).sum()
}

/// Makes a folder in `worlds` that no other world has, named after `name` as far as every system
/// allows, and returns it. The world is made in it when it is first opened.
pub fn create_world_folder(worlds: &Path, name: &str) -> Result<PathBuf> {
    fs::create_dir_all(worlds).map_err(|source| io_error(worlds, source))?;
    let base = folder_name(name);
    for number in 1..MOST_NUMBERS {
        let folder = worlds.join(numbered(OsStr::new(&base), number));
        // Makes it only if it is not there, also when two games do this at once.
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(source) => return Err(io_error(&folder, source)),
        }
    }
    Err(Error::Storage(format!(
        "there are too many worlds called {base} in {}",
        worlds.display()
    )))
}

/// `base`, `base-2`, `base-3` and so on.
fn numbered(base: &OsStr, number: u32) -> OsString {
    let mut name = base.to_owned();
    if number > 1 {
        name.push(format!("-{number}"));
    }
    name
}

/// Lower-case letters and digits, with a dash for anything else between them: a name that every
/// file system takes.
fn folder_name(name: &str) -> String {
    let mut folder = String::new();
    for c in name.chars() {
        if folder.len() >= MAX_FOLDER_CHARS {
            break;
        }
        if c.is_ascii_alphanumeric() {
            folder.push(c.to_ascii_lowercase());
        } else if !folder.is_empty() && !folder.ends_with('-') {
            folder.push('-');
        }
    }
    folder.truncate(folder.trim_end_matches('-').len());
    // Windows keeps these for devices.
    let device = matches!(folder.as_str(), "con" | "prn" | "aux" | "nul")
        || (folder.len() == 4
            && (folder.starts_with("com") || folder.starts_with("lpt"))
            && folder.ends_with(|c: char| c.is_ascii_digit()));
    if folder.is_empty() {
        "world".into()
    } else if device {
        folder + "-world"
    } else {
        folder
    }
}

/// Moves the world in the folder `id` of `worlds` into the folder `deleted`, and says where it
/// is now. Nothing is erased, and nothing that is there already is replaced.
///
/// # Errors
/// If `id` is not the name of a folder of a world directly inside `worlds`, if the world is open,
/// or if it cannot be moved. The world is then where it was.
pub fn delete_world(worlds: &Path, id: &OsStr, deleted: &Path) -> Result<PathBuf> {
    let refuse = |why: &str| {
        Err(Error::Storage(format!(
            "{} {why}",
            worlds.join(id).display()
        )))
    };
    // One plain name: no `..`, no path and nothing absolute, which would lead elsewhere.
    let mut parts = Path::new(id).components();
    let plain = matches!(parts.next(), Some(Component::Normal(part)) if part == id);
    if !plain || parts.next().is_some() {
        return refuse("is not the folder of a world");
    }
    let folder = worlds.join(id);
    let found = fs::symlink_metadata(&folder).map_err(|source| io_error(&folder, source))?;
    if found.is_symlink() {
        return refuse("is a link. Remove it yourself, if that is what you want");
    }
    let file = folder.join(FILE_NAME);
    let is_world = fs::symlink_metadata(&file).is_ok_and(|file| file.is_file());
    if !found.is_dir() || !is_world {
        return refuse("is not the folder of a world");
    }
    let lock = lock_if_there(&folder)?;

    fs::create_dir_all(deleted).map_err(|source| io_error(deleted, source))?;
    let mut free = (1..MOST_NUMBERS).map(|number| deleted.join(numbered(id, number)));
    let taken = |path: &Path| match fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(error) => error.kind() != ErrorKind::NotFound,
    };
    let Some(to) = free.find(|path| !taken(path)) else {
        return refuse("cannot be moved: there is no free name for it");
    };
    // Windows does not move a folder with an open file in it. Elsewhere the lock stays until the
    // world is gone, so that nobody opens it meanwhile.
    let lock = (!cfg!(windows)).then_some(lock);
    let moved = fs::rename(&folder, &to);
    drop(lock);
    match moved {
        Ok(()) => Ok(to),
        Err(error) => Err(Error::Storage(format!(
            "{} cannot be moved to {}: {error}",
            folder.display(),
            to.display()
        ))),
    }
}

/// Holds the world's lock, if it has one, or says that the world is open.
fn lock_if_there(folder: &Path) -> Result<Option<File>> {
    let path = folder.join(LOCK_NAME);
    let file = match File::options().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(&path, source)),
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Err(Error::Storage(format!(
            "{} is open: close the game that plays it",
            folder.display()
        ))),
        // A file system without locks.
        Err(TryLockError::Error(source)) if source.kind() == ErrorKind::Unsupported => {
            Ok(Some(file))
        }
        Err(TryLockError::Error(source)) => Err(io_error(&path, source)),
    }
}

fn io_error(path: &Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_have_names_that_every_system_takes() {
        for (name, folder) in [
            ("New World", "new-world"),
            ("  My   World!  ", "my-world"),
            ("../../etc", "etc"),
            ("a/b\\c:d", "a-b-c-d"),
            ("Ærø", "r"),
            ("...", "world"),
            ("", "world"),
            ("CON", "con-world"),
            ("com7", "com7-world"),
            ("comet", "comet"),
        ] {
            assert_eq!(folder_name(name), folder, "{name:?}");
        }
        assert_eq!(folder_name(&"x".repeat(100)).len(), MAX_FOLDER_CHARS);
        assert_eq!(folder_name(&"x ".repeat(100)).len(), MAX_FOLDER_CHARS - 1);
    }
}
