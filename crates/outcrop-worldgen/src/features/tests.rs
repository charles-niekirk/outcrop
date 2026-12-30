use std::collections::{HashMap, HashSet};
use std::path::Path;

use outcrop_content::Behaviour;
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{MIN_Y, SECTION_VOLUME, SECTIONS_PER_COLUMN};

use super::canvas::Room;
use super::*;
use crate::TerrainGenerator;
use crate::density::tests::content;

/// Everything that stands in a column, the way every column around it sees it.
struct All<'a> {
    generator: &'a TerrainGenerator,
}

/// One block of a feature, in world coordinates.
type Block = ([i32; 3], How, BlockState);

/// What stands on one spot: its place in the order of the world, and all its blocks.
struct Whole {
    order: (usize, i32, i32, usize),
    props: FeatureProps,
    base: [i32; 3],
    blocks: Vec<Block>,
}

impl All<'_> {
    fn features(&self) -> &Features {
        &self.generator.features
    }

    /// Trees and boulders of one column.
    fn of(&self, pos: ColumnPos) -> Vec<Whole> {
        let features = self.features();
        let land = &self.generator.terrain.land;
        let ground = features.ground(self.generator.terrain(pos), land, &mut Vec::new(), false);
        let corner = pos.section(0).origin();
        let mut all = Vec::new();
        for (number, group) in features.groups().enumerate() {
            if group.is_ruin() || group.reach == 0 {
                continue;
            }
            for (square, spot) in group.spots().enumerate() {
                let mut dice = features.dice(group.salt, pos, spot);
                let at = group.spot(spot, &mut dice);
                let share = dice.share();
                let Some(standing) = features.standing(&group, &ground, at, share, dice) else {
                    continue;
                };
                let [x, y, z] = standing.at;
                let base = [corner.x + x, y, corner.z + z];
                let mut blocks = Vec::new();
                let mut dice = standing.dice;
                let shape = &standing.props.shape;
                shapes::draw(
                    shape,
                    &features.content.blocks,
                    &mut dice,
                    &mut |d, how, state| {
                        let at = std::array::from_fn(|i| base[i] + d[i]);
                        blocks.push((at, how, state));
                    },
                );
                all.push(Whole {
                    order: (number, pos.z, pos.x, square),
                    props: standing.props.clone(),
                    base,
                    blocks,
                });
            }
        }
        all
    }
}

/// A square of columns as one map, without any borders.
struct Slow {
    first: ColumnPos,
    edge: i32,
    blocks: HashMap<[i32; 3], BlockState>,
    /// The ruins, in world coordinates.
    rooms: Vec<Room>,
    columns: HashMap<ColumnPos, Arc<Column>>,
}

impl Slow {
    fn get(&self, [x, y, z]: [i32; 3]) -> BlockState {
        self.blocks.get(&[x, y, z]).copied().unwrap_or_else(|| {
            let at = BlockPos::new(x, y, z);
            self.columns
                .get(&at.column())
                .map_or(BlockState::AIR, |c| c.get(at))
        })
    }

    fn set(&mut self, blocks: &outcrop_content::BlockRegistry, [x, y, z]: [i32; 3], s: BlockState) {
        self.blocks.insert([x, y, z], s);
        let below = [x, y - 1, z];
        if blocks.props(s).light_filter == 15
            && let Some(Behaviour::Spreads(spreads)) = blocks.behaviour(self.get(below))
        {
            self.blocks.insert(below, spreads.over);
        }
    }

