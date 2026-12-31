//! What goes into a world comes out of it again, and damage is said to be damage.

mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use glam::DVec3;
use outcrop_content::Content;
use outcrop_protocol::{MAX_HEALTH, PlayerData, PlayerItems, PlayerVitals, WorldMeta, WorldStore};
use outcrop_save::{FILE_NAME, FORMAT, MAX_COLUMN_BYTES, RedbStore};
use outcrop_types::{
    BiomeId, BlockPos, BlockState, ColumnPos, Error, GameMode, ItemId, ItemStack, MAX_Y, MIN_Y,
    Result, SECTION_VOLUME, SECTIONS_PER_COLUMN, WorldTime,
};
use outcrop_world::{Column, ColumnStage, Pending, PendingFall, PendingItem, PendingTick, Section};
use proptest::prelude::*;
use redb::{Database, TableDefinition};

use common::{base_pack, column, content};

const BLOCKS: TableDefinition<u16, &str> = TableDefinition::new("blocks");
const BIOMES: TableDefinition<u8, &str> = TableDefinition::new("biomes");
const ITEMS: TableDefinition<u16, &str> = TableDefinition::new("items");
const COLUMNS: TableDefinition<(i32, i32), &[u8]> = TableDefinition::new("columns");
const DAMAGED: TableDefinition<(i32, i32), &[u8]> = TableDefinition::new("damaged");
const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const PLAYERS: TableDefinition<&str, &[u8]> = TableDefinition::new("players");
const DAMAGED_PLAYERS: TableDefinition<&str, &[u8]> = TableDefinition::new("damaged_players");

fn open(dir: &Path) -> RedbStore {
    RedbStore::open(dir, &content()).unwrap()
}

fn meta() -> WorldMeta {
    WorldMeta {
        name: "Ledge".into(),
        seed: u64::MAX - 3,
        time: WorldTime(123_456_789),
        spawn: DVec3::new(0.5, 80.0, -7.5),
        game_mode: GameMode::Creative,
        generator_version: 3,
    }
}

/// The blocks, heights and biomes of `a` are those of `b`. Light is not saved.
fn assert_saved(a: &Column, b: &Column) {
    assert_eq!(a.pos, b.pos);
    assert_eq!(a.stage, b.stage.min(ColumnStage::Features));
    for i in 0..SECTIONS_PER_COLUMN {
        assert!(a.sections[i] == b.sections[i], "section {i} of {:?}", a.pos);
    }
    let origin = a.pos.section(0).origin();
    for (x, z) in (0..32).flat_map(|x| (0..32).map(move |z| (x, z))) {
        let (x, z) = (origin.x + x, origin.z + z);
        assert_eq!(a.height(x, z), b.height(x, z));
        assert_eq!(a.biome(x, z), b.biome(x, z));
    }
}

/// `column` with the heights that its blocks give it, as they are worked out again for a world
/// whose numbers have moved.
fn with_heights(content: &Content, mut column: Column) -> Column {
    column.recompute_heights(|state| content.blocks.props(state).light_filter > 0);
    column
}

#[test]
fn a_new_world_is_empty_and_keeps_what_it_is_given() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("worlds/a world");
    let mut store = open(&folder);
    assert!(folder.join(FILE_NAME).is_file());
    assert_eq!(store.load_meta().unwrap(), None);
    assert_eq!(store.load_column(ColumnPos::new(0, 0)).unwrap(), None);
    assert_eq!(store.saved_columns().unwrap(), []);
    assert_eq!(store.load_player("Player").unwrap(), None);

    let positions = [
        ColumnPos::new(0, 0),
        ColumnPos::new(-1, 7),
        ColumnPos::new(i32::MIN >> 5, i32::MAX >> 5),
    ];
    let columns: Vec<_> = (positions.iter())
        .map(|&pos| Arc::new(column(&content(), pos, 9)))
        .collect();
    let player = PlayerData::new(DVec3::new(-3.25, 70.0, 1.0e7), 1.5, -0.25);
    store.save_meta(&meta()).unwrap();
    store.save_columns(&columns).unwrap();
    store.save_columns(&[]).unwrap();
    store.save_player("Player", &player).unwrap();
    assert!(store.save_player(&"x".repeat(1000), &player).is_err());

    // Also after closing and opening.
    for _ in 0..2 {
        assert_eq!(store.load_meta().unwrap(), Some(meta()));
        assert_eq!(store.load_player("Player").unwrap(), Some(player));
        assert_eq!(store.load_player("Other").unwrap(), None);
        let mut saved = store.saved_columns().unwrap();
        saved.sort_by_key(|pos| pos.x);
        let mut expected = positions.to_vec();
        expected.sort_by_key(|pos| pos.x);
        assert_eq!(saved, expected);
        for column in &columns {
            assert_saved(&store.load_column(column.pos).unwrap().unwrap(), column);
        }
        drop(store);
        store = open(&folder);
    }
}

#[test]
fn lit_columns_are_saved_without_light() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(dir.path());
    let pos = ColumnPos::new(2, 2);
    let mut lit = column(&content(), pos, 1);
    lit.stage = ColumnStage::Lit;
    lit.light = std::array::from_fn(|_| Arc::default());
    store.save_columns(&[Arc::new(lit.clone())]).unwrap();
    let loaded = store.load_column(pos).unwrap().unwrap();
    assert_eq!(loaded.stage, ColumnStage::Features);
    assert_saved(&loaded, &lit);
}

#[test]
fn a_world_can_be_open_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let _first = open(dir.path());
    let second = RedbStore::open(dir.path(), &content());
    let message = second.map(drop).unwrap_err().to_string();
    assert!(message.contains("open already"), "{message}");
}

/// A pack with blocks of its own, one of which sorts before all of the base pack, so that every
/// number moves.
fn more_blocks(dir: &Path) -> Arc<Content> {
    let data = dir.join("data/blocks");
    fs::create_dir_all(&data).unwrap();
    let blocks = r#"{ "aardvark_stone": (hardness: 1.0), "mystery": (hardness: 1.0) }"#;
    fs::write(data.join("more.ron"), blocks).unwrap();
    fs::create_dir_all(dir.join("textures")).unwrap();
    Content::load(&[base_pack(), dir.to_owned()]).unwrap()
}

