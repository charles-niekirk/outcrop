//! A world that was not closed, as a crash or a power cut leaves it.
//!
//! A file of its own with one test, as that test starts a process. Until the new process has
//! loaded its program it shares every open file, and so every lock: worlds that other tests had
//! just closed would seem to be open still.

mod common;

use std::path::Path;
use std::process::Command;

use common::content;
use outcrop_save::{Problem, RedbStore, create_world_folder, list_worlds};

/// Set for the process that plays the part of a game that crashes: the world it has open then.
const CRASH: &str = "OUTCROP_TEST_CRASH";

fn open(folder: &Path) -> RedbStore {
    RedbStore::open(folder, &content()).unwrap()
}

/// The test runs itself once more, in a process that ends with the world open. A copy of an open
/// world would not do, as Windows lets nobody read one.
#[test]
fn a_world_that_was_not_closed_is_listed() {
    if let Some(folder) = std::env::var_os(CRASH) {
        let _held = open(Path::new(&folder));
        // Closes nothing.
        std::process::exit(0);
    }
    let dir = tempfile::tempdir().unwrap();
    let worlds = dir.path().join("worlds");
    let folder = create_world_folder(&worlds, "crashed").unwrap();
    drop(open(&folder));
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_world_that_was_not_closed_is_listed"])
        .env(CRASH, &folder)
        .status()
        .unwrap();
    assert!(status.success(), "{status}");

    let file = folder.join(outcrop_save::FILE_NAME);
    let before = std::fs::read(&file).unwrap();
    let list = list_worlds(&worlds).unwrap();
    assert!(
        std::fs::read(&file).unwrap() == before,
        "listing repairs nothing"
    );
    assert_eq!(list[0].problem, Some(Problem::NotClosed), "{:?}", list[0]);
    // Playing it repairs it.
    drop(open(&folder));
    let list = list_worlds(&worlds).unwrap();
    assert_eq!(
        (list[0].problem.clone(), list[0].name()),
        (None, "crashed".into())
    );
}