    /// Places everything of the area and of two columns around it, one feature after the other.
    fn new(generator: &TerrainGenerator, first: ColumnPos, edge: i32) -> Self {
        let content = &generator.content;
        let features = &generator.features;
        let near = |from: i32, to: i32| {
            (from..to).flat_map(move |z| (from..to).map(move |x| first.offset(x, z)))
        };
        let mut slow = Self {
            first,
            edge,
            blocks: HashMap::new(),
            rooms: Vec::new(),
            columns: near(-2, edge + 2)
                .map(|pos| (pos, generator.terrain(pos)))
                .collect(),
        };
        // Ruins come first and never leave their column, so they are drawn as the game does.
        for pos in near(-2, edge + 2) {
            let mut column = Column::clone(&slow.columns[&pos]);
            let land = &generator.terrain.land;
            let own = Arc::clone(&slow.columns[&pos]);
            let ground = features.ground(own, land, &mut Vec::new(), false);
            let mut canvas = Canvas::new(&content.blocks, &features.leaves, &mut column.sections);
            for ruin in &ground.ruins {
                ruin.draw(&mut canvas);
                slow.rooms.push(in_world(ruin, pos));
            }
            canvas.finish();
            slow.columns.insert(pos, Arc::new(column));
        }
        let mut all: Vec<_> = near(-2, edge + 2)
            .flat_map(|pos| All { generator }.of(pos))
            .collect();
        all.sort_by_key(|whole| whole.order);
        for whole in all {
            for (at, how, state) in whole.blocks {
                let there = slow.get(at);
                let free = match how {
                    How::Loose => there.is_air(),
                    How::Firm => there.is_air() || features.leaves.contains(&there),
                    How::Rooted => !carries(features, there),
                    How::Always => true,
                };
                if !free || slow.rooms.iter().any(|room| room.takes(at, how)) {
                    continue;
                }
                let mut lowest = at;
                if how == How::Rooted {
                    let down = |[x, y, z]: [i32; 3]| [x, y - 1, z];
                    while !carries(features, slow.get(down(lowest))) && at[1] - lowest[1] <= 8 {
                        lowest = down(lowest);
                    }
                    if at[1] - lowest[1] > 8 {
                        continue;
                    }
                }
                for y in lowest[1]..=at[1] {
                    slow.set(&content.blocks, [at[0], y, at[2]], state);
                }
            }
        }
        slow
    }
}

/// Whether something may lie on this block without hanging in the air.
fn carries(features: &Features, state: BlockState) -> bool {
    features.content.blocks.props(state).collision && !features.leaves.contains(&state)
}

fn in_world(ruin: &Ruin, pos: ColumnPos) -> Room {
    let origin = pos.section(0).origin();
    let Room { x, z, top } = ruin.room();
    Room {
        x: x.start + origin.x..x.end + origin.x,
        z: z.start + origin.z..z.end + origin.z,
        top,
    }
}

fn flat(column: &Column) -> Vec<BlockState> {
    let mut all = Vec::with_capacity(SECTION_VOLUME * SECTIONS_PER_COLUMN);
    let mut blocks = [BlockState::AIR; SECTION_VOLUME];
    for section in &column.sections {
        section.copy_to(&mut blocks);
        all.extend_from_slice(&blocks);
    }
    all
}

/// Dense forest, taiga, mountains, desert and coast, on both sides of the origin.
const AREAS: [(u64, ColumnPos); 5] = [
    (1, ColumnPos::new(-39, 21)),
    (1, ColumnPos::new(-3, 23)),
    (1, ColumnPos::new(-16, 22)),
    (1, ColumnPos::new(27, -31)),
    (2, ColumnPos::new(-2, -2)),
];

/// The base pack and one with these features.
fn with_features(features: &str) -> Arc<Content> {
    let pack = tempfile::tempdir().unwrap();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    let folder = pack.path().join("data/features");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("more.ron"), features).unwrap();
    Content::load(&[base, pack.path().to_owned()]).unwrap()
}

/// Trees and boulders are whole across the borders of columns.
#[test]
fn nothing_is_cut_at_a_border() {
    let crossed = compare_with_the_slow_reference(&content(), &AREAS);
    assert!(crossed > 60, "only {crossed} reach over a border");
}

