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
            0xB56D_6CE6_2FC1_0869,
            0xDF09_0371_39EB_7A7B,
            0xBC50_1E7C_40DE_53FD,
            0x2F12_FB72_8320_C26A,
            0xB848_D10E_7C3E_318A,
            0xE286_3DE0_16CC_2CFC,
            0xE954_6BB7_84F4_BCDA,
        ],
    ),
    (
        0,
        [
            0x5FB0_9406_5E74_C28C,
            0x0B81_FD02_D2E6_C976,
            0x8F02_CAE2_6C2B_175E,
            0x448D_11F2_99ED_41A9,
            0xAAF6_459B_76C8_4998,
            0x04D0_F6F3_AA29_7E05,
            0x2C7C_0279_AF4D_56F8,
        ],
    ),
    (
        0xFEDC_BA98_7654_3210,
        [
            0xE656_3F48_62D0_54C9,
            0xB7EE_AE46_E896_DDC5,
            0xA193_ECD1_58CB_3100,
            0x0327_AA3A_A9C7_CF42,
            0xECCF_3A54_508B_BB94,
            0xA9FF_210D_79B9_04BA,
            0x7476_9371_9ADB_564D,
        ],
    ),
];

const SPAWNS: [(u64, BlockPos); 3] = [
    (1, BlockPos::new(1, 67, 1)),
    (3, BlockPos::new(-319, 69, 321)),
    (0xFEDC_BA98_7654_3210, BlockPos::new(-58, 96, -63)),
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