#[test]
fn blocks_keep_their_names_when_content_changes() {
    let dir = tempfile::tempdir().unwrap();
    let pack = tempfile::tempdir().unwrap();
    let more = more_blocks(pack.path());
    let base = content();
    let pos = ColumnPos::new(0, 0);
    let at = |x: i32| BlockPos::new(x, 100, 3);
    let state = |content: &Content, name: &str| content.blocks.state(name).unwrap();

    // Numbers of the base pack first, then more blocks, then without them again.
    let mut store = RedbStore::open(dir.path(), &base).unwrap();
    let mut old = Column::empty(pos);
    old.stage = ColumnStage::Features;
    old.set(at(0), state(&base, "stone"));
    store.save_columns(&[Arc::new(old)]).unwrap();
    drop(store);

    let mut store = RedbStore::open(dir.path(), &more).unwrap();
    let mut saved = store.load_column(pos).unwrap().unwrap();
    assert_ne!(state(&base, "stone"), state(&more, "stone"));
    assert_eq!(saved.get(at(0)), state(&more, "stone"));
    // What was saved says that nothing is there.
    assert_eq!(saved.height(0, 3), 101);
    for (x, name) in [
        (1, "mystery"),
        (2, "mystery"),
        (3, "aardvark_stone"),
        (4, "log[axis=x]"),
    ] {
        saved.set(at(x), state(&more, name));
    }
    // Uniform, and with more than a palette can hold.
    saved.sections[0] = Arc::new(Section::uniform(state(&more, "mystery")));
    let many: [BlockState; SECTION_VOLUME] =
        std::array::from_fn(|i| BlockState((i % more.blocks.len()) as u16));
    saved.sections[1] = Arc::new(Section::from_blocks(&many));
    store.save_columns(&[Arc::new(saved.clone())]).unwrap();
    drop(store);

    let placeholder = base.blocks.placeholder();
    assert!(!placeholder.is_air());
    let mut store = RedbStore::open(dir.path(), &base).unwrap();
    let mut without = store.load_column(pos).unwrap().unwrap();
    assert_eq!(without.get(at(0)), state(&base, "stone"));
    assert_eq!(without.get(at(1)), placeholder);
    assert_eq!(without.get(at(2)), placeholder);
    assert_eq!(without.get(at(3)), placeholder);
    assert_eq!(without.get(at(4)), state(&base, "log[axis=x]"));
    assert_eq!(without.sections[0].as_uniform(), Some(placeholder));
    // The player replaces one of them, and it is saved twice without the pack.
    without.set(at(2), state(&base, "sand"));
    for _ in 0..2 {
        store.save_columns(&[Arc::new(without.clone())]).unwrap();
    }
    drop(store);

    let mut store = RedbStore::open(dir.path(), &more).unwrap();
    let back = store.load_column(pos).unwrap().unwrap();
    assert_eq!(back.get(at(0)), state(&more, "stone"));
    assert_eq!(back.get(at(1)), state(&more, "mystery"));
    assert_eq!(back.get(at(2)), state(&more, "sand"));
    assert_eq!(back.get(at(3)), state(&more, "aardvark_stone"));
    assert_eq!(back.sections[0].as_uniform(), Some(state(&more, "mystery")));
    let mut expected = saved;
    expected.set(at(2), state(&more, "sand"));
    assert_saved(&back, &with_heights(&more, expected));
}

/// Gives a name in a table of the world another, as if the pack had said so.
fn rename<K>(dir: &Path, table: TableDefinition<K, &str>, from: &str, to: &str)
where
    K: redb::Key + for<'a> redb::Value<SelfType<'a> = K> + 'static,
{
    let db = Database::open(dir.join(FILE_NAME)).unwrap();
    let transaction = db.begin_write().unwrap();
    let mut table = transaction.open_table(table).unwrap();
    let number = (redb::ReadableTable::iter(&table).unwrap())
        .map(|entry| entry.unwrap())
        .find(|(_, name)| name.value() == from)
        .map(|(number, _)| number.value())
        .unwrap();
    table.insert(number, to).unwrap();
    drop(table);
    transaction.commit().unwrap();
}

#[test]
fn a_property_that_no_pack_has_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let content = content();
    let state = |name: &str| content.blocks.state(name).unwrap();
    let pos = ColumnPos::new(0, 0);
    let at = BlockPos::new(1, 100, 3);
    let mut store = open(dir.path());
    let mut column = Column::empty(pos);
    column.stage = ColumnStage::Features;
    column.set(at, state("log[axis=x]"));
    store.save_columns(&[Arc::new(column)]).unwrap();
    drop(store);

    // As a world of a pack in which logs could also be wet.
    rename(dir.path(), BLOCKS, "log[axis=x]", "log[axis=x,wet=yes]");
    let mut store = open(dir.path());
    let mut without = store.load_column(pos).unwrap().unwrap();
    assert_eq!(without.get(at), state("log"));
    without.set(BlockPos::new(2, 100, 3), state("stone"));
    store.save_columns(&[Arc::new(without)]).unwrap();
    drop(store);

    // With that pack again, it is what it was.
    rename(dir.path(), BLOCKS, "log[axis=x,wet=yes]", "log[axis=x]");
    let back = open(dir.path()).load_column(pos).unwrap().unwrap();
    assert_eq!(back.get(at), state("log[axis=x]"));
    assert_eq!(back.get(BlockPos::new(2, 100, 3)), state("stone"));
}

/// Worlds from before water had levels hold plain `water`, which is a source.
#[test]
fn water_from_before_it_had_levels_is_a_source() {
    let dir = tempfile::tempdir().unwrap();
    let content = content();
    let state = |name: &str| content.blocks.state(name).unwrap();
    let pos = ColumnPos::new(0, 0);
    let at = BlockPos::new(1, 100, 3);
    let mut store = open(dir.path());
    let mut column = Column::empty(pos);
    column.stage = ColumnStage::Features;
    column.sections[2] = Arc::new(Section::uniform(state("water[level=0]")));
    column.set(at, state("water[level=0]"));
    store.save_columns(&[Arc::new(column.clone())]).unwrap();
    drop(store);

    rename(dir.path(), BLOCKS, "water[level=0]", "water");
    // Also when it has been saved again since.
    for _ in 0..2 {
        let mut store = open(dir.path());
        let back = store.load_column(pos).unwrap().unwrap();
        assert_eq!(back.get(at), state("water[level=0]"));
        assert_saved(&back, &with_heights(&content, column.clone()));
        store.save_columns(&[Arc::new(back)]).unwrap();
    }
}