/// Where different trees and boulders grow into each other everywhere, all columns agree on who has
/// the place.
#[test]
fn all_columns_place_what_overlaps_in_the_same_order() {
    let on = r#"on: ["grass_block", "snow_block"], every: 4"#;
    let content = with_features(&format!(
        r#"{{
            "a": (shape: Tree(crown: Clouds, trunk: "log", leaves: "leaves",
                height: (min: 6, max: 9), width: (min: 3, max: 4)),
                {on}, biomes: {{"forest": 0.4, "snowy_taiga": 0.4}}),
            "b": (shape: Tree(crown: Clouds, trunk: "pine_log", leaves: "pine_leaves",
                height: (min: 6, max: 9), width: (min: 3, max: 4)),
                {on}, biomes: {{"forest": 0.4, "snowy_taiga": 0.4}}),
            "c": (shape: Boulder(blocks: ["stone", "cobble", "bricks"], radius: (min: 2, max: 4)),
                {on}, biomes: {{"forest": 0.4, "snowy_taiga": 0.4}}),
        }}"#
    ));
    let crossed = compare_with_the_slow_reference(&content, &AREAS[..2]);
    assert!(crossed > 400, "only {crossed} reach over a border");
}

/// Each block has to be the one that a slow reference has, which knows no columns and places one
/// feature after the other. Returns how many features reach over a border.
fn compare_with_the_slow_reference(content: &Arc<Content>, areas: &[(u64, ColumnPos)]) -> usize {
    const EDGE: i32 = 3;
    let small: HashSet<_> = (content.features.iter())
        .filter_map(|(_, props)| match props.shape {
            FeatureShape::Stack { block, .. } | FeatureShape::Plant { block } => Some(block),
            _ => None,
        })
        .collect();
    let mut crossed = 0;
    let mut generators = HashMap::new();
    for &(seed, first) in areas {
        let generator = generators
            .entry(seed)
            .or_insert_with(|| TerrainGenerator::new(seed, Arc::clone(content)).unwrap());
        let slow = Slow::new(generator, first, EDGE);
        for i in 0..slow.edge * slow.edge {
            let pos = slow.first.offset(i % EDGE, i / EDGE);
            let column = generator.generate(pos);
            let origin = pos.section(0).origin();
            for (at, &got) in flat(&column).iter().enumerate() {
                let at = at as i32;
                let place = [
                    origin.x + at % SECTION_SIZE,
                    MIN_Y + at / (SECTION_SIZE * SECTION_SIZE),
                    origin.z + at / SECTION_SIZE % SECTION_SIZE,
                ];
                let expected = slow.get(place);
                // Plants stay in their block column and come last: they are tested by themselves.
                let plant = small.contains(&got) && expected.is_air();
                assert!(
                    got == expected || plant,
                    "{place:?} is {}, not {}",
                    content.blocks.name(got),
                    content.blocks.name(expected)
                );
            }
        }
        // How many of them do reach over a border.
        for i in 0..EDGE * EDGE {
            let pos = first.offset(i % EDGE, i / EDGE);
            crossed += (All { generator }.of(pos).iter())
                .filter(|whole| {
                    let mut blocks = whole.blocks.iter();
                    blocks.any(|([x, y, z], ..)| BlockPos::new(*x, *y, *z).column() != pos)
                })
                .count();
        }
    }
    crossed
}

