//! The same seed gives the same world on every system, in every order and on any number of
//! threads.
//!
//! CI compares the hashes on x86-64 Linux and Windows, and `cargo xtask check` on Apple silicon.
//! If one differs on a single system, look at `noise::tests::bits_are_the_same_everywhere`
//! first. If they change because terrain was meant to change, raise `VERSION` in `lib.rs`.

use std::path::Path;
use std::sync::Arc;
use std::thread;

use outcrop_content::Content;
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{BiomeId, BlockPos, BlockState, ColumnPos, SECTION_SIZE, SECTION_VOLUME};
use outcrop_world::Column;
use outcrop_worldgen::TerrainGenerator;
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

/// Hashes blocks and biomes by name, so that adding one to the packs changes nothing here unless it
/// is in the terrain. Nor does a new property of a block that is there: its default state goes by the
/// name alone.
struct Hasher {
    names: Vec<u32>,
    biomes: Vec<u32>,
}

impl Hasher {
    fn new(content: &Content) -> Self {
        let name = |i| {
            let state = BlockState(i as u16);
            let full = content.blocks.name(state);
            let (block, _) = full.split_once('[').unwrap_or((&full, ""));
            if content.blocks.state(block) == Some(state) {
                block.to_owned()
            } else {
                full.to_string()
            }
        };
        Self {
            names: (0..content.blocks.len())
                .map(|i| xxh3_64(name(i).as_bytes()) as u32)
                .collect(),
            biomes: (0..content.biomes.len())
                .map(|i| content.biomes.name(BiomeId(i as u8)).unwrap_or_default())
                .map(|name| xxh3_64(name.as_bytes()) as u32)
                .collect(),
        }
    }

    fn hash(&self, column: &Column) -> u64 {
        let mut hash = Xxh3::new();
        let mut blocks = [BlockState::AIR; SECTION_VOLUME];
        let mut bytes = vec![[0; 4]; SECTION_VOLUME];
        for section in &column.sections {
            section.copy_to(&mut blocks);
            for (bytes, state) in bytes.iter_mut().zip(&blocks) {
                *bytes = self.names[state.index()].to_le_bytes();
            }
            hash.update(bytes.as_flattened());
        }
        for z in 0..SECTION_SIZE {
            for x in 0..SECTION_SIZE {
                hash.update(&column.height(x, z).to_le_bytes());
            }
        }
        for z in 0..SECTION_SIZE {
            for x in 0..SECTION_SIZE {
                hash.update(&self.biomes[column.biome(x, z).index()].to_le_bytes());
            }
        }
        hash.digest()
    }
}

/// The last two are 32 million blocks out, and the last column that `i32` can address.
const PLACES: [(i32, i32); 7] = [
    (0, 0),
    (-1, -1),
    (38, 35),
    (-39, -21),
    (40_000, -35_000),
    (-1_000_000, 1_000_000),
    (67_108_863, -67_108_864),
];

const HASHES: [(u64, [u64; PLACES.len()]); 3] = [
    (
        1,
        [
            0xB3A8_7DDA_6BC7_7F42,
            0x08D9_9371_D6D2_650C,
            0x7FF5_D063_CF20_0622,
            0x662D_6A95_05D5_41C2,
            0x56BD_D4E8_D14F_FEDF,
            0x14C1_6D90_0789_5C85,
            0x9DD2_3AA5_B4E3_B4A7,
        ],
    ),
    (
        0,
        [
            0xEE83_7865_8B16_1362,
            0x3C00_2E20_D0A1_C53E,
            0x46F3_FE4E_92ED_FA50,
            0x84AC_42D7_5095_A2A8,
            0xD762_7172_240F_D0B7,
            0x9489_4417_9D36_E563,
            0xF34B_CF23_77AB_B643,
        ],
    ),
    (
        0xFEDC_BA98_7654_3210,
        [
            0x3DB7_9AD2_4E0C_1F38,
            0x5A27_75E8_FC2E_3A6F,
            0x4B9A_67A1_38AF_B222,
            0x567E_8E73_01B7_89DB,
            0x2475_8A31_01B6_3223,
            0x70FD_8951_93FF_FF03,
            0x798B_BAF3_A653_B364,
        ],
    ),
];

const SPAWNS: [(u64, BlockPos); 3] = [
    (1, BlockPos::new(1, 68, 1)),
    (3, BlockPos::new(-319, 69, 321)),
    (0xFEDC_BA98_7654_3210, BlockPos::new(1, 106, 33)),
];

#[test]
fn hashes_match_on_every_system() {
    let content = content();
    let hasher = Hasher::new(&content);
    let actual = HASHES.map(|(seed, _)| {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        let hashes = PLACES.map(|(x, z)| hasher.hash(&generator.generate(ColumnPos::new(x, z))));
        (seed, hashes)
    });
    assert!(actual == HASHES, "the hashes are now {actual:#018x?}");
}

#[test]
fn spawn_points_match_on_every_system() {
    let content = content();
    let actual = SPAWNS.map(|(seed, _)| {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        (seed, generator.spawn_point())
    });
    assert_eq!(actual, SPAWNS);
}

/// The numbers 0 to `len` in an order that depends on `seed`.
fn shuffled(len: usize, mut seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    for i in (1..len).rev() {
        // xorshift
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        order.swap(i, (seed >> 16) as usize % (i + 1));
    }
    order
}

#[test]
fn order_and_threads_do_not_matter() {
    // More columns than the cache holds, so some are made again after they were dropped.
    const EDGE: i32 = 18;
    let content = content();
    let places: Vec<_> = (0..EDGE * EDGE)
        .map(|i| ColumnPos::new(i % EDGE + 28, i / EDGE + 28))
        .collect();
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
    let expected: Vec<_> = places.iter().map(|&pos| generator.generate(pos)).collect();

    for threads in [1, 6] {
        let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
        thread::scope(|scope| {
            for thread in 1..=threads {
                let (generator, places, expected) = (&generator, &places, &expected);
                // Every thread makes every column, so they also race for the same ones.
                scope.spawn(move || {
                    for i in shuffled(places.len(), thread * 0x9E37_79B9) {
                        assert!(
                            generator.generate(places[i]) == expected[i],
                            "{:?} differs with {threads} threads",
                            places[i]
                        );
                    }
                });
            }
        });
    }
}

#[test]
fn seeds_give_different_worlds() {
    let content = content();
    let column = |seed| {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        generator.generate(ColumnPos::new(3, 4))
    };
    assert!(column(1) != column(2));
    // The upper half of the seed counts too.
    assert!(column(1) != column(1 | 1 << 40));
}
