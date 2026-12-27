//! The store on real terrain. Prints what a column takes on disk, and how long the two things
//! take that a player waits for: opening a world, which checks all of it, and closing the game
//! with everything in view changed.

use std::hint::black_box;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use glam::DVec3;
use outcrop_content::Content;
use outcrop_protocol::{ColumnGenerator, PlayerData, WorldMeta, WorldStore};
use outcrop_save::{FILE_NAME, RedbStore};
use outcrop_types::{ColumnPos, GameMode, WorldTime};
use outcrop_world::Column;
use outcrop_worldgen::TerrainGenerator;
use redb::{ReadableDatabase, ReadableTable, TableDefinition};

/// The columns within view distance 16, roughly: a square of 33 by 33.
const RADIUS: i32 = 16;

fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

fn terrain(content: &Arc<Content>, radius: i32) -> Vec<Arc<Column>> {
    let generator = TerrainGenerator::new(1, Arc::clone(content)).expect("a generator");
    (-radius..=radius)
        .flat_map(|z| (-radius..=radius).map(move |x| ColumnPos::new(x, z)))
        .map(|pos| Arc::new(generator.generate(pos)))
        .collect()
}

fn meta() -> WorldMeta {
    WorldMeta {
        name: "Bench".into(),
        seed: 1,
        time: WorldTime(1000),
        spawn: DVec3::new(0.5, 100.0, 0.5),
        game_mode: GameMode::Creative,
        generator_version: 1,
    }
}

/// The bytes of each saved column, smallest first.
fn sizes(dir: &Path) -> Vec<usize> {
    let columns: TableDefinition<(i32, i32), &[u8]> = TableDefinition::new("columns");
    let db = redb::Database::open(dir.join(FILE_NAME)).expect("the world opens");
    let read = db.begin_read().expect("a transaction");
    let table = read.open_table(columns).expect("the table");
    let mut sizes: Vec<usize> = (table.iter().expect("all columns"))
        .map(|entry| entry.expect("a column").1.value().len())
        .collect();
    sizes.sort_unstable();
    sizes
}

/// What happens once in a game, measured once: criterion would repeat it for minutes.
fn once(content: &Arc<Content>, columns: &[Arc<Column>]) {
    let dir = tempfile::tempdir().expect("a folder");
    let mut store = RedbStore::open(dir.path(), content).expect("a new world");
    let player = PlayerData::new(DVec3::new(1.0, 90.0, 2.0), 0.5, 0.1);

    // What stopping the server does with every column in view changed.
    let start = Instant::now();
    store.save_meta(&meta()).expect("saved");
    store.save_player("Player", &player).expect("saved");
    store.save_columns(columns).expect("saved");
    let saved = start.elapsed();
    drop(store);
    let closed = start.elapsed();

    let start = Instant::now();
    let mut store = RedbStore::open(dir.path(), content).expect("the world opens");
    let opened = start.elapsed();
    let start = Instant::now();
    for column in columns {
        black_box(store.load_column(column.pos).expect("loads"));
    }
    let loaded = start.elapsed();
    drop(store);

    let sizes = sizes(dir.path());
    let total: usize = sizes.iter().sum();
    let file = std::fs::metadata(dir.path().join(FILE_NAME)).expect("the file");
    println!("{} columns of real terrain, seed 1", sizes.len());
    println!(
        "  bytes per column: mean {}, median {}, smallest {}, largest {}",
        total / sizes.len(),
        sizes[sizes.len() / 2],
        sizes[0],
        sizes[sizes.len() - 1]
    );
    println!(
        "  file: {} KiB, {} bytes per column",
        file.len() / 1024,
        file.len() / sizes.len() as u64
    );
    println!("  save all {saved:.2?}, and close {closed:.2?}");
    println!("  open again {opened:.2?}, load all {loaded:.2?}");
    large(content, columns);
}

/// A world that has been played in for long: the same columns, many times over, side by side.
fn large(content: &Arc<Content>, columns: &[Arc<Column>]) {
    let dir = tempfile::tempdir().expect("a folder");
    let mut store = RedbStore::open(dir.path(), content).expect("a new world");
    for copy in 0..64 {
        let moved: Vec<_> = columns
            .iter()
            .map(|column| {
                let mut column = Column::clone(column);
                column.pos = column.pos.offset(copy % 8 * 33, copy / 8 * 33);
                Arc::new(column)
            })
            .collect();
        store.save_columns(&moved).expect("saved");
    }
    drop(store);
    let file = std::fs::metadata(dir.path().join(FILE_NAME)).expect("the file");
    let start = Instant::now();
    let mut store = RedbStore::open(dir.path(), content).expect("the world opens");
    let opened = start.elapsed();
    let start = Instant::now();
    store.save_columns(columns).expect("saved");
    drop(store);
    println!(
        "  with {} columns ({} MiB): open {opened:.2?}, save {} and close {:.2?}",
        64 * columns.len(),
        file.len() >> 20,
        columns.len(),
        start.elapsed()
    );
}

fn store(c: &mut Criterion) {
    let content = content();
    let columns = terrain(&content, RADIUS);
    once(&content, &columns);

    let dir = tempfile::tempdir().expect("a folder");
    let mut store = RedbStore::open(dir.path(), &content).expect("a new world");
    let batch = &columns[..64];
    store.save_columns(batch).expect("saved");

    let mut group = c.benchmark_group("store");
    group.sample_size(20);
    group.bench_function("save_64_columns", |b| {
        b.iter(|| store.save_columns(black_box(batch)).expect("saved"));
    });
    let mut positions = batch.iter().map(|column| column.pos).cycle();
    group.bench_function("load_column", |b| {
        b.iter_batched(
            || positions.next().expect("goes round"),
            |pos| store.load_column(pos).expect("loads"),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, store);
criterion_main!(benches);