/// Boulders end where the ground does, at cliffs, shores and the mouths of caves.
#[test]
fn no_boulder_hangs_in_the_air() {
    // Of a block that nothing else is made of.
    let content = with_features(
        r#"{"rock": (
            shape: Boulder(blocks: ["red_wool"], radius: (min: 1, max: 6)),
            on: ["grass_block", "snow_block", "stone", "sand", "gravel"], every: 8,
            biomes: {"forest": 0.3, "snowy_taiga": 0.3, "mountains": 0.3, "plains": 0.3,
                "ocean": 0.3},
        )}"#,
    );
    let rock = content.blocks.state("red_wool").unwrap();
    let (mut placed, mut left_out, mut wet) = (0, 0, 0);
    // And both shores of the bay at the start.
    for (seed, first) in AREAS.into_iter().chain([(1, ColumnPos::new(-2, -2))]) {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        let features = &generator.features;
        for pos in (0..16).map(|i| first.offset(i % 4, i / 4)) {
            let blocks = flat(&generator.generate(pos));
            for (at, _) in blocks.iter().enumerate().filter(|(_, s)| **s == rock) {
                let below = blocks[at - COLUMN_AREA];
                let what = content.blocks.name(below);
                assert!(
                    carries(features, below),
                    "one hangs over {what} in {pos:?}, seed {seed}"
                );
                placed += 1;
            }
            // How many blocks have nothing under them for a long way.
            let terrain = generator.terrain(pos);
            for whole in (All {
                generator: &generator,
            })
            .of(pos)
            {
                let rocks = whole.blocks.iter().filter(|(.., state)| *state == rock);
                let own = rocks.filter(|([x, y, z], ..)| BlockPos::new(*x, *y, *z).column() == pos);
                let own: Vec<_> = own.collect();
                left_out += (own.iter())
                    .filter(|([x, y, z], ..)| {
                        let mut down = y - 9..=*y;
                        down.all(|y| !carries(features, terrain.get(BlockPos::new(*x, y, *z))))
                    })
                    .count();
                // And how many have water there.
                wet += (own.iter())
                    .filter(|([x, y, z], ..)| {
                        let below = terrain.get(BlockPos::new(*x, y - 1, *z));
                        !below.is_air() && !carries(features, below)
                    })
                    .count();
            }
        }
    }
    assert!(wet > 20, "no shore here: {wet}");
    assert!(placed > 10_000, "{placed}");
    assert!(left_out > 100, "the rule is not needed here: {left_out}");
}

/// Up to the top of its walls there is nothing in a ruin but itself and plants, also where trees
/// and boulders grow all around it.
#[test]
fn nothing_reaches_into_a_ruin() {
    let on = r#"on: ["grass_block", "snow_block", "sand", "gravel", "stone"], every: 4"#;
    let biomes = r#"biomes: {"forest": 0.3, "snowy_taiga": 0.3, "mountains": 0.3, "plains": 0.3,
        "ocean": 0.3, "desert": 0.3}"#;
    let content = with_features(&format!(
        r#"{{
            "a": (shape: Tree(crown: Clouds, trunk: "log", leaves: "leaves",
                height: (min: 3, max: 9), width: (min: 3, max: 5)), {on}, {biomes}),
            "b": (shape: Boulder(blocks: ["red_wool"], radius: (min: 2, max: 6)), {on}, {biomes}),
        }}"#
    ));
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
    let features = &generator.features;
    let land = &generator.terrain.land;
    let plants: HashSet<_> = (content.features.iter())
        .filter_map(|(_, props)| match props.shape {
            FeatureShape::Plant { block } => Some(block),
            _ => None,
        })
        .collect();
    let group = features.groups().find(Group::is_ruin).unwrap();
    // By how they stand: in the same column as the ruin, or in the next.
    let (mut ruins, mut kept_out) = (0, [0; 2]);
    for number in 0..16 {
        let corner = ColumnPos::new((number % 4 - 2) * 8, (number / 4 - 2) * 8);
        let region = ruin::region(features, &group, land, &mut Vec::new(), corner);
        let Some(pos) = (0..64)
            .map(|i| corner.offset(i % 8, i / 8))
            .find(|pos| region.is_in(*pos))
        else {
            continue;
        };
        let terrain = generator.terrain(pos);
        let Some(ruin) = Ruin::find(features, &group, region, &terrain) else {
            continue;
        };
        ruins += 1;
        let mut alone = Column::clone(&terrain);
        let mut canvas = Canvas::new(&content.blocks, &features.leaves, &mut alone.sections);
        ruin.draw(&mut canvas);
        canvas.finish();
        let column = generator.generate(pos);
        let room = in_world(&ruin, pos);
        for (x, z) in (room.x.clone()).flat_map(|x| room.z.clone().map(move |z| (x, z))) {
            for y in MIN_Y..=room.top {
                let at = BlockPos::new(x, y, z);
                let (got, own) = (column.get(at), alone.get(at));
                assert!(
                    got == own || own.is_air() && plants.contains(&got),
                    "{} in the ruin at {at:?}, not {}",
                    content.blocks.name(got),
                    content.blocks.name(own)
                );
            }
        }
        for near in (0..9).map(|i| pos.offset(i % 3 - 1, i / 3 - 1)) {
            for whole in (All {
                generator: &generator,
            })
            .of(near)
            {
                let mut blocks = whole.blocks.iter();
                let enters = blocks.any(|(at, how, _)| room.takes(*at, *how));
                kept_out[usize::from(near != pos)] += usize::from(enters);
            }
        }
    }
    assert!(ruins >= 6, "{ruins}");
    assert!(kept_out.iter().all(|&n| n >= 5), "{kept_out:?}");
}

