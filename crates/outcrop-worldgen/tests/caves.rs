//! Caves, lava and ores: how much there is, where it lies, and what it never touches.

use std::path::Path;
use std::sync::Arc;

use outcrop_content::Content;
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, Direction, MIN_Y, SECTION_SIZE, SECTION_VOLUME,
    SECTIONS_PER_COLUMN,
};
use outcrop_world::Column;
use outcrop_worldgen::TerrainGenerator;

fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

/// 200 columns spread over 14,000 by 7,000 blocks: sea, plains and mountains.
fn spread() -> impl Iterator<Item = ColumnPos> {
    (0..200).map(|i| ColumnPos::new((i % 20 - 10) * 23, (i / 20 - 5) * 23))
}

/// Calls `each` with the height and the state of every block of a column.
fn blocks_of(column: &Column, mut each: impl FnMut(i32, usize, BlockState)) {
    let mut blocks = [BlockState::AIR; SECTION_VOLUME];
    for (i, section) in column.sections.iter().enumerate() {
        section.copy_to(&mut blocks);
        for (at, &state) in blocks.iter().enumerate() {
            let y = MIN_Y + i as i32 * SECTION_SIZE + at as i32 / (SECTION_SIZE * SECTION_SIZE);
            each(y, i * SECTION_VOLUME + at, state);
        }
    }
}

/// Every block of a column, by section and then in `LocalPos` order.
fn flat(column: &Column) -> Vec<BlockState> {
    let mut all = vec![BlockState::AIR; SECTION_VOLUME * SECTIONS_PER_COLUMN];
    blocks_of(column, |_, at, state| all[at] = state);
    all
}

/// Blocks of each ore in every 10,000 of rock, by heights of 32 blocks from the bottom of the
/// world: the design. It follows from `data/ores`: of the veins of an ore, `size` blocks each,
/// the share of its triangle that lies in a band falls into the 32 × 1024 blocks of the band.
/// Below the sea nearly all of a band is rock. Above it the rock lies mostly at the bottom of a
/// band, so only coal, which is at home there, is checked higher up.
const BANDS: [(i32, &[(&str, f64)]); 7] = [
    (-128, &[("gold", 1.1), ("starstone", 1.9)]),
    (-96, &[("gold", 3.2), ("starstone", 2.0)]),
    (-64, &[("gold", 3.6), ("iron", 2.9)]),
    (-32, &[("copper", 1.1), ("gold", 2.1), ("iron", 8.8)]),
    (0, &[("coal", 6.8), ("copper", 9.2), ("iron", 13.4)]),
    (32, &[("coal", 20.5), ("copper", 16.0), ("iron", 10.5)]),
    (64, &[("coal", 31.2)]),
];

#[test]
fn ores_lie_where_the_design_says() {
    let content = content();
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
    let ores: Vec<_> = content.ores.iter().collect();
    let stone = content.blocks.state("stone").unwrap();
    // By band: rock, and the blocks of each ore.
    let mut rock = [0_u64; 16];
    let mut counts = vec![[0_u64; 16]; ores.len()];
    for pos in spread() {
        blocks_of(&generator.generate(pos), |y, _, state| {
            let band = ((y - MIN_Y) / 32) as usize;
            let ore = ores.iter().position(|(_, ore)| ore.block == state);
            if let Some(ore) = ore {
                counts[ore][band] += 1;
            }
            rock[band] += u64::from(ore.is_some() || state == stone);
        });
    }
    let mut report = String::new();
    let mut wrong = 0;
    for (bottom, expected) in BANDS {
        let band = ((bottom - MIN_Y) / 32) as usize;
        for &(name, expected) in expected {
            let ore = ores.iter().position(|(ore, _)| *ore == name).unwrap();
            let found = counts[ore][band] as f64 * 10_000.0 / rock[band] as f64;
            report += &format!(
                "y {bottom} {name}: {found:.2} of {expected} ({} blocks)\n",
                counts[ore][band]
            );
            wrong += usize::from((found / expected - 1.0).abs() > 0.2);
        }
    }
    println!("{report}");
    assert_eq!(wrong, 0, "{report}");
}

/// Of all blocks below y 40, cave air is between 4% and 12%, lava not counted.
#[test]
fn a_fair_share_of_the_deep_is_cave() {
    let content = content();
    let lava = content.blocks.state("lava").unwrap();
    for seed in [1, 2, 3] {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        let (mut all, mut air, mut filled) = (0_u64, 0_u64, 0_u64);
        for pos in spread() {
            blocks_of(&generator.generate(pos), |y, _, state| {
                if y < 40 {
                    all += 1;
                    air += u64::from(state.is_air());
                    filled += u64::from(state == lava);
                }
            });
        }
        let [air, filled] = [air, filled].map(|n| n as f64 / all as f64);
        println!("seed {seed}: cave air {air:.4}, lava {filled:.4}");
        assert!((0.04..0.12).contains(&air), "seed {seed}: {air}");
        assert!(filled > 0.005, "seed {seed}: no lakes: {filled}");
    }
}

/// A square of columns next to each other, with and without caves.
struct Area {
    edge: i32,
    with: Vec<Vec<BlockState>>,
    without: Vec<Vec<BlockState>>,
}

impl Area {
    fn new(generator: &TerrainGenerator, first: ColumnPos, edge: i32) -> Self {
        let all = |make: &dyn Fn(ColumnPos) -> Column| {
            (0..edge * edge)
                .map(|i| flat(&make(first.offset(i % edge, i / edge))))
                .collect()
        };
        Self {
            edge,
            with: all(&|pos| generator.generate(pos)),
            without: all(&|pos| generator.surface_only(pos)),
        }
    }

