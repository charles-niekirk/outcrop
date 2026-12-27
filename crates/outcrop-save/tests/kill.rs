//! A game that is killed while it saves leaves a world that opens, with each save all there or
//! not at all: the time, where the player stood and the blocks.
//!
//! The test runs itself again as a child, which saves batch after batch and says which are on the
//! disk. Half of the kills come at a moment that it cannot know of. For the other half it stops
//! in the middle of a write and says so, so that they are inside one on any machine.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use glam::DVec3;
use outcrop_protocol::{PlayerData, WorldMeta, WorldStore};
use outcrop_save::RedbStore;
use outcrop_save::testing::{self, Faults};
use outcrop_types::{BlockPos, ColumnPos, GameMode, WorldTime};
use outcrop_world::Column;

use common::{column, content};

/// Set for the child: the folder of the world.
const WORLD: &str = "OUTCROP_KILL_TEST_WORLD";
/// Set for the child that is to stop inside a write: in which write or sync of redb.
const STOP_AT: &str = "OUTCROP_KILL_TEST_STOP_AT";
/// Every other one inside a write.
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

/// And so do the time and the player.
fn meta(number: u32) -> WorldMeta {
    WorldMeta {
        name: "Ledge".into(),
        seed: 1,
        time: WorldTime(u64::from(number)),
        spawn: DVec3::new(0.5, 80.0, 0.5),
        game_mode: GameMode::Creative,
        generator_version: 1,
    }
}

fn player(number: u32) -> PlayerData {
    PlayerData::new(DVec3::new(f64::from(number), 70.0, 0.0), 0.0, 0.0)
}

fn say(line: std::fmt::Arguments<'_>) {
    // Not `println!`: the parent reads it while the child runs.
    let mut out = std::io::stdout();
    writeln!(out, "{line}").unwrap();
    out.flush().unwrap();
}

/// The child. Does nothing when the tests run as usual.
#[test]
fn child_saves_until_killed() {
    let Some(world) = std::env::var_os(WORLD) else {
        return;
    };
    let faults = Faults::default();
    let mut store = testing::open(Path::new(&world), &content(), &faults).unwrap();
    let first = last_batch(&mut store).map_or(1, |number| number + 1);
    if let Ok(count) = std::env::var(STOP_AT) {
        faults.at_write(count.parse().unwrap(), || {
            say(format_args!("inside"));
            // Killed long before this. A parent that is gone does not leave a child behind.
            std::thread::sleep(Duration::from_secs(60));
            std::process::abort();
        });
    }
    for number in first.. {
        say(format_args!("saving {number}"));
        let players = [("Player".to_owned(), player(number))];
        store
            .save_together(&meta(number), &players, &batch(number))
            .unwrap();
        say(format_args!("saved {number}"));
        assert!(number < first + 2000, "nobody killed this");
    }
}

/// Which batch the world holds, having checked that it holds all of it and nothing else.
fn last_batch(store: &mut RedbStore) -> Option<u32> {
    let mut found = Vec::new();
    for pos in positions() {
        found.push(store.load_column(pos).unwrap());
    }
    let number = found[0].as_ref().map(|c| c.height(-3 * 32, 0) as u32);
    assert_eq!(store.load_meta().unwrap(), number.map(meta), "the time");
    assert_eq!(
        store.load_player("Player").unwrap(),
        number.map(player),
        "the player"
    );
    let Some(number) = number else {
        assert!(found.iter().all(Option::is_none), "half a batch");
        return None;
    };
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

fn spawn(world: &Path, stop_at: Option<u32>) -> (Child, BufReader<ChildStdout>) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "child_saves_until_killed", "--nocapture"])
        .env(WORLD, world)
        .env_remove(STOP_AT)
        .stdout(Stdio::piped());
    if let Some(count) = stop_at {
        command.env(STOP_AT, count.to_string());
    }
    let mut child = command.spawn().unwrap();
    let out = BufReader::new(child.stdout.take().unwrap());
    (child, out)
}

/// What the child has said.
#[derive(Default)]
struct Said {
    /// The last batch that it began to write, and the last that it says is on the disk.
    saving: Option<u32>,
    saved: Option<u32>,
    inside: bool,
}

impl Said {
    /// Reads until a line says what `until` looks for, or the child is gone.
    fn read(&mut self, out: &mut BufReader<ChildStdout>, until: impl Fn(&Self) -> bool) {
        let mut line = String::new();
        while !until(self) && out.read_line(&mut line).unwrap() > 0 {
            // The test harness writes its own lines around these.
            let text = line.trim_end();
            let number = |word: &str| text.rsplit_once(word)?.1.parse().ok();
            self.saving = number("saving ").or(self.saving);
            self.saved = number("saved ").or(self.saved);
            self.inside |= text.ends_with("inside");
            line.clear();
        }
    }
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
        let (mut child, mut out) = spawn(dir.path(), None);
        std::thread::sleep(Duration::from_millis(pick(i + 100, 150)));
        child.kill().unwrap();
        child.wait().unwrap();
        let mut said = Said::default();
        said.read(&mut out, |_| false);
        let mut store = RedbStore::open(dir.path(), &content()).unwrap();
        assert!(last_batch(&mut store) >= said.saved, "kill {i}");
    }

    // One world, killed again and again while it saves.
    let dir = tempfile::tempdir().unwrap();
    let mut held = None;
    let mut undone = 0;
    for i in 0..KILLS {
        // The first write, and ever later ones.
        let stop_at = (i % 2 == 0).then_some(1 + i / 2 * 3);
        let (mut child, mut out) = spawn(dir.path(), stop_at);
        let mut said = Said::default();
        match stop_at {
            Some(_) => {
                said.read(&mut out, |said| said.inside);
                assert!(said.inside, "kill {i}: the child never got there");
            }
            None => {
                said.read(&mut out, |said| said.saving.is_some());
                std::thread::sleep(Duration::from_micros(pick(i, 40_000)));
            }
        }
        child.kill().unwrap();
        let status = child.wait().unwrap();
        assert!(!status.success(), "the child ended on its own: {status}");
        said.read(&mut out, |_| false);
        let saved = said.saved.or(held);

        let mut store = RedbStore::open(dir.path(), &content())
            .unwrap_or_else(|error| panic!("kill {i}: {error}"));
        let found = last_batch(&mut store);
        // All that was said to be saved, and at most the batch after it.
        assert!(found >= saved, "kill {i}: {found:?} after {saved:?}");
        assert!(
            found <= Some(saved.unwrap_or(0) + 1),
            "kill {i}: {found:?} after {saved:?}"
        );
        if stop_at.is_some() && found < said.saving {
            undone += 1;
        }
        held = found;
    }
    assert!(held > Some(0), "nothing was ever saved");
    // Kills inside a write have left the batch before it.
    assert!(undone > 0, "no write was ever cut off");
    println!(
        "{undone} of {} writes that were cut off are undone",
        KILLS / 2
    );
}