/// Columns of seed 1 with spots right over a cave, where trees or boulders would stand without the
/// look at the ground. Such places move when caves or spots do: `spots_over_caves` finds others.
const HOLLOW: [ColumnPos; 2] = [ColumnPos::new(-39, 2), ColumnPos::new(-42, 3)];

/// How many trees and boulders do not stand in a column only because the ground there is hollow.
fn spots_over_caves(generator: &TerrainGenerator, pos: ColumnPos) -> usize {
    let features = &generator.features;
    let land = &generator.terrain.land;
    let terrain = generator.terrain(pos);
    let stone = generator.content.blocks.state("stone").unwrap();
    let mut filled = Column::clone(&terrain);
    let origin = pos.section(0).origin();
    for i in 0..COLUMN_AREA as i32 {
        let (x, z) = (origin.x + i % SECTION_SIZE, origin.z + i / SECTION_SIZE);
        let top = terrain.height(x, z);
        for at in (top - GROUND..top).map(|y| BlockPos::new(x, y, z)) {
            if filled.get(at).is_air() {
                filled.set(at, stone);
            }
        }
    }
    let [as_it_is, filled] = [terrain, Arc::new(filled)]
        .map(|terrain| features.ground(terrain, land, &mut Vec::new(), false));
    let groups = (features.groups()).filter(|group| !group.is_ruin() && group.reach > 0);
    groups
        .flat_map(|group| {
            let spots = group.spots().filter(|spot| {
                let stands = |ground: &Ground| {
                    let mut dice = features.dice(group.salt, pos, *spot);
                    let at = group.spot(*spot, &mut dice);
                    let share = dice.share();
                    (features.standing(&group, ground, at, share, dice)).is_some()
                };
                stands(&filled) && !stands(&as_it_is)
            });
            spots.collect::<Vec<_>>()
        })
        .count()
}

