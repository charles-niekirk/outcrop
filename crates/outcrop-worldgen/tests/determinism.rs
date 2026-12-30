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
            0x1E8C_A8BA_41FF_6D9E,
            0x97B7_2B3E_ECF4_7D5C,
            0xBC02_6536_83C3_E614,
            0xAE0A_4DEA_DAF1_75CE,
            0x8CD7_8776_7652_D842,
            0x6ACE_52B0_5D24_DC15,
            0xF8F2_1BB4_5312_0C67,
        ],
    ),
    (
        0,
        [
            0xAC17_9AD9_26A7_9CFA,
            0x2C48_1007_A84F_8100,
            0xB378_19F4_6346_2F4D,
            0xBA40_AB1A_EA98_6BFD,
            0x7009_EA8E_E050_309C,
            0x6F6C_A5C3_915C_DD26,
            0xC92B_96BE_CB8C_9F79,
        ],
    ),
    (
        0xFEDC_BA98_7654_3210,
        [
            0x5CE1_F9F6_6636_056E,
            0x5B63_451D_47DC_8F08,
            0x047A_24D7_BF7A_5F51,
            0xF103_71E9_5B4D_897E,
            0x6564_5A68_A2A9_3883,
            0xE580_A09D_61E2_B620,
            0x09C9_938D_515B_5A79,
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
    const EDGE: i32 = 20;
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