/// Stairs from before they had corners stand where they stood, and are straight. That they join is
/// for the server to say, once something next to them changes.
#[test]
fn stairs_from_before_they_had_corners_are_straight() {
    let dir = tempfile::tempdir().unwrap();
    let content = content();
    let state = |name: &str| content.blocks.state(name).unwrap();
    let pos = ColumnPos::new(0, 0);
    let old = "cobble_stairs[facing=west,half=top]";
    let new = "cobble_stairs[facing=west,half=top,corner=straight]";
    assert_eq!(content.blocks.name(state(old)), new);
    // They would bend each other.
    let north = "cobble_stairs[facing=north,half=top,corner=straight]";
    let places = [
        (BlockPos::new(1, 100, 3), new),
        (BlockPos::new(1, 100, 4), north),
    ];
    let mut store = open(dir.path());
    let mut column = Column::empty(pos);
    column.stage = ColumnStage::Features;
    for (at, name) in places {
        column.set(at, state(name));
    }
    store.save_columns(&[Arc::new(column.clone())]).unwrap();
    drop(store);

    rename(dir.path(), BLOCKS, new, old);
    rename(
        dir.path(),
        BLOCKS,
        north,
        "cobble_stairs[facing=north,half=top]",
    );
    // Also when it has been saved again since.
    for _ in 0..2 {
        let mut store = open(dir.path());
        let back = store.load_column(pos).unwrap().unwrap();
        for (at, name) in places {
            assert_eq!(back.get(at), state(name));
        }
        assert_saved(&back, &with_heights(&content, column.clone()));
        store.save_columns(&[Arc::new(back)]).unwrap();
    }
}

/// Changes a table of a world behind the store's back.
fn tamper<K: redb::Key + 'static>(
    dir: &Path,
    table: TableDefinition<K, &[u8]>,
    key: K::SelfType<'_>,
    value: &[u8],
) {
    let db = Database::open(dir.join(FILE_NAME)).unwrap();
    let transaction = db.begin_write().unwrap();
    let mut open = transaction.open_table(table).unwrap();
    open.insert(key, value).unwrap();
    drop(open);
    transaction.commit().unwrap();
}

fn too_new<T>(result: Result<T>) -> bool {
    matches!(result, Err(Error::SaveTooNew { found, supported }) if found > supported)
}

fn corrupt<T>(result: Result<T>) -> bool {
    matches!(result, Err(Error::CorruptSave(_)))
}

#[test]
fn newer_formats_are_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let pos = ColumnPos::new(1, -1);
    let mut store = open(dir.path());
    store
        .save_columns(&[Arc::new(column(&content(), pos, 0))])
        .unwrap();
    store.save_meta(&meta()).unwrap();
    drop(store);

    // A value of a newer version, in a file of this one.
    tamper(dir.path(), COLUMNS, (1, -1), &[5, 0, 0]);
    tamper(dir.path(), META, "world", &[2]);
    tamper(dir.path(), PLAYERS, "Player", &[4]);
    let mut store = open(dir.path());
    assert!(too_new(store.load_player("Player")));
    assert!(too_new(store.load_column(pos)));
    assert!(too_new(store.load_meta()));
    drop(store);

    tamper(dir.path(), META, "format", &(FORMAT + 1).to_le_bytes());
    assert!(too_new(RedbStore::open(dir.path(), &content())));
}

#[test]
fn damaged_values_are_refused_and_kept_aside() {
    let dir = tempfile::tempdir().unwrap();
    let pos = ColumnPos::new(0, 0);
    let mut store = open(dir.path());
    let good = column(&content(), pos, 0);
    store.save_columns(&[Arc::new(good.clone())]).unwrap();
    store.save_meta(&meta()).unwrap();
    drop(store);

    let value = {
        let db = Database::open(dir.path().join(FILE_NAME)).unwrap();
        let read = redb::ReadableDatabase::begin_read(&db).unwrap();
        let table = read.open_table(COLUMNS).unwrap();
        redb::ReadableTable::get(&table, (0, 0))
            .unwrap()
            .unwrap()
            .value()
            .to_vec()
    };
    // Cut off, a flipped bit, another version, nothing, a frame of nonsense, and a frame that
    // holds a hundred times as much as a column may.
    let mut flipped = value.clone();
    flipped[value.len() / 2] ^= 4;
    let framed_as = |version, raw: &[u8]| {
        let mut value = vec![version];
        value.extend(zstd::bulk::compress(raw, 3).unwrap());
        value
    };
    let framed = |raw: &[u8]| framed_as(1, raw);
    // An empty column of version 2, up to what is pending in it.
    let empty = [
        &[2][..],
        &[1, 0, 0].repeat(SECTIONS_PER_COLUMN),
        &[0x80, 8],
        &[0; 1024],
        &[0x80, 8],
        &[0; 1024],
    ]
    .concat();
    let pending = |raw: &[u8]| framed_as(2, &[&empty[..], raw].concat());
    let fall = |position: [f64; 3], speed: f64| {
        let numbers = [position[0], position[1], position[2], speed];
        let numbers = numbers.into_iter().flat_map(f64::to_le_bytes);
        [0, 0, 1, 0].into_iter().chain(numbers).collect::<Vec<_>>()
    };
    let on_ground = |raw: &[u8]| framed_as(4, &[&empty[..], &[0; 3], raw].concat());
    let lie = |position: [f64; 3], speed: f64, [item, count]: [u8; 2]| {
        let numbers = [position[0], position[1], position[2], 0.0, speed, 0.0];
        let numbers = numbers.into_iter().flat_map(f64::to_le_bytes);
        let stack = [1, item, count, 0].into_iter();
        stack.chain(numbers).chain([100]).collect::<Vec<_>>()
    };
    let lies = on_ground(&lie([1.0, 2.0, 3.0], 0.0, [1, 1]));
    tamper(dir.path(), COLUMNS, (0, 0), &lies);
    assert!(open(dir.path()).load_column(pos).unwrap().is_some());
    // The bytes above are right, so that the ones below fail for what is wrong with them.
    // A block may also be on its way through the highest and the lowest place there is.
    let (top, bottom) = (f64::from(MAX_Y) - 1.0, f64::from(MIN_Y) - 1e-7);
    for good in [
        vec![0; 3],
        fall([1.0, 2.0, 3.0], -1.0),
        fall([1.0, top, 3.0], 0.0),
        fall([1.0, bottom, 3.0], -60.0),
    ] {
        tamper(dir.path(), COLUMNS, (0, 0), &pending(&good));
        assert!(open(dir.path()).load_column(pos).unwrap().is_some());
    }
    let bad = [
        value[..value.len() / 2].to_vec(),
        flipped,
        vec![0],
        Vec::new(),
        framed(b"not a column"),
        framed(&vec![0; 100 * MAX_COLUMN_BYTES]),
        // A column with sixteen sections and then a list that claims to be endless.
        framed(&[&[2][..], &[1, 0, 0].repeat(SECTIONS_PER_COLUMN), &[0xFF; 9]].concat()),
        // A list of changed places that claims to be endless, and one outside of the column.
        pending(&[0xFF; 9]),
        pending(&[1, 0x80, 0x80, 0x20, 0, 0]),
        // Falling blocks outside of the column, on each side, nowhere, and infinitely fast.
        pending(&fall([33.0, 2.0, 3.0], 0.0)),
        pending(&fall([1.0, 1e12, 3.0], 0.0)),
        pending(&fall([1.0, f64::from(MAX_Y), 3.0], 0.0)),
        pending(&fall([1.0, f64::from(MIN_Y) - 1.0, 3.0], 0.0)),
        pending(&fall([1.0, -f64::MAX, 3.0], 0.0)),
        pending(&fall([1.0, f64::NAN, 3.0], 0.0)),
        pending(&fall([1.0, 2.0, 3.0], f64::INFINITY)),
        // Without what is pending.
        framed_as(2, &empty),
        // Items outside of the column, that fly nowhere, that are none, and without a name.
        on_ground(&lie([33.0, 2.0, 3.0], 0.0, [1, 1])),
        on_ground(&lie([1.0, f64::NAN, 3.0], 0.0, [1, 1])),
        on_ground(&lie([1.0, 2.0, 3.0], f64::INFINITY, [1, 1])),
        on_ground(&lie([1.0, 2.0, 3.0], 0.0, [1, 0])),
        on_ground(&lie([1.0, 2.0, 3.0], 0.0, [127, 1])),
        on_ground(&[0xFF; 9]),
        framed_as(4, &[&empty[..], &[0; 3]].concat()),
    ];
    for bytes in &bad {
        tamper(dir.path(), COLUMNS, (0, 0), bytes);
        let mut store = open(dir.path());
        assert!(
            corrupt(store.load_column(pos)),
            "{:?}",
            &bytes[..bytes.len().min(20)]
        );
    }
    tamper(dir.path(), META, "world", &[1, 0xFF]);
    let mut store = open(dir.path());
    assert!(corrupt(store.load_meta()));

    // What cannot be read is not thrown away when the column is saved again.
    assert!(corrupt(store.load_column(pos)));
    store.save_columns(&[Arc::new(good.clone())]).unwrap();
    assert_saved(&store.load_column(pos).unwrap().unwrap(), &good);
    drop(store);
    let db = Database::open(dir.path().join(FILE_NAME)).unwrap();
    let read = redb::ReadableDatabase::begin_read(&db).unwrap();
    let table = read.open_table(DAMAGED).unwrap();
    let kept = redb::ReadableTable::get(&table, (0, 0)).unwrap().unwrap();
    assert_eq!(kept.value(), bad[bad.len() - 1]);
}

