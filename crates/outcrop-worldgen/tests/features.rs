//! Trees, plants and ruins as the game gets them: the same in every order, and out of the way of
//! whoever starts there. What they look like and that none is cut is tested in `features`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use outcrop_content::Content;
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{ColumnPos, SECTION_SIZE};
use outcrop_world::Column;
use outcrop_worldgen::TerrainGenerator;
use proptest::prelude::*;

fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

const EDGE: i32 = 9;

/// Makes a square of columns, each once, in this order and with so many threads.
fn area(
    content: &Arc<Content>,
    seed: u64,
    first: ColumnPos,
    order: &[usize],
    threads: usize,
) -> Vec<Column> {
    let generator = TerrainGenerator::new(seed, Arc::clone(content)).unwrap();
    let next = AtomicUsize::new(0);
    let mut made: Vec<_> = thread::scope(|scope| {
        let work = || {
            let mut made = Vec::new();
            while let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
                let (x, z) = (i as i32 % EDGE, i as i32 / EDGE);
                made.push((i, generator.generate(first.offset(x, z))));
            }
            made
        };
        let threads: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        let made = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap());
        made.collect()
    });
    made.sort_by_key(|(i, _)| *i);
    made.into_iter().map(|(_, column)| column).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    /// Whole columns are compared, which is stricter than their hashes.
    #[test]
    fn order_and_threads_do_not_matter_to_what_stands_there(
        seed in prop_oneof![Just(1_u64), any::<u64>()],
        (x, z) in (-45..45, -45..45),
        order in Just((0..(EDGE * EDGE) as usize).collect::<Vec<_>>()).prop_shuffle(),
        threads in 1_usize..9,
    ) {
        let content = content();
        let first = ColumnPos::new(x, z);
        let in_a_row: Vec<_> = (0..order.len()).collect();
        let expected = area(&content, seed, first, &in_a_row, 1);
        let got = area(&content, seed, first, &order, threads);
        for (got, expected) in got.iter().zip(&expected) {
            prop_assert!(got == expected, "{:?} with {threads} threads", got.pos);
        }
    }
}

/// Without the guard in `spawn_in` eight of these seeds start in a tree, under one, or beside a
/// boulder.
#[test]
fn nobody_starts_in_a_tree() {
    let content = content();
    for seed in 0..24 {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        let spawn = generator.spawn_point();
        let column = generator.generate(spawn.column());
        let edge = SECTION_SIZE - 1;
        assert!((1..edge).contains(&spawn.x.rem_euclid(SECTION_SIZE)));
        assert!((1..edge).contains(&spawn.z.rem_euclid(SECTION_SIZE)));
        for (dx, dz) in (-1..=1).flat_map(|z| (-1..=1).map(move |x| (x, z))) {
            let height = column.height(spawn.x + dx, spawn.z + dz);
            assert_eq!(height, spawn.y, "seed {seed}: not free around {spawn:?}");
        }
        assert!(column.get(spawn).is_air(), "seed {seed}: {spawn:?}");
    }
}
