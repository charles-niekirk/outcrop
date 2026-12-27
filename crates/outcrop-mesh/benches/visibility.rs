//! Which faces of one section see each other: the budget is 30 µs, and nothing for a section of
//! one block.
//!
//! `connectivity` here includes unpacking the section. The mesh job has that done already, so
//! there it costs less.

#[path = "../tests/common/mod.rs"]
mod common;

use std::hint::black_box;
use std::sync::Arc;

use common::World;
use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use outcrop_mesh::connectivity;
use outcrop_world::Section;

/// How many different landscapes to measure of each kind.
const SEEDS: u32 = 16;

fn visibility(c: &mut Criterion) {
    let content = common::base_content();
    let registry = &content.blocks;
    let stone = registry.state("stone").expect("in the base pack");
    let middle = |world: World| world.section(1, 1, 1).0;
    let many = |scene: &dyn Fn(u32) -> World| -> Vec<Arc<Section>> {
        (0..SEEDS).map(|seed| middle(scene(seed))).collect()
    };
    // Blocks at random, which leaves many small spaces.
    let noise = |seed: u32, share: u32| {
        middle(World::new(|[x, y, z]| {
            let mut h = seed ^ 0x9E37_79B9;
            for c in [x, y, z] {
                h = (h ^ c as u32).wrapping_mul(0x85EB_CA6B).rotate_left(13);
            }
            if (h ^ h >> 16) % 100 < share {
                stone
            } else {
                Default::default()
            }
        }))
    };
    let scenes: [(&str, Vec<Arc<Section>>); 9] = [
        ("air", vec![middle(World::empty())]),
        ("rock", vec![middle(World::new(|_| stone))]),
        ("hills", many(&|seed| common::hills(registry, seed))),
        ("caves", many(&|seed| common::caves(registry, seed))),
        ("sea", many(&|seed| common::sea(registry, seed))),
        ("checkerboard", vec![middle(common::checkerboard(registry))]),
        ("noise_30", (0..4).map(|seed| noise(seed, 30)).collect()),
        ("noise_50", (0..4).map(|seed| noise(seed, 50)).collect()),
        ("noise_70", (0..4).map(|seed| noise(seed, 70)).collect()),
    ];

    let mut group = c.benchmark_group("connectivity");
    for (name, sections) in &scenes {
        // A different section each time, as in a real world.
        let mut next = sections.iter().cycle();
        group.bench_function(BenchmarkId::from_parameter(name), |b| {
            b.iter(|| {
                let section = next.next().expect("it goes round");
                black_box(connectivity(black_box(section), registry))
            });
        });
    }
}

criterion_group!(benches, visibility);
criterion_main!(benches);