/// Every tree has its whole trunk, stands on solid ground, and no other is beside it.
#[test]
fn trees_stand_on_solid_ground_with_room_around_them() {
    let content = content();
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
    for pos in HOLLOW {
        assert!(
            spots_over_caves(&generator, pos) > 0,
            "none is over a cave in {pos:?}: take another column"
        );
    }
    let mut trunks = HashSet::new();
    let (mut heights, mut shapes) = (HashSet::new(), HashSet::new());
    let areas = AREAS.iter().filter(|(seed, _)| *seed == 1);
    let areas = areas.map(|(_, first)| (0..16).map(|i| first.offset(i % 4, i / 4)));
    let mut columns: Vec<_> = areas.flatten().chain(HOLLOW).collect();
    columns.sort_unstable_by_key(|pos| (pos.x, pos.z));
    columns.dedup();
    for pos in columns {
        let column = generator.generate(pos);
        for whole in (All {
            generator: &generator,
        })
        .of(pos)
        {
            let FeatureShape::Tree { trunk, .. } = whole.props.shape else {
                continue;
            };
            let [x, y, z] = whole.base;
            let own = |blocks: &[Block]| -> Vec<[i32; 3]> {
                let relative = blocks
                    .iter()
                    .map(|([bx, by, bz], ..)| [bx - x, by - y, bz - z]);
                relative.collect()
            };
            let height = (whole.blocks.iter())
                .filter(|([bx, _, bz], _, state)| (*bx, *bz) == (x, z) && *state == trunk)
                .count() as i32;
            for up in 0..height {
                let at = BlockPos::new(x, y + up, z);
                assert_eq!(column.get(at), trunk, "a gap in the trunk at {at:?}");
            }
            for down in 1..=GROUND {
                let at = BlockPos::new(x, y - down, z);
                assert!(!column.get(at).is_air(), "a hole under the tree at {at:?}");
            }
            assert!(trunks.insert([x, z]));
            heights.insert(height);
            shapes.insert(own(&whole.blocks));
        }
    }
    assert!(trunks.len() > 200, "{}", trunks.len());
    for &[x, z] in &trunks {
        for [dx, dz] in [[1, 0], [0, 1], [1, 1], [1, -1]] {
            assert!(!trunks.contains(&[x + dx, z + dz]), "two trunks at {x} {z}");
        }
    }
    assert!(heights.len() >= 8, "{heights:?}");
    assert!(shapes.len() * 10 > trunks.len() * 9, "most trees are alike");
}

/// Counts the plants and cacti of a column. They stand on what they grow on, nothing covers what
/// would die of it, and heights count what was placed.
fn check_plants<'a>(content: &'a Content, column: &Column, grown: &mut HashMap<&'a str, usize>) {
    let pos = column.pos;
    let blocks = flat(column);
    let mut again = column.clone();
    again.recompute_heights(|state| content.blocks.props(state).light_filter > 0);
    assert!(again == *column, "old heights in {pos:?}");
    for (&below, &state) in blocks.iter().zip(&blocks[COLUMN_AREA..]) {
        for (name, props) in content.features.iter() {
            let (block, stacked) = match props.shape {
                FeatureShape::Plant { block } => (block, false),
                FeatureShape::Stack { block, .. } => (block, true),
                _ => continue,
            };
            if state == block {
                assert!(
                    props.on.contains(&below) || stacked && below == block,
                    "{name} on {} in {pos:?}",
                    content.blocks.name(below)
                );
                *grown.entry(name).or_insert(0) += 1;
            }
        }
        let grows = matches!(content.blocks.behaviour(below), Some(Behaviour::Spreads(_)));
        let kept_dark = content.blocks.props(state).light_filter == 15;
        assert!(!(kept_dark && grows), "covered grass in {pos:?}");
    }
}

#[test]
fn plants_stand_on_their_ground() {
    let content = content();
    let mut grown = HashMap::new();
    for (seed, first) in AREAS {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        for pos in (0..16).map(|i| first.offset(i % 4, i / 4)) {
            check_plants(&content, &generator.generate(pos), &mut grown);
        }
    }
    let kinds = (content.features.iter())
        .filter(|(_, props)| props.shape.reach() == 0)
        .count();
    assert_eq!(grown.len(), kinds, "{grown:?}");
}

