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
use outcrop_types::{BlockPos, BlockState, ColumnPos, SECTION_SIZE, SECTION_VOLUME};
use outcrop_world::Column;
use outcrop_worldgen::TerrainGenerator;
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

/// Hashes blocks by name, so that adding a block to the packs changes nothing here.
struct Hasher {
    names: Vec<u32>,
}

impl Hasher {
    fn new(content: &Content) -> Self {
        let name = |i| content.blocks.name(BlockState(i as u16));
        Self {
            names: (0..content.blocks.len())
                .map(|i| xxh3_64(name(i).as_bytes()) as u32)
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
            0x58BC_18A2_2825_5A75,
            0xE521_1509_088F_D3D8,
            0xD5CD_2C5A_E2C0_B1A5,
            0xDB37_CF03_9D08_1DC5,
            0x7ED6_F8EA_BB46_16ED,
            0x3C6C_8588_D8A0_25E6,
            0x22E0_F2CC_3801_4863,
        ],
    ),
    (
        0,
        [
            0x5EE8_48B9_74C4_1531,
            0x9D97_CC19_01AE_6B7A,
            0x0BD3_525D_6DF5_EC61,
            0x944C_7C12_6981_79BD,
            0x5247_BC39_8CCA_3CF2,
            0x79E0_92D2_4730_B447,
            0x03C9_6F29_335B_28C7,
        ],
    ),
    (
        0xFEDC_BA98_7654_3210,
        [
            0x48CE_4E67_E5F3_CFA9,
            0x16DF_DB5B_B06F_69A6,
            0x0D91_EC34_759B_F41C,
            0x0FC9_E639_0F0E_36D3,
            0xDCF5_5794_F505_9EA6,
            0xA5AF_09C8_AFEB_60A7,
            0xB68F_4563_876F_F2B4,
        ],
    ),
];

const SPAWNS: [(u64, BlockPos); 3] = [
    (1, BlockPos::new(1, 67, 1)),
    (3, BlockPos::new(-316, 68, 321)),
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
