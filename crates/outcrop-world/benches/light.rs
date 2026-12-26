//! Light: whole columns, and the edits that cost the most. The worlds are made here, so that this
//! crate need not know the terrain generator; `cargo xtask bench flythrough` lights real terrain.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use outcrop_types::{BlockPos, BlockState, ColumnPos, MAX_Y, MIN_Y};
use outcrop_world::{LightUpdater, light_column};

#[path = "../tests/common/mod.rs"]
mod common;
use common::{Island, blocks, state};

const HERE: ColumnPos = ColumnPos::new(0, 0);

fn square() -> impl Iterator<Item = ColumnPos> {
    (0..9).map(|i| ColumnPos::new(i % 3 - 1, i / 3 - 1))
}

/// 3×3 columns with a block for every position.
fn island(block: impl Fn(BlockPos) -> BlockState) -> Island {
    let mut island = Island::new(square(), 0);
    for y in MIN_Y..MAX_Y {
        for z in -32..64 {
            for x in -32..64 {
                let pos = BlockPos::new(x, y, z);
                let state = block(pos);
                if !state.is_air() {
                    island.set(pos, state);
                }
            }
        }
    }
    for column in island.0.values_mut() {
        for section in &mut column.sections {
            std::sync::Arc::make_mut(section).compact();
        }
    }
    island.light_all();
    island
}

/// Whole numbers that wander between -1 and 1.
fn wave(at: i32, length: f64) -> f64 {
    (f64::from(at) * std::f64::consts::TAU / length).sin()
}

fn hill(x: i32, z: i32) -> i32 {
    70 + (18.0 * wave(x, 71.0) + 14.0 * wave(z + x / 2, 47.0)) as i32
}

fn is_cave(BlockPos { x, y, z }: BlockPos) -> bool {
    wave(x + y, 37.0) + wave(y * 2 + z, 41.0) + wave(z - x, 29.0) > 1.3
}

fn whole_columns(c: &mut Criterion) {
    let [air, stone, water, leaves, lantern] =
        ["air", "stone", "water", "leaves", "lantern"].map(state);
    let mut group = c.benchmark_group("light_column");
    let hills = |pos: BlockPos| match pos.y - hill(pos.x, pos.z) {
        ..=0 if is_cave(pos) => air,
        ..=0 => stone,
        _ if pos.y <= 64 => water,
        _ => air,
    };
    // Trees close to each other, caves with a light every few blocks, and all of the height.
    let busy = |pos: BlockPos| {
        let BlockPos { x, y, z } = pos;
        let lamp = x % 9 == 0 && y % 7 == 0 && z % 8 == 0;
        match y - 250 - hill(x, z) {
            ..=0 if is_cave(pos) => {
                if lamp {
                    lantern
                } else {
                    air
                }
            }
            ..=0 => stone,
            5..=9 if (x + y + z) % 5 != 0 && x.rem_euclid(9) < 7 => leaves,
            _ => air,
        }
    };
    let worlds: [(&str, Island); 2] = [("hills and caves", island(hills)), ("busy", island(busy))];
    for (name, island) in worlds {
        let around = island.around(HERE);
        group.bench_function(name, |b| {
            b.iter(|| light_column(black_box(&around.each_ref()), blocks()));
        });
    }
}

/// Puts a block and takes it away again, and gives the time of each.
fn edit(c: &mut Criterion, name: &str, island: &Island, pos: BlockPos, there: &str) {
    let mut group = c.benchmark_group(name);
    let mut updater = LightUpdater::default();
    let mut changed = vec![];
    let states = [island.get(pos), state(there)];
    for (step, [from, to]) in [("put", states), ("take back", [states[1], states[0]])] {
        let mut island = island.clone();
        let mut change = |old, new| {
            island.set(pos, new);
            // As if a client had it all: whatever changes has to be copied.
            let shared = island.clone();
            let start = std::time::Instant::now();
            updater.block_changed(&mut island, blocks(), pos, old, new);
            let time = start.elapsed();
            updater.take_changed(&mut changed);
            changed.clear();
            drop(shared);
            time
        };
        if step == "take back" {
            change(to, from);
        }
        group.bench_function(step, |b| {
            b.iter_custom(|n| {
                (0..n)
                    .map(|_| {
                        let time = change(from, to);
                        change(to, from);
                        time
                    })
                    .sum()
            });
        });
    }
}

fn edits(c: &mut Criterion) {
    let [air, stone] = ["air", "stone"].map(state);
    // On the corner of eight sections, so that all eight change.
    let corner = BlockPos::new(0, 32, 0);
    let cavern = |high: i32| {
        island(move |pos| {
            let inside = (-20..20).contains(&pos.x)
                && (32 - high..32 + high).contains(&pos.y)
                && (-20..20).contains(&pos.z);
            if inside { air } else { stone }
        })
    };
    edit(c, "torch in a room", &cavern(4), corner, "torchlike");
    edit(
        c,
        "torch in a dark cavern",
        &cavern(20),
        corner,
        "torchlike",
    );

    // From the top of the world to the bottom: one block wide, and as wide as light can get.
    let shaft = |middle: i32, radius: i32| {
        island(move |BlockPos { x, y, z }| {
            let inside = (x - middle).abs().max((z - middle).abs()) <= radius;
            if inside && y < MAX_Y - 1 && y > MIN_Y {
                air
            } else {
                stone
            }
        })
    };
    let top = |middle| BlockPos::new(middle, MAX_Y - 1, middle);
    edit(c, "narrow shaft", &shaft(16, 0), top(16), "air");
    edit(c, "shaft of 9 by 9", &shaft(16, 4), top(16), "air");
    edit(c, "hollow world", &shaft(16, 15), top(16), "air");
    // The same on the corner of four columns, and so in four times as many sections.
    edit(
        c,
        "shaft of 9 by 9 on a corner",
        &shaft(0, 4),
        top(0),
        "air",
    );
    edit(c, "hollow world on a corner", &shaft(0, 15), top(0), "air");
    // Nothing to light.
    edit(
        c,
        "digging in the dark",
        &shaft(16, 0),
        BlockPos::new(3, 20, 3),
        "air",
    );
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(std::time::Duration::from_millis(500))
        .measurement_time(std::time::Duration::from_secs(1))
        .sample_size(20);
    targets = whole_columns, edits
}
criterion_main!(benches);
