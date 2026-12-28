//! Light, compared with a slow way to find it, and in a few places with what it should be.

mod common;

use std::sync::Arc;

use common::{Island, blocks, state};
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, MAX_Y, MIN_Y, SECTION_SIZE, SECTIONS_PER_COLUMN, SectionPos,
};
use outcrop_world::{Column, Light, LightSection, LightUpdater, light_column};
use proptest::prelude::*;

/// Air weighs most, or light would not get far. Everything that light can meet is here.
const NAMES: [&str; 12] = [
    "air", "air", "air", "stone", "stone", "glass", "water", "leaves", "haze", "murk", "ember",
    "lantern",
];

/// 2×2 columns around the origin.
fn square() -> [ColumnPos; 4] {
    [(-1, -1), (0, -1), (-1, 0), (0, 0)].map(|(x, z)| ColumnPos::new(x, z))
}

/// Boxes of one block, each on top of those before.
type Boxes = Vec<([(i32, i32); 3], usize)>;

fn boxes() -> impl Strategy<Value = Boxes> {
    let side = |low: i32, high: i32| (low..high, 1..24_i32);
    let area = [side(-32, 32), side(0, 64), side(-32, 32)];
    prop::collection::vec((area, 0..NAMES.len()), 0..14)
}

fn fill(island: &mut Island, bottom: i32, boxes: &Boxes) {
    for ([(x, dx), (y, dy), (z, dz)], name) in boxes {
        let block = state(NAMES[*name]);
        for y in *y..(y + dy).min(64) {
            for z in *z..(z + dz).min(32) {
                for x in *x..(x + dx).min(32) {
                    island.set(BlockPos::new(x, bottom + y, z), block);
                }
            }
        }
    }
}

/// Single blocks, half of them near the corner where four columns and eight sections meet.
fn edits() -> impl Strategy<Value = Vec<((i32, i32, i32), usize)>> {
    let anywhere = (-32..32, 0..64, -32..32);
    let near = (-3..3, 29..35, -3..3);
    prop::collection::vec((prop_oneof![anywhere, near], 0..NAMES.len()), 1..24)
}