#[test]
fn a_damaged_player_is_kept_aside() {
    let dir = tempfile::tempdir().unwrap();
    drop(open(dir.path()));
    let bad: &[u8] = &[1, 0xFF];
    tamper(dir.path(), PLAYERS, "Player", bad);
    let mut store = open(dir.path());
    assert!(corrupt(store.load_player("Player")));
    let mut player = PlayerData::new(DVec3::new(1.0, 70.0, 2.0), 0.5, 0.25);
    player.flying = true;
    store.save_player("Player", &player).unwrap();
    assert_eq!(store.load_player("Player").unwrap(), Some(player));
    drop(store);
    let db = Database::open(dir.path().join(FILE_NAME)).unwrap();
    let read = redb::ReadableDatabase::begin_read(&db).unwrap();
    let table = read.open_table(DAMAGED_PLAYERS).unwrap();
    let kept = redb::ReadableTable::get(&table, "Player").unwrap().unwrap();
    assert_eq!(kept.value(), bad);
}

/// Whatever happens to the file: it opens with what was saved, or it says that it is damaged.
#[test]
fn a_damaged_file_never_panics() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(dir.path());
    let columns: Vec<_> = (0..4)
        .map(|i| Arc::new(column(&content(), ColumnPos::new(i, 0), i as u32)))
        .collect();
    // Two commits, as redb can fall back to the one before the last.
    store.save_meta(&meta()).unwrap();
    store.save_columns(&columns).unwrap();
    store.save_meta(&meta()).unwrap();
    drop(store);
    let path = dir.path().join(FILE_NAME);
    let pristine = fs::read(&path).unwrap();
    let used: Vec<usize> = (pristine.iter().enumerate())
        .filter(|(_, byte)| **byte != 0)
        .map(|(i, _)| i)
        .collect();

    let mut state = 1_u64;
    let mut random = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };
    let mut refused = 0;
    let rounds = std::env::var("DAMAGE_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(150);
    for round in 0..rounds {
        let mut bytes = pristine.clone();
        match round % 5 {
            0 => {
                let at = used[random(used.len())];
                bytes[at] ^= 1 << random(8);
            }
            1 => {
                for _ in 0..20 {
                    let at = used[random(used.len())];
                    bytes[at] = random(256) as u8;
                }
            }
            2 => bytes.truncate(random(pristine.len())),
            3 => {
                let at = used[random(used.len())];
                let end = (at + 1 + random(8192)).min(bytes.len());
                bytes[at..end].fill(if round % 2 == 0 { 0 } else { 0xFF });
            }
            _ => bytes = (0..random(20_000)).map(|_| random(256) as u8).collect(),
        }
        fs::write(&path, &bytes).unwrap();
        let outcome = RedbStore::open(dir.path(), &content()).and_then(|mut store| {
            let found = store.load_meta()?;
            assert!(found.is_none_or(|found| found == meta()), "round {round}");
            for column in &columns {
                if let Some(found) = store.load_column(column.pos)? {
                    assert_saved(&found, column);
                }
            }
            Ok(())
        });
        match outcome {
            Ok(()) => {}
            Err(Error::CorruptSave(message)) => {
                assert!(!message.contains("panicked"), "round {round}: {message}");
                refused += 1;
            }
            Err(Error::SaveTooNew { .. }) => refused += 1,
            Err(error) => panic!("round {round}: {error}"),
        }
    }
    // Some damage lands where nothing is read, but not most of it.
    assert!(refused > rounds / 3, "{refused}");
}

#[test]
fn an_emptied_file_is_damage_and_an_interrupted_creation_is_not() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(FILE_NAME), b"").unwrap();
    assert!(corrupt(RedbStore::open(dir.path(), &content())));

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("world.redb.new"), b"half a world").unwrap();
    open(dir.path()).save_meta(&meta()).unwrap();
    assert!(!dir.path().join("world.redb.new").exists());
}

