//! The list of worlds, and putting one away. Every test has a folder of its own.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::content;
use glam::DVec3;
use outcrop_protocol::{WorldMeta, WorldStore};
use outcrop_save::{FILE_NAME, Problem, RedbStore, create_world_folder, delete_world, list_worlds};
use outcrop_types::{GameMode, WorldTime};

fn open(folder: &Path) -> RedbStore {
    RedbStore::open(folder, &content()).unwrap()
}

/// A world called `name` in a folder of `worlds` named after it, closed again.
fn world(worlds: &Path, name: &str) -> PathBuf {
    let folder = create_world_folder(worlds, name).unwrap();
    let meta = WorldMeta {
        name: name.into(),
        seed: 1,
        time: WorldTime(0),
        spawn: DVec3::ZERO,
        game_mode: GameMode::Creative,
        generator_version: 1,
    };
    open(&folder).save_meta(&meta).unwrap();
    folder
}

fn files(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect();
    found.sort();
    found
}

#[test]
fn a_list_shows_every_world_and_changes_none() {
    let dir = tempfile::tempdir().unwrap();
    let worlds = dir.path().join("worlds");
    assert!(list_worlds(&worlds).unwrap().is_empty(), "no folder yet");

    let first = world(&worlds, "New World");
    let second = world(&worlds, "New World");
    assert_eq!(first, worlds.join("new-world"));
    assert_eq!(second, worlds.join("new-world-2"));
    // Neither a file nor a folder without a world counts.
    fs::write(worlds.join("notes.txt"), "mine").unwrap();
    fs::create_dir(worlds.join("empty")).unwrap();

    let before = [files(&first), files(&second)];
    let list = list_worlds(&worlds).unwrap();
    assert_eq!(list.len(), 2);
    for entry in &list {
        assert_eq!(entry.name(), "New World");
        assert_eq!(entry.problem, None);
        assert_eq!(entry.meta.as_ref().unwrap().seed, 1);
        assert!(entry.bytes > 0 && entry.last_played.is_some());
    }
    assert_eq!([files(&first), files(&second)], before);
}

#[test]
fn a_world_that_cannot_be_read_is_listed_with_why() {
    let dir = tempfile::tempdir().unwrap();
    let worlds = dir.path();
    let damaged = world(worlds, "damaged");
    fs::write(damaged.join(FILE_NAME), b"not a database at all").unwrap();
    let busy = world(worlds, "open");
    let held = open(&busy);

    let list = list_worlds(worlds).unwrap();
    let problem = |id: &str| {
        let entry = list.iter().find(|entry| entry.id == id).unwrap();
        assert_eq!(entry.name(), id, "the folder's name stands in");
        entry.problem.clone().unwrap()
    };
    assert!(matches!(problem("damaged"), Problem::Unreadable(_)));
    assert_eq!(problem("open"), Problem::InUse);
    drop(held);
}

#[test]
fn deleting_moves_the_folder_and_replaces_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let worlds = dir.path().join("worlds");
    let deleted = dir.path().join("deleted-worlds");
    for turn in ["castle", "castle-2", "castle-3"] {
        let folder = world(&worlds, "castle");
        let before = files(&folder);
        let to = delete_world(&worlds, "castle".as_ref(), &deleted).unwrap();
        assert_eq!(to, deleted.join(turn));
        assert!(!folder.exists());
        let after = files(&to);
        assert_eq!(
            before.iter().map(|(_, bytes)| bytes).collect::<Vec<_>>(),
            after.iter().map(|(_, bytes)| bytes).collect::<Vec<_>>()
        );
    }
    assert!(list_worlds(&worlds).unwrap().is_empty());
}

#[test]
fn only_a_world_directly_inside_can_be_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let worlds = dir.path().join("worlds");
    let deleted = dir.path().join("deleted-worlds");
    let outside = dir.path().join("outside");
    world(&outside, "other");
    let inside = world(&worlds, "inside");
    world(&inside, "nested");
    fs::create_dir(worlds.join("empty")).unwrap();
    fs::write(worlds.join("file"), "mine").unwrap();

    let other = outside.join("other");
    let ids = [
        "",
        ".",
        "..",
        "../outside/other",
        "inside/nested",
        "inside/",
        "empty",
        "file",
        "missing",
        other.to_str().unwrap(),
    ];
    for id in ids {
        let error = delete_world(&worlds, id.as_ref(), &deleted);
        assert!(error.is_err(), "{id:?}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&other, worlds.join("link")).unwrap();
        let error = delete_world(&worlds, "link".as_ref(), &deleted).unwrap_err();
        assert!(error.to_string().contains("link"), "{error}");
        fs::remove_file(worlds.join("link")).unwrap();
    }
    assert!(other.join(FILE_NAME).is_file());
    assert!(inside.join(FILE_NAME).is_file());
    assert!(worlds.join("file").is_file() && worlds.join("empty").is_dir());
    assert!(!deleted.exists(), "nothing was moved");
}

#[test]
fn a_world_that_is_open_stays() {
    let dir = tempfile::tempdir().unwrap();
    let worlds = dir.path().join("worlds");
    let folder = world(&worlds, "busy");
    let held = open(&folder);
    let error = delete_world(&worlds, "busy".as_ref(), &dir.path().join("deleted-worlds"));
    let error = error.unwrap_err().to_string();
    assert!(error.contains("open"), "{error}");
    assert!(folder.join(FILE_NAME).is_file());
    drop(held);
}

#[test]
fn a_move_that_fails_leaves_the_world() {
    let dir = tempfile::tempdir().unwrap();
    let worlds = dir.path().join("worlds");
    let folder = world(&worlds, "keep");
    let before = files(&folder);
    // A file where the folder for deleted worlds would go.
    let deleted = dir.path().join("deleted-worlds");
    fs::write(&deleted, "in the way").unwrap();
    assert!(delete_world(&worlds, "keep".as_ref(), &deleted).is_err());
    assert_eq!(files(&folder), before);
    assert_eq!(fs::read(&deleted).unwrap(), b"in the way");

    // Nor into the world itself, which no system allows.
    assert!(delete_world(&worlds, "keep".as_ref(), &folder.join("bin")).is_err());
    assert!(folder.join(FILE_NAME).is_file());
}

/// Set for the process that plays the part of a game that crashes: the world it has open then.
const CRASH: &str = "OUTCROP_TEST_CRASH";

/// As a crash or a power cut leaves it: this test runs itself once more, in a process that ends
/// with the world open. A copy of an open world would not do, as Windows lets nobody read one.
#[test]
fn a_world_that_was_not_closed_is_listed() {
    if let Some(folder) = std::env::var_os(CRASH) {
        let _held = open(Path::new(&folder));
        // Closes nothing.
        std::process::exit(0);
    }
    let dir = tempfile::tempdir().unwrap();
    let worlds = dir.path().join("worlds");
    let folder = world(&worlds, "crashed");
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_world_that_was_not_closed_is_listed"])
        .env(CRASH, &folder)
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    let before = files(&folder);
    let list = list_worlds(&worlds).unwrap();
    assert_eq!(files(&folder), before, "listing repairs nothing");
    assert_eq!(list[0].problem, Some(Problem::NotClosed), "{:?}", list[0]);
    // Playing it repairs it.
    drop(open(&folder));
    let list = list_worlds(&worlds).unwrap();
    assert_eq!(
        (list[0].problem.clone(), list[0].name()),
        (None, "crashed".into())
    );
}
