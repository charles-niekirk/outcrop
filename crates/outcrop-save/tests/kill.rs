//! A game that is killed while it saves leaves a world that opens, with each batch all there or
//! not at all.
//!
//! The test runs itself again as a child, which saves batch after batch and says which are on the
//! disk, and kills it at a moment that it cannot know of.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use outcrop_protocol::WorldStore;
use outcrop_save::RedbStore;
use outcrop_types::{BlockPos, ColumnPos};
use outcrop_world::Column;

use common::{column, content};

/// Set for the child: the folder of the world.
const WORLD: &str = "OUTCROP_KILL_TEST_WORLD";
const KILLS: u32 = 20;
/// And kills around the moment at which a world is made.
const EARLY_KILLS: u32 = 6;
const BATCH: i32 = 24;

fn positions() -> impl Iterator<Item = ColumnPos> {
    (0..BATCH).map(|i| ColumnPos::new(i % 6 - 3, i / 6))
}

/// Every column of a batch says which batch it is of, in its heights and in its blocks.
fn batch(number: u32) -> Vec<Arc<Column>> {
    positions()
        .map(|pos| {
            let mut column = column(&content(), pos, number);
            column.heights_mut()[0] = number as i16;
            Arc::new(column)
        })
        .collect()
}

/// The child. Does nothing when the tests run as usual.
#[test]
fn child_saves_until_killed() {
    let Some(world) = std::env::var_os(WORLD) else {
        return;
    };
    let mut store = RedbStore::open(Path::new(&world), &content()).unwrap();
    let first = last_batch(&mut store).map_or(1, |number| number + 1);
    let mut out = std::io::stdout();
    for number in first.. {
        // Not `println!`: the parent reads it while the child runs.
        writeln!(out, "saving").unwrap();
        out.flush().unwrap();
        store.save_columns(&batch(number)).unwrap();
        writeln!(out, "saved {number}").unwrap();
        out.flush().unwrap();
        // A parent that is gone does not leave a child behind that saves for ever.
        assert!(number < first + 2000, "nobody killed this");
    }
}

/// Which batch the world holds, having checked that it holds it in full.
fn last_batch(store: &mut RedbStore) -> Option<u32> {
    let mut found = Vec::new();
    for pos in positions() {
        found.push(store.load_column(pos).unwrap());
    }
    let number = found[0].as_ref().map(|c| c.height(-3 * 32, 0) as u32)?;
    let expected = batch(number);
    for (found, expected) in found.iter().zip(&expected) {
        let found = found.as_ref().expect("half a batch");
        let origin = found.pos.section(0).origin();
        assert_eq!(found.height(origin.x, origin.z) as u32, number);
        for y in -128..64 {
            for i in 0..32 {
                let at = BlockPos::new(origin.x + i, y, origin.z + (i * 7 + y).rem_euclid(32));
                assert_eq!(found.get(at), expected.get(at), "a block of batch {number}");
            }
        }
    }
    Some(number)
}

fn spawn(world: &Path) -> (Child, BufReader<ChildStdout>) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_saves_until_killed", "--nocapture"])
        .env(WORLD, world)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = BufReader::new(child.stdout.take().unwrap());
    (child, out)
}

/// The number of the last batch that the child says is on the disk, reading until it says
/// `until`.
fn read_until(out: &mut BufReader<ChildStdout>, until: Option<&str>) -> Option<u32> {
    let mut saved = None;
    let mut line = String::new();
    while out.read_line(&mut line).unwrap() > 0 {
        // The test harness writes its own lines around these.
        let text = line.trim_end();
        if let Some((_, number)) = text.rsplit_once("saved ") {
            saved = number.parse().ok().or(saved);
        }
        if until.is_some_and(|until| text.ends_with(until)) {
            break;
        }
        line.clear();
    }
    saved
}

/// A number that is different for every `n`, below `below`.
fn pick(n: u32, below: u64) -> u64 {
    u64::from(n)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .rotate_left(17)
        % below
}

#[test]
fn a_killed_game_leaves_a_world_with_whole_batches() {
    // While the world is made, and while the first batch is written.
    for i in 0..EARLY_KILLS {
        let dir = tempfile::tempdir().unwrap();
        let (mut child, mut out) = spawn(dir.path());
        std::thread::sleep(Duration::from_millis(pick(i + 100, 150)));
        child.kill().unwrap();
        child.wait().unwrap();
        let saved = read_until(&mut out, None);
        let mut store = RedbStore::open(dir.path(), &content()).unwrap();
        assert!(last_batch(&mut store) >= saved, "kill {i}");
    }

    // One world, killed again and again while it saves.
    let dir = tempfile::tempdir().unwrap();
    let mut held = None;
    for i in 0..KILLS {
        let (mut child, mut out) = spawn(dir.path());
        // The first batch of this child is being written after this.
        read_until(&mut out, Some("saving"));
        std::thread::sleep(Duration::from_micros(pick(i, 40_000)));
        child.kill().unwrap();
        let status = child.wait().unwrap();
        assert!(!status.success(), "the child ended on its own: {status}");
        let saved = read_until(&mut out, None).or(held);

        let mut store = RedbStore::open(dir.path(), &content())
            .unwrap_or_else(|error| panic!("kill {i}: {error}"));
        let found = last_batch(&mut store);
        // All that was said to be saved, and at most the batch after it.
        assert!(found >= saved, "kill {i}: {found:?} after {saved:?}");
        assert!(
            found <= Some(saved.unwrap_or(0) + 1),
            "kill {i}: {found:?} after {saved:?}"
        );
        held = found;
    }
    assert!(held > Some(0), "nothing was ever saved");
}
