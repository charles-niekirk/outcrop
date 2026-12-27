//! What one step of a player costs, on the base pack, stored as the client stores blocks.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use glam::DVec3;
use outcrop_content::Content;
use outcrop_physics::{Body, BodyState, MoveIntent, Voxels, is_possible_move, step};
use outcrop_types::{BlockPos, BlockState, TICK_SECONDS};

/// Blocks by position in a hash map: no faster than a column lookup and a palette.
struct Scene {
    content: Arc<Content>,
    blocks: HashMap<BlockPos, BlockState>,
}

impl Scene {
    fn new() -> Self {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).expect("the base pack loads");
        let stone = content.blocks.state("stone").expect("in the base pack");
        let water = content.blocks.state("water").expect("in the base pack");
        let mut blocks = HashMap::new();
        for x in -32..32 {
            for z in -32..32 {
                for y in -4..0 {
                    blocks.insert(BlockPos::new(x, y, z), stone);
                }
                // A wall, and rough ground on the far side of it.
                if x == 4 {
                    blocks.insert(BlockPos::new(x, 0, z), stone);
                    blocks.insert(BlockPos::new(x, 1, z), stone);
                }
                if x > 8 && (x + z) % 3 == 0 {
                    blocks.insert(BlockPos::new(x, 0, z), stone);
                }
                if x < -8 {
                    for y in 0..6 {
                        blocks.insert(BlockPos::new(x, y, z), water);
                    }
                }
            }
        }
        Self { content, blocks }
    }
}

fn steps(c: &mut Criterion) {
    let scene = Scene::new();
    let world = Voxels::new(&scene.content.blocks, |pos| {
        Some(scene.blocks.get(&pos).copied().unwrap_or(BlockState::AIR))
    });
    let at = |x, y, velocity| BodyState {
        velocity,
        on_ground: y == 0.0,
        ..BodyState::new(Body::PLAYER, DVec3::new(x, y, 0.5))
    };
    let east = MoveIntent {
        forward: 1.0,
        yaw: std::f32::consts::FRAC_PI_2,
        sprint: true,
        ..MoveIntent::default()
    };
    let sneak = MoveIntent {
        sneak: true,
        ..east
    };
    let fast = DVec3::new(100.0, -100.0, 100.0);
    let cases = [
        ("walking", at(0.5, 0.0, DVec3::X * 5.6), east),
        ("against a wall", at(3.7, 0.0, DVec3::X * 5.6), east),
        ("sneaking", at(0.5, 0.0, DVec3::X * 1.3), sneak),
        ("swimming", at(-12.0, 2.0, DVec3::ZERO), east),
        ("at 100 blocks a second", at(-2.0, 12.0, fast), east),
    ];
    let mut group = c.benchmark_group("step");
    for (name, state, intent) in cases {
        group.bench_function(name, |b| {
            b.iter(|| {
                let mut state = state;
                step(
                    &mut state,
                    std::hint::black_box(&intent),
                    &world,
                    TICK_SECONDS,
                );
                state
            });
        });
    }
    group.bench_function("the server's check", |b| {
        let from = DVec3::new(3.6, 0.0, 0.5);
        let to = DVec3::new(3.7, 0.0, 0.5);
        b.iter(|| is_possible_move(&world, &Body::PLAYER, std::hint::black_box(from), to));
    });
}

criterion_group!(benches, steps);
criterion_main!(benches);
