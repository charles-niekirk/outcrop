//! A disk that fails for a while costs what was written in that time and nothing after it, and
//! what it cannot read is never called damaged.

mod common;

use std::path::Path;
use std::sync::Arc;

use glam::DVec3;
use outcrop_protocol::{PlayerData, WorldStore};
use outcrop_save::RedbStore;
use outcrop_save::testing::{self, Faults};
use outcrop_types::{ColumnPos, Error};
use outcrop_world::Column;

use common::{column, content};

const HERE: ColumnPos = ColumnPos::new(0, 0);
const THERE: ColumnPos = ColumnPos::new(5, -5);

fn on(dir: &Path, faults: &Faults) -> RedbStore {
    testing::open(dir, &content(), faults).unwrap()
}

fn one(pos: ColumnPos, seed: u32) -> [Arc<Column>; 1] {
    [Arc::new(column(&content(), pos, seed))]
}

fn assert_holds(store: &mut RedbStore, pos: ColumnPos, seed: u32) {
    let found = store.load_column(pos).unwrap().unwrap();
    assert!(found.sections == column(&content(), pos, seed).sections);
}

#[test]
fn saving_goes_on_once_the_disk_does() {
    let dir = tempfile::tempdir().unwrap();
    let faults = Faults::default();
    let mut store = on(dir.path(), &faults);
    store.save_columns(&one(HERE, 1)).unwrap();

    faults.fail_writes(true);
    for _ in 0..3 {
        let error = store.save_columns(&one(THERE, 2)).unwrap_err();
        assert!(!matches!(error, Error::CorruptSave(_)), "{error}");
    }
    faults.fail_writes(false);
    store.save_columns(&one(THERE, 3)).unwrap();
    assert_holds(&mut store, HERE, 1);
    assert_holds(&mut store, THERE, 3);

    // One write that fails is made good before the call returns.
    faults.fail_one_write();
    store.save_columns(&one(HERE, 4)).unwrap();
    drop(store);

    let mut store = RedbStore::open(dir.path(), &content()).unwrap();
    assert_holds(&mut store, HERE, 4);
    assert_holds(&mut store, THERE, 3);
}

#[test]
fn what_cannot_be_read_is_not_damaged_and_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let faults = Faults::default();
    let player = PlayerData::new(DVec3::new(1.0, 70.0, 2.0), 0.5, 0.25);
    let mut store = on(dir.path(), &faults);
    store.save_columns(&one(HERE, 1)).unwrap();
    store.save_player("Player", &player).unwrap();

    faults.fail_reads(true);
    faults.fail_writes(true);
    // The error that makes redb give up, so that the next call opens the file anew.
    assert!(store.save_columns(&one(THERE, 2)).is_err());
    faults.fail_writes(false);
    let error = store.load_column(HERE).unwrap_err();
    assert!(
        matches!(error, Error::Io { .. } | Error::Storage(_)),
        "{error}"
    );
    let error = store.load_player("Player").unwrap_err();
    assert!(
        matches!(error, Error::Io { .. } | Error::Storage(_)),
        "{error}"
    );

    faults.fail_reads(false);
    assert_holds(&mut store, HERE, 1);
    assert_eq!(store.load_player("Player").unwrap(), Some(player));
}

#[test]
fn the_world_stays_taken_while_it_is_opened_again() {
    let dir = tempfile::tempdir().unwrap();
    let faults = Faults::default();
    let mut store = on(dir.path(), &faults);
    faults.fail_writes(true);
    assert!(store.save_columns(&one(HERE, 1)).is_err());
    // redb has closed the file, and with it given up its own lock.
    let other = RedbStore::open(dir.path(), &content()).map(drop);
    let message = other.unwrap_err().to_string();
    assert!(message.contains("open already"), "{message}");
    faults.fail_writes(false);
    store.save_columns(&one(HERE, 1)).unwrap();
    drop(store);
    RedbStore::open(dir.path(), &content()).unwrap();
}
