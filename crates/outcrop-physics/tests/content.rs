//! Blocks of a pack, seen as boxes.

use glam::DVec3;
use outcrop_content::{Content, Shape};
use outcrop_physics::{Aabb, Body, CollisionWorld, Voxels, boxes_of, collides};
use outcrop_types::{BlockPos, BlockState, MAX_Y, MIN_Y};

const PACK: &str = r#"{
    "brick": (),
    "half": (shape: Slab),
    "flight": (shape: Stairs),
    "brook": (shape: Fluid),
    "tuft": (shape: Cross),
}"#;

#[test]
fn shapes_become_boxes() {
    let folder = tempfile::tempdir().unwrap();
    let blocks = folder.path().join("data/blocks");
    std::fs::create_dir_all(&blocks).unwrap();
    std::fs::write(blocks.join("test.ron"), PACK).unwrap();
    let content = Content::load(&[folder.path().to_path_buf()]).unwrap();

    let names = ["brick", "half", "flight", "brook", "tuft"];
    let states: Vec<BlockState> = names
        .iter()
        .map(|name| content.blocks.state(name).unwrap())
        .collect();
    // One of each along x, and nothing loaded from x = 100.
    let world = Voxels::new(&content.blocks, |pos: BlockPos| {
        let i = usize::try_from(pos.x).ok()?;
        (pos.x < 100).then(|| {
            states
                .get(i)
                .copied()
                .filter(|_| pos.y == 0 && pos.z == 0)
                .unwrap_or(BlockState::AIR)
        })
    });
    let cell = |x| world.cell(BlockPos::new(x, 0, 0));
    let volume = |x: i32| -> f64 {
        let size = |part: &Aabb| (part.max - part.min).element_product();
        cell(x).solid.iter().map(size).sum()
    };
    assert_eq!([0, 1, 2, 3, 4].map(volume), [1.0, 0.5, 0.75, 0.0, 0.0]);
    assert_eq!(
        [0, 1, 2, 3, 4].map(|x| cell(x).fluid),
        [false, false, false, true, false]
    );
    assert!(cell(4).known && !cell(100).known && !cell(100).solid.is_empty());
    // Below the world is solid, above it empty, loaded or not.
    assert!(
        !world
            .cell(BlockPos::new(100, MIN_Y - 1, 0))
            .solid
            .is_empty()
    );
    assert!(world.cell(BlockPos::new(100, MIN_Y - 1, 0)).known);
    assert!(world.cell(BlockPos::new(100, MAX_Y, 0)).solid.is_empty());

    let above_slab = Body::PLAYER.bounds(DVec3::new(1.5, 0.5, 0.5));
    assert!(!collides(&world, &above_slab));
    assert!(collides(
        &world,
        &above_slab.translated(DVec3::NEG_Y * 0.01)
    ));
}

#[test]
fn water_runs_towards_where_it_stands_lower() {
    let folder = tempfile::tempdir().unwrap();
    let blocks = folder.path().join("data/blocks");
    std::fs::create_dir_all(&blocks).unwrap();
    let pack = r#"{ "brook": (shape: Fluid, properties: [Level]), "brick": () }"#;
    std::fs::write(blocks.join("test.ron"), pack).unwrap();
    let content = Content::load(&[folder.path().to_path_buf()]).unwrap();

    let states = (0..content.blocks.len()).map(|i| BlockState(i as u16));
    let brook = content.blocks.state("brook").unwrap();
    let level = |level| {
        let mut states = states.clone();
        states.find(|&state| {
            let props = content.blocks.props(state);
            props.block == content.blocks.block_of(brook) && props.level == level
        })
    };
    let brick = content.blocks.state("brick").unwrap();
    // A source, running east and lower from there, with a wall to the north.
    let world = Voxels::new(&content.blocks, |pos: BlockPos| {
        Some(match (pos.x, pos.z) {
            (0..=2, 0) => level(pos.x as u8 * 2)?,
            (1, -1) => brick,
            _ => BlockState::AIR,
        })
    });
    let flow = |x| world.cell(BlockPos::new(x, 0, 0)).flow;
    // What is not the same water neither draws it nor pushes it.
    assert_eq!([flow(0), flow(1), flow(2)], [[2, 0], [4, 0], [2, 0]]);
}

/// What is drawn is what is bumped into, in every state.
#[test]
fn boxes_fill_the_eighths_that_are_drawn() {
    let dir = tempfile::tempdir().unwrap();
    let blocks = dir.path().join("data/blocks");
    std::fs::create_dir_all(&blocks).unwrap();
    let pack = r#"{
        "slab": (shape: Slab, properties: [Half]),
        "stairs": (shape: Stairs, properties: [Facing, Half, Corner]),
    }"#;
    std::fs::write(blocks.join("test.ron"), pack).unwrap();
    let content = Content::load(&[dir.path().to_path_buf()]).unwrap();
    let states: Vec<_> = (0..content.blocks.len())
        .map(|i| content.blocks.props(BlockState(i as u16)))
        .filter(|props| matches!(props.shape, Shape::Slab | Shape::Stairs))
        .collect();
    assert_eq!(states.len(), 2 + 2 * 4 * 5);
    for props in states {
        for i in 0..8 {
            let at = DVec3::new(f64::from(i & 1), f64::from(i >> 2), f64::from(i >> 1 & 1));
            let middle = at * 0.5 + 0.25;
            let inside =
                |part: &&Aabb| middle.cmpgt(part.min).all() && middle.cmplt(part.max).all();
            let filled = boxes_of(props).iter().filter(inside).count();
            // Once at most: a player who is in one box must not be held by another.
            let expected = usize::from(props.octants() >> i & 1);
            assert_eq!(filled, expected, "{props:?}, {i}");
        }
    }
}