/// A column as version 1 wrote it. If this fails, the format has changed, here or in how
/// `outcrop-world` writes a section, and old worlds with it: give it a new version and keep
/// reading this one.
#[rustfmt::skip]
const VERSION_1: &[u8] = &[
    0x01, 0x28, 0xb5, 0x2f, 0xfd, 0x64, 0x38, 0x2b, 0x0d, 0x02, 0x00, 0xc0,
    0x02, 0x01, 0x01, 0x00, 0x02, 0x00, 0x02, 0x80, 0x20, 0x00, 0x02, 0x00,
    0x01, 0x02, 0x00, 0x03, 0x08, 0x80, 0x08, 0xff, 0x01, 0x0d, 0x80, 0x03,
    0x0c, 0x00, 0x8e, 0x41, 0x05, 0x05, 0xa4, 0xab, 0x03, 0x74, 0x39, 0x7d,
    0xf0, 0x8d, 0xe5, 0xb1, 0xdc, 0x9b, 0x8c, 0x71, 0x30, 0xe5, 0xc2, 0x01,
    0xdf, 0x1e, 0xf0, 0x02, 0xe7, 0x9f, 0xba, 0xe7, 0xce, 0x0f, 0xf8, 0x98,
    0x80, 0x1f, 0x20, 0x01, 0x19, 0x7a, 0xcf, 0x41,
];

/// The column of [`VERSION_1`], whose numbers are those of the names in [`VERSION_1_NAMES`].
fn version_1_column() -> Column {
    let content = content();
    let state = |name: &str| content.blocks.state(name).unwrap();
    let mut column = Column::empty(ColumnPos::new(0, 0));
    column.stage = ColumnStage::Features;
    column.sections[0] = Arc::new(Section::uniform(state("stone")));
    column.set(BlockPos::new(1, MIN_Y + 40, 2), state("sand"));
    column.set(BlockPos::new(3, MAX_Y - 1, 4), state("log[axis=z]"));
    column.heights_mut()[5] = -7;
    // It says 3 in one place and 0 in all others, which was never the number of a biome.
    column.biomes_mut().fill(BiomeId::UNKNOWN);
    column
}

const VERSION_1_NAMES: [&str; 4] = ["air", "stone", "sand", "log[axis=z]"];

/// Opens a world of an earlier format that holds `value`, and returns the column in it. Formats
/// before the third had no table of biomes.
fn from_an_old_world(format: u32, biomes: Option<&[&str]>, value: &[u8]) -> Column {
    let dir = tempfile::tempdir().unwrap();
    // A world whose table holds the names above, under their numbers.
    drop(open(dir.path()));
    {
        let db = Database::open(dir.path().join(FILE_NAME)).unwrap();
        let transaction = db.begin_write().unwrap();
        transaction.delete_table(BLOCKS).unwrap();
        let mut table = transaction.open_table(BLOCKS).unwrap();
        for (number, name) in VERSION_1_NAMES.iter().enumerate() {
            table.insert(number as u16, *name).unwrap();
        }
        drop(table);
        transaction.delete_table(BIOMES).unwrap();
        if let Some(names) = biomes {
            let mut table = transaction.open_table(BIOMES).unwrap();
            for (number, name) in names.iter().enumerate() {
                table.insert(number as u8, *name).unwrap();
            }
        }
        transaction.delete_table(ITEMS).unwrap();
        if format >= 4 {
            let mut table = transaction.open_table(ITEMS).unwrap();
            for (number, name) in VERSION_4_ITEMS.iter().enumerate() {
                table.insert(number as u16, *name).unwrap();
            }
        }
        transaction.commit().unwrap();
    }
    tamper(dir.path(), COLUMNS, (0, 0), value);
    tamper(dir.path(), META, "format", &format.to_le_bytes());
    let mut store = open(dir.path());
    let loaded = store.load_column(ColumnPos::new(0, 0)).unwrap();
    loaded.unwrap()
}

#[test]
fn the_first_format_still_reads() {
    let loaded = from_an_old_world(1, None, VERSION_1);
    // The table lacks most of the names, so the heights of the file are not taken.
    let expected = with_heights(&content(), version_1_column());
    assert_saved(&loaded, &expected);
    assert_eq!(loaded.pending, None);
}

/// The same column as version 2 wrote it, with [`pending`]. See [`VERSION_1`].
#[rustfmt::skip]
const VERSION_2: &[u8] = &[
    0x02, 0x28, 0xb5, 0x2f, 0xfd, 0x64, 0x6b, 0x2b, 0x35, 0x03, 0x00, 0x34,
    0x03, 0x02, 0x01, 0x01, 0x00, 0x02, 0x00, 0x02, 0x80, 0x20, 0x00, 0x02,
    0x00, 0x01, 0x02, 0x00, 0x03, 0x08, 0x80, 0x08, 0xff, 0x01, 0x0d, 0x80,
    0x03, 0x02, 0x00, 0xff, 0xff, 0x1f, 0x02, 0xe3, 0x81, 0x0c, 0x00, 0x01,
    0xa4, 0xfa, 0x07, 0xb0, 0x09, 0x00, 0x01, 0x16, 0x40, 0x10, 0x54, 0x40,
    0x1a, 0x40, 0x0c, 0xc0, 0x10, 0x00, 0x60, 0x60, 0x30, 0x03, 0x5c, 0x8c,
    0x07, 0xd5, 0x2c, 0x1c, 0x83, 0xca, 0x0a, 0x48, 0xac, 0x0e, 0xd0, 0x95,
    0xf4, 0xc1, 0x07, 0x96, 0x77, 0x73, 0x2f, 0x31, 0xc6, 0xc1, 0xf4, 0x0a,
    0x07, 0xfc, 0x70, 0xc0, 0x0b, 0x9c, 0x7f, 0xea, 0x9e, 0x3b, 0x3f, 0xe0,
    0x63, 0x02, 0x7e, 0x80, 0x04, 0x5f, 0xd2, 0x9d, 0x13,
];

#[test]
fn the_second_format_still_reads() {
    let loaded = from_an_old_world(2, None, VERSION_2);
    assert_saved(&loaded, &with_heights(&content(), version_1_column()));
    let sand = content().blocks.state("sand").unwrap();
    assert_eq!(loaded.pending, Some(Arc::new(pending(loaded.pos, sand))));
}

