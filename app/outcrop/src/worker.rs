//! The thread that does what the menus must not wait for: reading the list of worlds, opening,
//! closing and deleting them, and saving the settings. One thing at a time and in the order asked,
//! so that a world is closed before anything else happens to it.

use std::{
    ffi::OsString,
    hash::{BuildHasher, RandomState},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread::JoinHandle,
};

use anyhow::{Context as _, Result};
use outcrop_client::{Settings, SettingsFile, ViewDistance};
use outcrop_content::Content;
use outcrop_save::WorldEntry;
use outcrop_types::GameMode;

use crate::game::{Leaving, NEW_WORLD, Setup};

/// Where the game keeps things.
#[derive(Clone, Debug)]
pub struct Folders {
    /// One folder per world.
    pub worlds: PathBuf,
    /// Where deleted worlds go.
    pub deleted: PathBuf,
    /// Of the settings file.
    pub config: PathBuf,
}

impl Folders {
    /// Everything below `data`, as `--data` asks for.
    pub fn below(data: &std::path::Path) -> Self {
        Self {
            worlds: data.join("worlds"),
            deleted: data.join("deleted-worlds"),
            config: data.to_owned(),
        }
    }

    /// Where the system keeps such things.
    pub fn of_the_system() -> Result<Self> {
        // Not keeping them without saying so would lose what the player does.
        let lost = "the system does not say where to keep worlds: give --data DIR";
        let data = outcrop_save::data_dir().context(lost)?;
        Ok(Self {
            config: outcrop_save::config_dir().context(lost)?,
            ..Self::below(&data)
        })
    }
}

/// Which world to open for playing.
pub enum Which {
    New {
        name: String,
        seed: String,
        survival: bool,
    },
    Existing(PathBuf),
}

pub enum Task {
    List,
    Open {
        which: Which,
        view: ViewDistance,
    },
    /// With `answer`, [`Done::Closed`] follows. Without, a failure is only logged.
    Close {
        leaving: Box<Leaving>,
        answer: bool,
    },
    Delete(OsString),
    Save(Settings),
}

pub enum Done {
    Listed(Result<Vec<WorldEntry>>),
    Opened(Result<Box<Setup>>),
    Closed(Result<()>),
    /// Where the world is now.
    Deleted(Result<PathBuf>),
    /// Only said if it failed.
    NotSaved(String),
}

/// What the thread works with.
pub struct Tools {
    pub packs: Vec<PathBuf>,
    pub content: Arc<Content>,
    pub folders: Folders,
    pub file: SettingsFile,
}

pub struct Worker {
    tasks: Option<Sender<Task>>,
    done: Receiver<Done>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(tools: Tools) -> Result<Self> {
        let (tasks, waiting) = mpsc::channel();
        let (answers, done) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("menu".into())
            .spawn(move || work(&tools, &waiting, &answers))
            .context("cannot start a thread")?;
        Ok(Self {
            tasks: Some(tasks),
            done,
            thread: Some(thread),
        })
    }

    pub fn ask(&self, task: Task) {
        let sent = self.tasks.as_ref().map(|tasks| tasks.send(task));
        if !matches!(sent, Some(Ok(()))) {
            tracing::error!("the thread for worlds is gone");
        }
    }

    /// The next answer, if one has come.
    pub fn answer(&self) -> Option<Done> {
        self.done.try_recv().ok()
    }

    /// Finishes everything that was asked for and ends the thread. Returns the answers that were
    /// not taken.
    pub fn finish(&mut self) -> Vec<Done> {
        self.tasks = None;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the thread for worlds has crashed");
        }
        std::iter::from_fn(|| self.answer()).collect()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.finish();
    }
}

fn work(tools: &Tools, tasks: &Receiver<Task>, answers: &Sender<Done>) {
    for task in tasks {
        let done = match task {
            Task::List => Done::Listed(
                outcrop_save::list_worlds(&tools.folders.worlds).map_err(anyhow::Error::from),
            ),
            Task::Open { which, view } => Done::Opened(open(tools, which, view).map(Box::new)),
            Task::Close { leaving, answer } => {
                let closed = leaving.close();
                if !answer {
                    if let Err(error) = closed {
                        tracing::error!("a world was not closed properly: {error:#}");
                    }
                    continue;
                }
                Done::Closed(closed)
            }
            Task::Delete(id) => {
                let Folders {
                    worlds, deleted, ..
                } = &tools.folders;
                let moved = outcrop_save::delete_world(worlds, &id, deleted);
                Done::Deleted(moved.map_err(anyhow::Error::from))
            }
            Task::Save(settings) => match tools.file.save(&settings) {
                Ok(()) => continue,
                Err(error) => {
                    let file = tools.file.path().display();
                    tracing::warn!("the settings cannot be saved to {file}: {error}");
                    Done::NotSaved(format!("{file}: {error}"))
                }
            },
        };
        // Nobody may be there to hear it, as when the game ends.
        let _ = answers.send(done);
    }
}

fn open(tools: &Tools, which: Which, view: ViewDistance) -> Result<Setup> {
    let content = Arc::clone(&tools.content);
    let setup = |seed| Setup::with_content(tools.packs.clone(), content, seed, view);
    match which {
        Which::Existing(folder) => {
            // Opening would make an empty world in place of one that has gone.
            std::fs::metadata(folder.join(outcrop_save::FILE_NAME))
                .with_context(|| format!("cannot open the world in {}", folder.display()))?;
            // A world that is there brings its own seed. One that never got so far as to say
            // which gets the one that the game has always started with.
            let mut setup = setup(1)?;
            setup.keep_in(&folder, None)?;
            Ok(setup)
        }
        Which::New {
            name,
            seed,
            survival,
        } => {
            let name = match name.trim() {
                "" => NEW_WORLD,
                name => name,
            };
            let seed = seed_from(&seed);
            let mut setup = setup(seed)?;
            setup.name = name.to_owned();
            setup.mode = if survival {
                GameMode::Survival
            } else {
                GameMode::Creative
            };
            let folder = outcrop_save::create_world_folder(&tools.folders.worlds, name)?;
            if let Err(error) = setup.keep_in(&folder, Some(seed)) {
                // Only if nothing is in it.
                let _ = std::fs::remove_dir(&folder);
                return Err(error);
            }
            Ok(setup)
        }
    }
}

/// The seed that was typed: a number as it is, any other text as a number made from it, and a
/// random one for nothing. The same text always gives the same world.
pub fn seed_from(text: &str) -> u64 {
    let text = text.trim();
    if text.is_empty() {
        return RandomState::new().hash_one(std::time::SystemTime::now());
    }
    if let Ok(seed) = text.parse::<u64>() {
        return seed;
    }
    if let Ok(seed) = text.parse::<i64>() {
        return seed.cast_unsigned();
    }
    // FNV-1a, which is the same everywhere and for ever.
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_is_a_number_or_made_from_the_text() {
        assert_eq!(seed_from(" 42 "), 42);
        assert_eq!(seed_from("18446744073709551615"), u64::MAX);
        assert_eq!(seed_from("-1"), u64::MAX);
        assert_eq!(seed_from("glacier"), seed_from("glacier "));
        assert_ne!(seed_from("glacier"), seed_from("Glacier"));
        assert_eq!(seed_from("a"), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(seed_from(""), seed_from(""));
    }
}
