//! The walk that finds what lies behind rock, at view distance 16: the budget is 0.5 ms.
//!
//! `open` has nothing in the way, which makes the walk as long as it gets. `terrain` is the
//! generated world.

use std::hint::black_box;
use std::path::PathBuf;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use glam::DVec3;
use outcrop_content::Content;
use outcrop_mesh::connectivity;
use outcrop_protocol::ColumnGenerator as _;
use outcrop_render::{Camera, SectionGraph};
use outcrop_types::{ColumnPos, MIN_SECTION_Y, SECTIONS_PER_COLUMN, SectionPos};
use outcrop_worldgen::TerrainGenerator;

const RADIUS: i32 = 16;

/// All that the view distance holds, from the bottom of the world to the top.
const BOUNDS: [SectionPos; 2] = [
    SectionPos::new(-RADIUS, MIN_SECTION_Y, -RADIUS),
    SectionPos::new(
        RADIUS,
        MIN_SECTION_Y + SECTIONS_PER_COLUMN as i32 - 1,
        RADIUS,
    ),
];

fn camera(position: DVec3, yaw: f32, pitch: f32) -> Camera {
    Camera {
        position,
        yaw: yaw.to_radians(),
        pitch: pitch.to_radians(),
        fov_y: 70_f32.to_radians(),
        aspect: 16.0 / 9.0,
    }
}

fn terrain() -> SectionGraph {
    let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    let content = Content::load(&[pack]).expect("the base pack loads");
    let generator = TerrainGenerator::new(1, content.clone()).expect("a complete pack");
    let mut graph = SectionGraph::default();
    for z in -RADIUS..=RADIUS {
        for x in -RADIUS..=RADIUS {
            let column = generator.generate(ColumnPos::new(x, z));
            for (i, section) in column.sections.iter().enumerate() {
                let links = connectivity(section, &content.blocks);
                graph.set(column.pos.section(i), links);
            }
        }
    }
    graph
}

fn walk(c: &mut Criterion) {
    let mut group = c.benchmark_group("walk");
    let cameras = [
        ("ground", camera(DVec3::new(8.3, 90.0, 8.6), 35.0, -5.0)),
        ("down", camera(DVec3::new(8.3, 180.0, 8.6), 35.0, -60.0)),
        (
            "underground",
            camera(DVec3::new(8.3, 20.0, 8.6), 35.0, -5.0),
        ),
        ("above", camera(DVec3::new(8.3, 600.0, 8.6), 0.0, -89.0)),
    ];
    for (world, mut graph) in [("open", SectionGraph::default()), ("terrain", terrain())] {
        for (name, camera) in &cameras {
            let frustum = camera.frustum();
            assert!(graph.walk(camera.position, &frustum, BOUNDS));
            let [min, max] = BOUNDS;
            let reached = (min.y..=max.y)
                .flat_map(|y| {
                    (min.z..=max.z)
                        .flat_map(move |z| (min.x..=max.x).map(move |x| SectionPos::new(x, y, z)))
                })
                .filter(|&pos| graph.reached(pos))
                .count();
            eprintln!("{world}/{name}: {reached} sections reached");
            group.bench_function(BenchmarkId::new(world, name), |b| {
                b.iter(|| black_box(graph.walk(camera.position, black_box(&frustum), BOUNDS)));
            });
        }
    }
}

criterion_group!(benches, walk);
criterion_main!(benches);