/// The same column as version 3 wrote it, with biomes. See [`VERSION_1`].
#[rustfmt::skip]
const VERSION_3: &[u8] = &[
    0x03, 0x28, 0xb5, 0x2f, 0xfd, 0x64, 0x3b, 0x2b, 0x55, 0x04, 0x00, 0x94,
    0x03, 0x02, 0x01, 0x01, 0x00, 0x02, 0x00, 0x02, 0x80, 0x20, 0x00, 0x02,
    0x00, 0x01, 0x02, 0x00, 0x03, 0x08, 0x80, 0x08, 0xff, 0x01, 0x0d, 0x80,
    0x01, 0x02, 0xff, 0x00, 0x01, 0x02, 0xff, 0x00, 0x01, 0x02, 0xff, 0x00,
    0x01, 0x02, 0xff, 0x00, 0x01, 0x02, 0xff, 0x00, 0x01, 0x02, 0xff, 0x00,
    0x01, 0x02, 0xff, 0x00, 0x01, 0x02, 0xff, 0x00, 0x00, 0x00, 0x29, 0x20,
    0xb0, 0xc3, 0xd4, 0xb3, 0x01, 0x8d, 0x34, 0xd7, 0x30, 0x8d, 0x34, 0xd7,
    0xb0, 0x8d, 0x34, 0xd7, 0x30, 0x8d, 0x34, 0xd7, 0xb0, 0x46, 0x34, 0xd7,
    0xb0, 0x46, 0x36, 0xd7, 0xb0, 0x46, 0x34, 0xd7, 0xb0, 0x46, 0x9a, 0xd3,
    0xb0, 0x46, 0x9a, 0xdb, 0xb0, 0x46, 0x9a, 0xa3, 0x86, 0x61, 0x8d, 0xd4,
    0xe1, 0x78, 0xe9, 0x8f, 0x1f, 0xa4, 0x77, 0xeb, 0x97, 0x18, 0xe3, 0xd2,
    0x2b, 0x9c, 0xf7, 0xc3, 0x01, 0x2f, 0x90, 0xff, 0xf4, 0xb9, 0xf3, 0xe3,
    0x63, 0x02, 0x7e, 0x81, 0x04, 0x32, 0x9f, 0x6c, 0xda,
];

const VERSION_3_BIOMES: [&str; 3] = ["ocean", "gone", "desert"];

#[test]
fn the_third_format_still_reads() {
    let loaded = from_an_old_world(3, Some(&VERSION_3_BIOMES), VERSION_3);
    let content = content();
    let biome = |name: &str| content.biomes.id(name).unwrap();
    let mut expected = version_1_column();
    // By rows: the names of the table in turn, and then a biome that was not known.
    for (i, out) in expected.biomes_mut().iter_mut().enumerate() {
        *out = match i / 32 % 4 {
            0 => biome("ocean"),
            2 => biome("desert"),
            _ => BiomeId::UNKNOWN,
        };
    }
    assert_saved(&loaded, &with_heights(&content, expected));
}

/// A biome of a pack that is not there reads as unknown, and what the generator says instead does
/// not take its place in the file.
#[test]
fn biomes_keep_their_names_when_content_changes() {
    let dir = tempfile::tempdir().unwrap();
    let content = content();
    let biome = |name: &str| content.biomes.id(name).unwrap();
    let pos = ColumnPos::new(4, -4);
    let mut column = column(&content, pos, 2);
    column.biomes_mut().fill(biome("plains"));
    column.biomes_mut()[7] = biome("ocean");
    column.biomes_mut()[8] = BiomeId::UNKNOWN;
    let mut store = open(dir.path());
    store.save_columns(&[Arc::new(column.clone())]).unwrap();
    drop(store);

    rename(dir.path(), BIOMES, "plains", "moor");
    // The place that had none has one once it was saved with what the generator says.
    for unknown in [1023, 1022] {
        let mut store = open(dir.path());
        let mut without = store.load_column(pos).unwrap().unwrap();
        assert_eq!(without.biomes()[7], biome("ocean"));
        let is_unknown = |biome: &&BiomeId| **biome == BiomeId::UNKNOWN;
        assert_eq!(without.biomes().iter().filter(is_unknown).count(), unknown);
        for biome in without.biomes_mut() {
            if *biome == BiomeId::UNKNOWN {
                *biome = BiomeId(0);
            }
        }
        store.save_columns(&[Arc::new(without)]).unwrap();
    }

    rename(dir.path(), BIOMES, "plains", "heath");
    rename(dir.path(), BIOMES, "moor", "plains");
    let back = open(dir.path()).load_column(pos).unwrap().unwrap();
    column.biomes_mut()[8] = BiomeId(0);
    assert_saved(&back, &column);
}

/// Something of everything that can be pending.
fn pending(pos: ColumnPos, state: BlockState) -> Pending {
    let origin = pos.section(0).origin();
    let at = |x, y, z| BlockPos::new(origin.x + x, y, origin.z + z);
    let tick = |pos, delay, priority| PendingTick {
        pos,
        delay,
        priority,
    };
    Pending {
        changed: vec![at(0, MIN_Y, 0), at(31, MAX_Y - 1, 31)],
        ticks: vec![tick(at(3, 64, 7), 0, 1), tick(at(4, -1, 9), 1200, 0)],
        falling: vec![PendingFall {
            state,
            position: at(5, 80, 6).min_corner() + DVec3::new(0.5, 0.25, 0.5),
            speed: -3.5,
        }],
        items: Vec::new(),
    }
}

fn stack(name: &str, count: u8, damage: u16) -> ItemStack {
    let item = content().items.id(name).unwrap();
    let stack = ItemStack::new(item, count).unwrap();
    ItemStack { damage, ..stack }
}

/// Two kinds of items on the ground, one of them in flight above the world.
fn items(pos: ColumnPos) -> Vec<PendingItem> {
    let origin = pos.section(0).origin().min_corner();
    vec![
        PendingItem {
            stack: stack("sand", 12, 0),
            position: DVec3::new(origin.x + 5.25, 70.0, origin.z + 31.5),
            velocity: DVec3::ZERO,
            left: 5999,
        },
        PendingItem {
            stack: stack("iron_axe", 1, 77),
            position: DVec3::new(origin.x + 0.5, f64::from(MAX_Y) + 900.5, origin.z + 0.5),
            velocity: DVec3::new(1.0, -20.5, 0.25),
            left: 1,
        },
    ]
}

/// Something in the first and the last slot of each kind.
fn carried() -> PlayerItems {
    let mut items = PlayerItems::default();
    (items.hotbar[0], items.hotbar[8]) = (Some(stack("stone", 64, 0)), Some(stack("coal", 3, 0)));
    (items.main[0], items.main[26]) = (Some(stack("sand", 1, 0)), Some(stack("wood_axe", 1, 9)));
    items.armour[3] = Some(stack("berries", 255, u16::MAX));
    items.cursor = Some(stack("stick", 5, 0));
    items
}