fn update(
    island: &mut Island,
    updater: &mut LightUpdater,
    changes: &[(BlockPos, [BlockState; 2])],
) {
    for &(pos, [old, new]) in changes {
        updater.block_changed(island, blocks(), pos, old, new);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    /// At the bottom of the world, in its middle and at the top. The edits of a batch are all in
    /// the world before the first of them is reported, or each just before it is, or they are
    /// reported at once.
    #[test]
    fn light_after_edits_is_what_the_slow_way_finds(
        base in prop::sample::select(vec![0, 6, SECTIONS_PER_COLUMN - 2]),
        boxes in boxes(),
        batches in prop::collection::vec((edits(), 0..3, any::<bool>()), 1..4),
    ) {
        let mut island = Island::new(square(), base);
        let bottom = MIN_Y + base as i32 * SECTION_SIZE;
        fill(&mut island, bottom, &boxes);
        island.light_all();
        island.check(bottom);

        let mut updater = LightUpdater::default();
        let mut changed = vec![];
        for (edits, how, backwards) in batches {
            let single = edits.len() == 1;
            let before = island.clone();
            let mut changes = vec![];
            for ((x, y, z), name) in edits {
                let pos = BlockPos::new(x, bottom + y, z);
                let new = state(NAMES[name]);
                let old = island.set(pos, new);
                changes.push((pos, [old, new]));
                if how == 0 {
                    update(&mut island, &mut updater, &changes);
                    changes.clear();
                }
            }
            if backwards {
                changes.reverse();
            }
            if how == 2 {
                let places: Vec<_> = changes.iter().map(|(pos, _)| *pos).collect();
                updater.blocks_changed(&mut island, blocks(), &places);
            } else {
                update(&mut island, &mut updater, &changes);
            }
            island.check(bottom);

            // Every section that differs was named, and each once. After several edits there may be
            // some that changed and changed back.
            changed.clear();
            updater.take_changed(&mut changed);
            let count = changed.len();
            changed.dedup();
            prop_assert_eq!(changed.len(), count);
            for (&pos, column) in &island.0 {
                for (i, light) in column.light.iter().enumerate() {
                    let differs = *light != before.0[&pos].light[i];
                    let named = changed.contains(&pos.section(i));
                    prop_assert!(named || !differs);
                    prop_assert!(!single || named == differs);
                }
            }
        }
        // And lighting it all from nothing gives the same again.
        let mut fresh = island.clone();
        fresh.light_all();
        for (pos, column) in &island.0 {
            prop_assert_eq!(&column.light, &fresh.0[pos].light);
        }
    }

    #[test]
    fn heights_follow_edits(
        edits in prop::collection::vec((0..3, MIN_Y - 2..MAX_Y + 2, 0..NAMES.len()), 1..80),
    ) {
        let blocks_sky = |state| blocks().props(state).light_filter > 0;
        let mut column = Column::empty(ColumnPos::new(-1, 3));
        let origin = column.pos.section(0).origin();
        for (x, y, name) in edits {
            let pos = BlockPos::new(origin.x + x, y, origin.z);
            column.set(pos, state(NAMES[name]));
            column.update_height(pos, blocks_sky);
            let mut fresh = column.clone();
            fresh.recompute_heights(blocks_sky);
            prop_assert_eq!(&column, &fresh);
        }
    }
}

const HERE: ColumnPos = ColumnPos::new(0, 0);

/// Solid ground up to the middle of the world, and air above.
fn ground() -> Island {
    let mut island = Island::new([HERE], 8);
    island.light_all();
    island
}

const GROUND: i32 = MIN_Y + 8 * SECTION_SIZE;

fn at(island: &Island, x: i32, y: i32, z: i32) -> (u8, u8) {
    let light = island.0[&HERE].light(BlockPos::new(x, GROUND + y, z));
    (light.sky(), light.block())
}

fn put(island: &mut Island, updater: &mut LightUpdater, (x, y, z): (i32, i32, i32), name: &str) {
    let pos = BlockPos::new(x, GROUND + y, z);
    let old = island.set(pos, state(name));
    updater.block_changed(island, blocks(), pos, old, state(name));
}

#[test]
fn open_and_dark_sections_take_no_memory() {
    let island = ground();
    for (i, light) in island.0[&HERE].light.iter().enumerate() {
        let expected = if i < 8 { Light::DARK } else { Light::FULL_SKY };
        assert_eq!(light.as_uniform(), Some(expected));
    }
}

#[test]
fn sky_light_falls_without_loss_and_fades_sideways() {
    let mut island = ground();
    let updater = &mut LightUpdater::default();
    for y in -20..0 {
        put(&mut island, updater, (16, y, 16), "air");
    }
    for x in 17..32 {
        put(&mut island, updater, (x, -20, 16), "air");
    }
    assert_eq!(at(&island, 16, -20, 16), (15, 0));
    for x in 17..31 {
        assert_eq!(at(&island, x, -20, 16), (31 - x as u8, 0));
    }
    // Two layers of haze take three levels each, and what is left falls on.
    put(&mut island, updater, (16, -1, 16), "haze");
    put(&mut island, updater, (16, -2, 16), "haze");
    assert_eq!(at(&island, 16, -1, 16), (12, 0));
    assert_eq!(at(&island, 16, -20, 16), (9, 0));
    put(&mut island, updater, (16, -1, 16), "stone");
    assert_eq!(at(&island, 16, -20, 16), (0, 0));
    island.check(GROUND - SECTION_SIZE);
}

#[test]
fn sources_shine_out_of_blocks_that_filter() {
    let mut island = ground();
    let updater = &mut LightUpdater::default();
    // A tunnel with an opaque lantern in the middle and an ember, which filters, next to it.
    for x in 4..28 {
        put(&mut island, updater, (x, -5, 9), "air");
    }
    put(&mut island, updater, (15, -5, 9), "lantern");
    assert_eq!(at(&island, 15, -5, 9), (0, 15));
    assert_eq!(at(&island, 14, -5, 9), (0, 14));
    put(&mut island, updater, (16, -5, 9), "ember");
    // It is brighter from the lantern than by itself: 15 - 4.
    assert_eq!(at(&island, 16, -5, 9), (0, 11));
    assert_eq!(at(&island, 17, -5, 9), (0, 10));
    put(&mut island, updater, (15, -5, 9), "stone");
    assert_eq!(at(&island, 16, -5, 9), (0, 6));
    assert_eq!(at(&island, 17, -5, 9), (0, 5));
    assert_eq!(at(&island, 14, -5, 9), (0, 0));
    put(&mut island, updater, (16, -5, 9), "stone");
    assert_eq!(at(&island, 17, -5, 9), (0, 0));
    // Nothing is left behind in memory either.
    for light in &island.0[&HERE].light[..8] {
        assert_eq!(light.as_uniform(), Some(Light::DARK));
    }
}

/// The updater leaves columns alone that have no light yet, and light them afterwards.
#[test]
fn light_stops_at_columns_that_are_not_lit() {
    let mut island = Island::new([HERE, ColumnPos::new(1, 0)], 8);
    island.light(HERE);
    let updater = &mut LightUpdater::default();
    put(&mut island, updater, (31, 0, 5), "lantern");
    let mut changed = vec![];
    updater.take_changed(&mut changed);
    assert!(changed.iter().all(|pos| pos.column() == HERE));
    assert!(changed.contains(&SectionPos::new(0, GROUND / SECTION_SIZE, 0)));
    let beside = BlockPos::new(32, GROUND, 5);
    assert_eq!(island.0[&beside.column()].light(beside), Light::FULL_SKY);
    island.light(beside.column());
    assert_eq!(island.0[&beside.column()].light(beside), Light::new(15, 14));
    island.check(GROUND - SECTION_SIZE);
}

/// Whatever the numbers in damaged data, nothing panics.
#[test]
fn unknown_blocks_and_impossible_light_do_no_harm() {
    let mut island = Island::new(square(), 6);
    island.light_all();
    let mut lights = [4_u8, 0xFF, 0x0F, 0xF0].into_iter();
    for column in island.0.values_mut() {
        let light = lights.next().unwrap();
        column
            .light
            .fill(Arc::new(LightSection::uniform(Light(light))));
        column.set(column.pos.section(9).origin(), BlockState(u16::MAX));
    }
    let around = island.around(HERE);
    light_column(&around.each_ref(), blocks());
    let updater = &mut LightUpdater::default();
    for y in [
        MIN_Y - 1,
        MIN_Y,
        GROUND,
        MAX_Y - 1,
        MAX_Y,
        i32::MIN,
        i32::MAX,
    ] {
        for x in [0, 31] {
            let pos = BlockPos::new(x, y, 0);
            updater.block_changed(
                &mut island,
                blocks(),
                pos,
                BlockState::AIR,
                state("lantern"),
            );
            updater.block_changed(
                &mut island,
                blocks(),
                pos,
                state("lantern"),
                BlockState::AIR,
            );
        }
    }
}

/// Two lanterns that reach the next column equally far. Without one of them nothing changes there,
/// though its light has to be taken away before that is known.
#[test]
fn light_that_comes_back_as_it_was_is_no_change() {
    let mut island = Island::new(square(), 6);
    let y = MIN_Y + 6 * SECTION_SIZE + 16;
    let [near, far] = [BlockPos::new(-1, y + 1, -16), BlockPos::new(-2, y, -16)];
    island.set(near, state("lantern"));
    island.set(far, state("lantern"));
    island.light_all();
    let before = island.clone();
    let old = island.set(far, state("air"));
    let mut updater = LightUpdater::default();
    update(&mut island, &mut updater, &[(far, [old, state("air")])]);
    island.check(MIN_Y + 6 * SECTION_SIZE);
    let mut changed = vec![];
    updater.take_changed(&mut changed);
    assert_eq!(changed, [far.section()]);
    let next = ColumnPos::new(0, -1);
    assert_eq!(island.0[&next].light, before.0[&next].light);
}