/// The brief: one ruin in each region of 256 blocks, wherever there is level land.
#[test]
fn a_region_has_at_most_one_ruin_and_most_on_land_have_one() {
    let content = content();
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
    let features = &generator.features;
    let land = &generator.terrain.land;
    let group = features.groups().find(Group::is_ruin).unwrap();
    assert_eq!(group.every, 256);
    let (mut chosen, mut found) = (0, 0);
    for number in 0..64 {
        let corner = ColumnPos::new((number % 8 - 4) * 8, (number / 8 - 4) * 8);
        let regions: Vec<_> = (0..64)
            .map(|i| corner.offset(i % 8, i / 8))
            .map(|pos| {
                (
                    pos,
                    ruin::region(features, &group, land, &mut Vec::new(), pos),
                )
            })
            .collect();
        // All columns of a region agree.
        assert!(regions.iter().all(|(_, region)| *region == regions[0].1));
        let with = (regions.iter())
            .filter(|(pos, region)| region.is_in(*pos))
            .collect::<Vec<_>>();
        assert!(with.len() <= 1);
        // Nor has any other column one. Making all their terrain takes a while.
        if number % 16 == 9 {
            for (pos, region) in &regions {
                let ruin = Ruin::find(features, &group, *region, &generator.terrain(*pos));
                assert!(ruin.is_none() || region.is_in(*pos), "one more in {pos:?}");
            }
        }
        for (pos, region) in with {
            chosen += 1;
            let terrain = generator.terrain(*pos);
            let Some(ruin) = Ruin::find(features, &group, *region, &terrain) else {
                continue;
            };
            found += 1;
            let column = generator.generate(*pos);
            let FeatureShape::Ruin { ref walls, .. } = ruin.props.shape else {
                panic!("not a ruin");
            };
            let laid = flat(&column).iter().filter(|s| walls.contains(s)).count();
            assert!(laid > 20, "{laid} blocks in {pos:?}");
            // Nothing grows on its floor, and no tree in it.
            check_plants(&content, &column, &mut HashMap::new());
            for whole in (All {
                generator: &generator,
            })
            .of(*pos)
            {
                let origin = pos.section(0).origin();
                let [x, _, z] = whole.base;
                assert!(
                    !ruin.covers(x - origin.x, z - origin.z),
                    "in a ruin: {x} {z}"
                );
            }
        }
    }
    // Half of this area is sea.
    assert!(chosen >= 32, "{chosen}");
    assert!(found * 10 >= chosen * 8, "{found} of {chosen}");
}

/// No block of a shape is further from its trunk than the shape says, for the largest there are.
#[test]
fn shapes_stay_within_their_reach() {
    let content = content();
    for (name, props) in content.features.iter() {
        let reach = props.shape.reach();
        assert!(reach <= SECTION_SIZE, "{name}");
        let mut furthest = 0;
        for i in 0..2000 {
            let mut dice = Dice::new(i, 1, 5, -7);
            shapes::draw(
                &props.shape,
                &content.blocks,
                &mut dice,
                &mut |[x, y, z], _, _| {
                    furthest = furthest.max(x.abs()).max(z.abs());
                    assert!((-GROUND..TALLEST).contains(&y), "{name}: {y}");
                },
            );
        }
        assert!(furthest <= reach, "{name}: {furthest} of {reach}");
    }
}

/// The largest that a pack may ask for.
#[test]
fn a_feature_cannot_be_wider_than_a_column() {
    let most = r#"{
        "giant": (
            shape: Tree(crown: Clouds, trunk: "log", leaves: "leaves",
                height: (min: 24, max: 24), width: (min: 6, max: 6)),
            on: ["grass_block"], every: 4, biomes: {"plains": 0.9},
        ),
        "rock": (
            shape: Boulder(blocks: ["stone"], radius: (min: 6, max: 6)),
            on: ["grass_block"], every: 4, biomes: {"plains": 0.5},
        ),
    }"#;
    let content = with_features(most);
    let mut furthest = 0;
    for (_, props) in content.features.iter() {
        for i in 0..300 {
            let mut dice = Dice::new(i, 1, 5, -7);
            shapes::draw(
                &props.shape,
                &content.blocks,
                &mut dice,
                &mut |[x, _, z], _, _| {
                    furthest = furthest.max(x.abs()).max(z.abs());
                },
            );
        }
    }
    assert!((8..=SECTION_SIZE).contains(&furthest), "{furthest}");
    // And with them the columns still come out.
    let generator = TerrainGenerator::new(1, content).unwrap();
    generator.generate(ColumnPos::new(-12, -1));
}