#[test]
fn items_are_saved_with_players_and_columns() {
    let dir = tempfile::tempdir().unwrap();
    let mut player = PlayerData::new(DVec3::new(1.0, 70.0, 2.0), 0.5, 0.25);
    player.items = carried();
    player.held = 8;
    let pos = ColumnPos::new(-3, 7);
    let mut column = column(&content(), pos, 0);
    column.pending = Some(Arc::new(Pending {
        items: items(pos),
        ..Pending::default()
    }));
    let mut store = open(dir.path());
    let players = [("Player".to_owned(), player)];
    (store.save_together(&meta(), &players, &[Arc::new(column.clone())])).unwrap();
    drop(store);
    let mut store = open(dir.path());
    assert_eq!(store.load_player("Player").unwrap(), Some(player));
    let loaded = store.load_column(pos).unwrap().unwrap();
    assert_eq!(loaded.pending, column.pending);
}

/// Items of a pack that is not there cannot be used, and are what they were once it is back.
#[test]
fn items_keep_their_names_when_content_changes() {
    let dir = tempfile::tempdir().unwrap();
    let content = content();
    let mut player = PlayerData::new(DVec3::ZERO, 0.0, 0.0);
    player.items = carried();
    let mut store = open(dir.path());
    store.save_player("Player", &player).unwrap();
    drop(store);

    rename(dir.path(), ITEMS, "stone", "slate");
    rename(dir.path(), ITEMS, "coal", "peat");
    for _ in 0..2 {
        let mut store = open(dir.path());
        let without = store.load_player("Player").unwrap().unwrap();
        let [slate, peat] = [0, 8].map(|slot| without.items.hotbar[slot].unwrap());
        assert_eq!((slate.count.get(), peat.count.get()), (64, 3));
        assert_ne!(slate.item, peat.item);
        assert_eq!(content.items.get(slate.item), None);
        assert_eq!(content.items.get(peat.item), None);
        assert_eq!(without.items.main, player.items.main);
        store.save_player("Player", &without).unwrap();
    }

    // The names that the content has in the meantime are others in the table.
    rename(dir.path(), ITEMS, "stone", "marble");
    rename(dir.path(), ITEMS, "slate", "stone");
    rename(dir.path(), ITEMS, "coal", "lignite");
    rename(dir.path(), ITEMS, "peat", "coal");
    let mut store = open(dir.path());
    assert_eq!(store.load_player("Player").unwrap(), Some(player));

    // An item that was never anywhere is not in the game, so it is not saved.
    let mut odd = player;
    odd.items.cursor = ItemStack::new(ItemId(u16::MAX), 1);
    store.save_player("Player", &odd).unwrap();
    odd.items.cursor = None;
    assert_eq!(store.load_player("Player").unwrap(), Some(odd));
}

/// A world of the format before there were items, with a player in it.
#[test]
fn players_of_the_third_format_carry_nothing() {
    let dir = tempfile::tempdir().unwrap();
    drop(open(dir.path()));
    {
        let db = Database::open(dir.path().join(FILE_NAME)).unwrap();
        let transaction = db.begin_write().unwrap();
        transaction.delete_table(ITEMS).unwrap();
        transaction.commit().unwrap();
    }
    // As version 1 wrote it.
    let mut value = vec![1];
    value.extend([-3.25, 70.0, 1.0e7].into_iter().flat_map(f64::to_le_bytes));
    value.extend([1.5, -0.25].into_iter().flat_map(f32::to_le_bytes));
    value.push(1);
    tamper(dir.path(), PLAYERS, "Player", &value);
    tamper(dir.path(), META, "format", &3_u32.to_le_bytes());

    let mut expected = PlayerData::new(DVec3::new(-3.25, 70.0, 1.0e7), 1.5, -0.25);
    expected.flying = true;
    let mut store = open(dir.path());
    assert_eq!(store.load_player("Player").unwrap(), Some(expected));
    // And can carry something from then on.
    expected.items = carried();
    store.save_player("Player", &expected).unwrap();
    assert_eq!(store.load_player("Player").unwrap(), Some(expected));
}

/// A world of the format before players had health, with one who carries something.
#[test]
fn players_of_the_fourth_format_are_unhurt() {
    let dir = tempfile::tempdir().unwrap();
    drop(open(dir.path()));
    // As version 2 wrote it, with empty pockets and the fourth slot held.
    let mut value = vec![2];
    value.extend([-3.25, 70.0, 12.0].into_iter().flat_map(f64::to_le_bytes));
    value.extend([1.5, -0.25].into_iter().flat_map(f32::to_le_bytes));
    value.push(0);
    // Hotbar, main, armour and the pointer, each slot empty.
    value.extend([0; 9 + 27 + 4 + 1]);
    value.push(3);
    tamper(dir.path(), PLAYERS, "Player", &value);
    tamper(dir.path(), META, "format", &4_u32.to_le_bytes());

    let mut expected = PlayerData::new(DVec3::new(-3.25, 70.0, 12.0), 1.5, -0.25);
    expected.held = 3;
    assert_eq!(expected.vitals.health, MAX_HEALTH);
    let mut store = open(dir.path());
    assert_eq!(store.load_player("Player").unwrap(), Some(expected));
    // And keeps how they are from then on.
    expected.vitals = PlayerVitals {
        health: 7,
        food: 3,
        saturation: 0.5,
        exhaustion: 3.25,
        air: 120,
        burning: 40,
        fallen: 2.5,
    };
    store.save_player("Player", &expected).unwrap();
    drop(store);
    assert_eq!(
        open(dir.path()).load_player("Player").unwrap(),
        Some(expected)
    );
}

