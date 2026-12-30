//! What the terrain looks like: layers, borders, variety and the starting point.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use outcrop_content::Content;
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, Error, MAX_Y, MIN_Y, SEA_LEVEL, SECTION_SIZE,
};
use outcrop_world::{Column, ColumnStage};
use outcrop_worldgen::TerrainGenerator;

fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

/// Every block column of a chunk column, as world x and z.
fn block_columns(column: &Column) -> impl Iterator<Item = (i32, i32)> + Clone + use<> {
    let o = column.pos.section(0).origin();
    (0..SECTION_SIZE).flat_map(move |z| (0..SECTION_SIZE).map(move |x| (o.x + x, o.z + z)))
}

/// Columns spread over a wide area, before caves and ores: openings would pass for overhangs.
fn spread(generator: &TerrainGenerator, edge: i32, step: i32) -> Vec<Column> {
    (0..edge * edge)
        .map(|i| ColumnPos::new((i % edge - edge / 2) * step, (i / edge - edge / 2) * step))
        .map(|pos| generator.surface_only(pos))
        .collect()
}

/// Every layer is one that some rule of the biome lays there, and all else is its ground.
/// Which rule it has to be is tested in `surface`, against a slow reference. Caves and ores come
/// after and are tested in `caves`.
#[test]
fn layers_follow_the_rules() {
    let content = content();
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
    let mut seen = vec![0; content.biomes.len()];
    for column in spread(&generator, 11, 23) {
        assert_eq!(column.stage, ColumnStage::Features);
        for (x, z) in block_columns(&column) {
            let biome = column.biome(x, z);
            let props = content.biomes.get(biome).unwrap();
            seen[biome.index()] += 1;
            let get = |y| column.get(BlockPos::new(x, y, z));
            let at = |y| format!("{x} {y} {z}: {:?}", get(y));
            assert_eq!(get(MIN_Y), props.ground.floor);
            // Solid blocks since the last open one, from above.
            let mut depth = 0_i32;
            let mut surface = 0.0;
            let mut height = MIN_Y + 1;
            for y in (MIN_Y + 1..MAX_Y).rev() {
                let block = get(y);
                if !block.is_air() {
                    height = height.max(y + 1);
                }
                if block.is_air() || block == props.ground.sea {
                    assert_eq!(!block.is_air(), y <= SEA_LEVEL, "{}", at(y));
                    depth = 0;
                    continue;
                }
                depth += 1;
                if depth == 1 {
                    surface = y as f32;
                }
                let laid = props.surface.iter().any(|rule| {
                    rule.block == block
                        && depth <= i32::from(rule.depth)
                        && rule.height.contains(surface)
                });
                assert!(laid || block == props.ground.rock, "{}", at(y));
            }
            assert_eq!(column.height(x, z), height, "{x} {z}");
        }
    }
    assert!(seen.iter().all(|&count| count > 1000), "{seen:?}");
}

/// Steps in height across column borders are like those inside columns.
#[test]
fn borders_do_not_show() {
    const EDGE: i32 = 12;
    let generator = TerrainGenerator::new(1, content()).unwrap();
    // Around a mountain range with overhangs.
    let columns: Vec<_> = (0..EDGE * EDGE)
        .map(|i| generator.surface_only(ColumnPos::new(i % EDGE + 32, i / EDGE + 28)))
        .collect();
    let height = |x: i32, z: i32| {
        let column = &columns[(z / SECTION_SIZE * EDGE + x / SECTION_SIZE) as usize];
        column.height(x, z)
    };
    let blocks = EDGE * SECTION_SIZE;
    // Sum and count of steps, inside and across.
    let mut steps = [(0, 0); 2];
    for along in 0..blocks {
        for i in 0..blocks - 1 {
            let across = usize::from((i + 1) % SECTION_SIZE == 0);
            for (a, b) in [
                (height(i, along), height(i + 1, along)),
                (height(along, i), height(along, i + 1)),
            ] {
                steps[across].0 += (a - b).abs();
                steps[across].1 += 1;
            }
        }
    }
    let [inside, across] = steps.map(|(sum, count)| f64::from(sum) / f64::from(count));
    assert!(inside > 0.1, "this place is too flat to tell: {inside}");
    assert!(
        (across / inside - 1.0).abs() < 0.2,
        "mean step {inside} inside, {across} across"
    );
}

/// Sea, plains, hills, mountains and overhangs all have a fair share.
#[test]
fn land_is_varied() {
    let content = content();
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
    let columns = spread(&generator, 24, 9);
    let share = |test: &dyn Fn(&Column) -> bool| {
        columns.iter().filter(|column| test(column)).count() as f64 / columns.len() as f64
    };
    let range = |column: &Column| {
        let heights = block_columns(column).map(|(x, z)| column.height(x, z));
        (heights.clone().min().unwrap(), heights.max().unwrap())
    };
    let solid = |state: BlockState| content.blocks.props(state).collision;
    let overhangs = |column: &Column| {
        block_columns(column).any(|(x, z)| {
            let mut below = (SEA_LEVEL..column.height(x, z)).rev();
            below.any(|y| !solid(column.get(BlockPos::new(x, y, z))))
                && column.height(x, z) > SEA_LEVEL + 1
        })
    };
    let top = SEA_LEVEL + 1;
    let sea = share(&|c| range(c).1 == top);
    let plains = share(&|c| range(c).0 > top && range(c).1 - range(c).0 <= 5);
    let hills = share(&|c| range(c).0 > top && (8..40).contains(&(range(c).1 - range(c).0)));
    let mountains = share(&|c| range(c).1 > SEA_LEVEL + 80);
    let overhangs = share(&overhangs);
    let all = format!(
        "sea {sea:.3}, plains {plains:.3}, hills {hills:.3}, mountains {mountains:.3}, \
         overhangs {overhangs:.3}"
    );
    assert!((0.2..0.6).contains(&sea), "{all}");
    assert!(plains > 0.1, "{all}");
    assert!(hills > 0.1, "{all}");
    assert!((0.02..0.25).contains(&mountains), "{all}");
    assert!(overhangs > 0.02, "{all}");
}

#[test]
fn starts_on_dry_open_ground() {
    let content = content();
    for seed in 0..24 {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        let spawn = generator.spawn_point();
        let column = generator.generate(spawn.column());
        let props = |y| {
            content
                .blocks
                .props(column.get(BlockPos::new(spawn.x, y, spawn.z)))
        };
        assert!(props(spawn.y - 1).collision, "seed {seed}: {spawn:?}");
        assert!(spawn.y > SEA_LEVEL + 1, "seed {seed}: {spawn:?}");
        for y in spawn.y..MAX_Y {
            let block = column.get(BlockPos::new(spawn.x, y, spawn.z));
            assert!(block.is_air(), "seed {seed}: {spawn:?}");
        }
        assert!(
            spawn.x.abs().max(spawn.z.abs()) < 4096,
            "seed {seed}: {spawn:?}"
        );
    }
}

#[test]
fn a_pack_without_biomes_is_an_error() {
    let pack = tempfile::tempdir().unwrap();
    let blocks = pack.path().join("data/blocks");
    fs::create_dir_all(&blocks).unwrap();
    fs::write(blocks.join("some.ron"), "{\"stone\": ()}").unwrap();
    let content = Content::load(&[pack.path().to_owned()]).unwrap();
    match TerrainGenerator::new(1, content) {
        Err(Error::Content { message, .. }) => assert!(message.contains("biome"), "{message}"),
        other => panic!("{other:?}"),
    }
}
