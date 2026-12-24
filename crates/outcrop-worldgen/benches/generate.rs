//! Time per column on one core. The budget is 4 ms.
//!
//! Every iteration makes a column that was not made before, so the cache never helps.

use std::cell::Cell;
use std::hint::black_box;
use std::path::Path;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use outcrop_content::Content;
use outcrop_protocol::ColumnGenerator;
use outcrop_types::ColumnPos;
use outcrop_worldgen::TerrainGenerator;

fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

/// Columns far apart, so that a sample mixes sea, plains and mountains.
fn mixed(c: &mut Criterion) {
    let generator = TerrainGenerator::new(1, content()).expect("the base pack has all blocks");
    let next = Cell::new(0);
    c.bench_function("column/mixed", |b| {
        b.iter(|| {
            let i = next.get();
            next.set(i + 1);
            // Odd strides over a wide square: a column never comes back while it is cached.
            let pos = ColumnPos::new((i * 97) % 1024 - 512, i / 1024 * 7 + (i * 331) % 509);
            black_box(generator.generate(pos))
        });
    });
}

/// The most expensive kind: a mountain range full of overhangs.
fn mountains(c: &mut Criterion) {
    let content = content();
    let mut group = c.benchmark_group("column");
    group.bench_function("mountains", |b| {
        b.iter_batched(
            || TerrainGenerator::new(1, Arc::clone(&content)).expect("has all blocks"),
            |generator| {
                let column = generator.generate(black_box(ColumnPos::new(38, 35)));
                // The generator is returned so that dropping it is not measured.
                (generator, column)
            },
            criterion::BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn cached(c: &mut Criterion) {
    let generator = TerrainGenerator::new(1, content()).expect("the base pack has all blocks");
    c.bench_function("column/cached", |b| {
        b.iter(|| black_box(generator.generate(black_box(ColumnPos::new(3, 4)))));
    });
}

/// Once per new world. Seed 3 starts in the sea.
fn spawn(c: &mut Criterion) {
    let content = content();
    c.bench_function("spawn_point", |b| {
        b.iter_batched(
            || TerrainGenerator::new(3, Arc::clone(&content)).expect("has all blocks"),
            |generator| (generator.spawn_point(), generator),
            criterion::BatchSize::SmallInput,
        );
    });
}

criterion_group!(benches, mixed, mountains, cached, spawn);
criterion_main!(benches);