    /// By block counted from the first column, with `y` from the bottom. `None` outside.
    fn get(&self, columns: &[Vec<BlockState>], [x, y, z]: [i32; 3]) -> Option<BlockState> {
        let side = self.edge * SECTION_SIZE;
        if !(0..side).contains(&x) || !(0..side).contains(&z) || y < 0 {
            return None;
        }
        let column = &columns[(z / SECTION_SIZE * self.edge + x / SECTION_SIZE) as usize];
        let [x, z] = [x, z].map(|v| (v % SECTION_SIZE) as usize);
        let (section, height) = (y as usize / 32, y as usize % 32);
        column
            .get(section * SECTION_VOLUME + (height * 32 + z) * 32 + x)
            .copied()
    }
}

/// Blocks of ground that are left under water, at the least.
const UNDER_WATER: i32 = 5;

/// Nothing that was taken out lies next to water or within [`UNDER_WATER`] blocks below it, and no
/// lava lies next to water, across column borders too.
#[test]
fn no_cave_and_no_lava_touches_water() {
    let content = content();
    let [water, lava] = ["water", "lava"].map(|name| content.blocks.state(name).unwrap());
    let carved = |with: BlockState, without: BlockState| {
        (with.is_air() || with == lava) && !without.is_air() && without != water
    };
    // Coasts, and columns that lie wholly in the sea.
    let (mut under_sea, mut lakes) = (0_u64, 0_u64);
    for (seed, first) in [
        (1, ColumnPos::new(-18, -18)),
        (3, ColumnPos::new(-8, -8)),
        (0xFEDC_BA98_7654_3210, ColumnPos::new(20, -30)),
    ] {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        let area = Area::new(&generator, first, 12);
        let side = area.edge * SECTION_SIZE;
        for z in 0..side {
            for x in 0..side {
                // The height of the lowest water above.
                let mut water_at = None;
                for y in (0..(SECTION_SIZE * SECTIONS_PER_COLUMN as i32)).rev() {
                    let at = |p| area.get(&area.with, p);
                    let with = at([x, y, z]).unwrap();
                    if with == water {
                        water_at = Some(y);
                    }
                    let without = area.get(&area.without, [x, y, z]).unwrap();
                    if let Some(water_at) = water_at
                        && carved(with, without)
                    {
                        assert!(
                            water_at - y > UNDER_WATER,
                            "seed {seed}: thin floor, {x} {y} {z} from {first:?}"
                        );
                        under_sea += 1;
                    }
                    lakes += u64::from(with == lava);
                    // Lava stands still where it was made: nothing open below it or beside it.
                    if with == lava {
                        for direction in Direction::ALL {
                            let (dx, dy, dz) = direction.offset();
                            let next = at([x + dx, y + dy, z + dz]);
                            assert!(
                                direction == Direction::Up || next.is_none_or(|n| !n.is_air()),
                                "seed {seed}: lava would flow, {x} {y} {z} from {first:?}"
                            );
                        }
                    }
                    if with != water && with != lava {
                        continue;
                    }
                    for direction in Direction::ALL {
                        let (dx, dy, dz) = direction.offset();
                        let near = [x + dx, y + dy, z + dz];
                        let Some(next) = at(near) else {
                            continue;
                        };
                        if with == water {
                            let without = area.get(&area.without, near).unwrap();
                            assert!(!carved(next, without), "a cave at the water {near:?}");
                        }
                        assert!(
                            !(with == lava && next == water),
                            "seed {seed}: lava at water, {near:?} from {first:?}"
                        );
                    }
                }
            }
        }
    }
    assert!(under_sea > 10_000, "no caves under the sea: {under_sea}");
    assert!(lakes > 10_000, "no lava: {lakes}");
}

/// Caves come out at the surface here and there, but not everywhere.
#[test]
fn some_caves_are_open_to_the_sky() {
    let content = content();
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
    let (mut all, mut open) = (0, 0);
    for pos in (0..400).map(|i| ColumnPos::new(i % 20 - 10, i / 20 - 10)) {
        let [with, without] = [generator.generate(pos), generator.surface_only(pos)];
        let origin = pos.section(0).origin();
        for z in 0..SECTION_SIZE {
            for x in 0..SECTION_SIZE {
                let (x, z) = (origin.x + x, origin.z + z);
                all += 1;
                open += usize::from(with.height(x, z) < without.height(x, z) - 1);
            }
        }
    }
    let share = open as f64 / f64::from(all);
    assert!((0.0005..0.05).contains(&share), "{share}");
}

/// Seeds where the best place by the surface alone is beside an opening or over a cave. Without
/// the guard in `spawn_in` the player would start there.
///
/// Such seeds move when caves do: take the guard out, and see which starts are different.
const GUARDED: [u64; 5] = [
    74,   // an opening where the player would stand
    959,  // the same
    1200, // an opening beside the place only
    707,  // a cave right below
    156,  // a cave below, to one side only
];

/// The place to start is on whole ground, not in or over the opening of a cave.
#[test]
fn starts_away_from_openings() {
    let content = content();
    for seed in (0..24).chain(GUARDED) {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        let spawn = generator.spawn_point();
        let column = generator.generate(spawn.column());
        let plain = generator.surface_only(spawn.column());
        for (dx, dz) in (-1..=1).flat_map(|z| (-1..=1).map(move |x| (x, z))) {
            let (x, z) = (spawn.x + dx, spawn.z + dz);
            assert_eq!(
                column.height(x, z),
                plain.height(x, z),
                "seed {seed}: an opening by {spawn:?}"
            );
            for y in spawn.y - 6..spawn.y {
                let block = column.get(BlockPos::new(x, y, z));
                assert!(!block.is_air(), "seed {seed}: a cave under {spawn:?}");
            }
        }
    }
}