#[test]
fn players_of_the_fourth_format_keep_what_they_carried() {
    let dir = tempfile::tempdir().unwrap();
    drop(open(dir.path()));
    {
        let db = Database::open(dir.path().join(FILE_NAME)).unwrap();
        let transaction = db.begin_write().unwrap();
        transaction.delete_table(ITEMS).unwrap();
        let mut table = transaction.open_table(ITEMS).unwrap();
        table.insert(0, "sand").unwrap();
        table.insert(1, "iron_axe").unwrap();
        drop(table);
        transaction.commit().unwrap();
    }
    // As version 2 wrote it: each slot is empty, or has a number, a count and damage.
    let mut value = vec![2];
    value.extend([-3.25, 70.0, 12.0].into_iter().flat_map(f64::to_le_bytes));
    value.extend([1.5, -0.25].into_iter().flat_map(f32::to_le_bytes));
    value.push(0);
    value.extend([1, 0, 12, 0]);
    value.extend([0; 8]);
    value.extend([0; 5]);
    value.extend([1, 1, 1, 77]);
    value.extend([0; 21]);
    // Armour, the pointer and the held slot.
    value.extend([0; 4 + 1]);
    value.push(5);
    tamper(dir.path(), PLAYERS, "Player", &value);
    tamper(dir.path(), META, "format", &4_u32.to_le_bytes());

    let mut expected = PlayerData::new(DVec3::new(-3.25, 70.0, 12.0), 1.5, -0.25);
    expected.items.hotbar[0] = Some(stack("sand", 12, 0));
    expected.items.main[5] = Some(stack("iron_axe", 1, 77));
    expected.held = 5;
    let mut store = open(dir.path());
    assert_eq!(store.load_player("Player").unwrap(), Some(expected));
}

#[test]
fn what_is_pending_is_saved_with_the_column() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = open(dir.path());
    // Also where the coordinates are negative.
    for pos in [ColumnPos::new(0, 0), ColumnPos::new(-3, -900)] {
        let sand = content().blocks.state("sand").unwrap();
        let mut column = column(&content(), pos, 0);
        store.save_columns(&[Arc::new(column.clone())]).unwrap();
        assert_eq!(store.load_column(pos).unwrap().unwrap().pending, None);
        column.pending = Some(Arc::new(pending(pos, sand)));
        store.save_columns(&[Arc::new(column.clone())]).unwrap();
        let loaded = store.load_column(pos).unwrap().unwrap();
        assert_eq!(loaded.pending, column.pending);
        assert_saved(&loaded, &column);
        // And is gone when it is done.
        column.pending = None;
        store.save_columns(&[Arc::new(column)]).unwrap();
        assert_eq!(store.load_column(pos).unwrap().unwrap().pending, None);
    }
}

const VERSION_4_ITEMS: [&str; 3] = ["iron_axe", "gone", "sand"];

/// The same column as version 4 wrote it, with [`pending`] and [`items`]. See [`VERSION_1`].
#[rustfmt::skip]
const VERSION_4: &[u8] = &[
    0x04, 0x28, 0xb5, 0x2f, 0xfd, 0x64, 0xd5, 0x2b, 0x9d, 0x04, 0x00, 0x34,
    0x05, 0x02, 0x01, 0x01, 0x00, 0x02, 0x00, 0x02, 0x80, 0x20, 0x00, 0x02,
    0x00, 0x01, 0x02, 0x00, 0x03, 0x08, 0x80, 0x08, 0xff, 0x01, 0x0d, 0x80,
    0x08, 0xff, 0xff, 0x02, 0x00, 0xff, 0xff, 0x1f, 0x02, 0xe3, 0x81, 0x0c,
    0x00, 0x01, 0xa4, 0xfa, 0x07, 0xb0, 0x09, 0x00, 0x01, 0x16, 0x40, 0x10,
    0x54, 0x40, 0x1a, 0x40, 0x0c, 0xc0, 0x02, 0x02, 0x0c, 0x15, 0x40, 0x80,
    0x51, 0x40, 0x80, 0x3f, 0x40, 0xef, 0x2e, 0x00, 0x01, 0x4d, 0xe0, 0x3f,
    0x12, 0x94, 0x40, 0x00, 0xf0, 0x3f, 0x80, 0x34, 0xc0, 0xd0, 0x3f, 0x01,
    0x18, 0x00, 0x60, 0x06, 0xb8, 0x33, 0x33, 0x03, 0x30, 0x03, 0x5c, 0x0c,
    0x06, 0x0d, 0xc0, 0x00, 0x32, 0xc0, 0xc5, 0x20, 0x6b, 0x30, 0x30, 0x98,
    0x01, 0x2e, 0xc6, 0x83, 0x6a, 0x16, 0xf6, 0x83, 0x2a, 0xd3, 0x07, 0x3f,
    0x58, 0xde, 0xcd, 0xbd, 0xc4, 0x18, 0x07, 0xd3, 0x2b, 0x1c, 0xf0, 0xc3,
    0x01, 0x2f, 0x70, 0xfe, 0xa9, 0x7b, 0xee, 0xfc, 0x80, 0x8f, 0x09, 0xf8,
    0x01, 0x12, 0x58, 0x0c, 0x0e, 0x3c,
];

#[test]
fn the_fourth_format_still_reads() {
    let loaded = from_an_old_world(4, Some(&VERSION_3_BIOMES), VERSION_4);
    assert_saved(&loaded, &with_heights(&content(), version_1_column()));
    let sand = content().blocks.state("sand").unwrap();
    let expected = Pending {
        items: items(loaded.pos),
        ..pending(loaded.pos, sand)
    };
    assert_eq!(loaded.pending, Some(Arc::new(expected)));
}

/// Any blocks, stored in any of the three ways.
fn section() -> impl Strategy<Value = Arc<Section>> {
    let states = content().blocks.len() as u16;
    let edits = prop::collection::vec((0..SECTION_VOLUME, 0..states), 0..40);
    let uniform = (0..states).prop_map(|s| Arc::new(Section::uniform(BlockState(s))));
    let paletted = edits.prop_map(|edits| {
        let mut blocks = [BlockState::AIR; SECTION_VOLUME];
        for (i, state) in edits {
            blocks[i] = BlockState(state);
        }
        Arc::new(Section::from_blocks(&blocks))
    });
    prop_oneof![uniform, paletted]
}

fn biome() -> impl Strategy<Value = BiomeId> {
    let known = (0..content().biomes.len() as u8).prop_map(BiomeId);
    prop_oneof![9 => known, 1 => Just(BiomeId::UNKNOWN)]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    #[test]
    fn columns_come_back_as_they_went(
        sections in prop::collection::vec(section(), SECTIONS_PER_COLUMN),
        heights in prop::collection::vec(any::<i16>(), 1024),
        biomes in prop::collection::vec(biome(), 1024),
        pos in (-1000..1000, -1000..1000),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = open(dir.path());
        let pos = ColumnPos::new(pos.0, pos.1);
        let mut column = Column::empty(pos);
        column.stage = ColumnStage::Features;
        column.sections = sections.try_into().unwrap();
        column.heights_mut().copy_from_slice(&heights);
        for (out, biome) in column.biomes_mut().iter_mut().zip(biomes) {
            *out = biome;
        }
        store.save_columns(&[Arc::new(column.clone())]).unwrap();
        assert_saved(&store.load_column(pos).unwrap().unwrap(), &column);
    }
}
