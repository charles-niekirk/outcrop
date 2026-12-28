//! Biomes: how much there is of each, what lies between them, and what they are made of.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use outcrop_content::Content;
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{BiomeId, BlockPos, ColumnPos, SEA_LEVEL, SECTION_SIZE};
use outcrop_world::Column;
use outcrop_worldgen::TerrainGenerator;

fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

/// A column as an old world gives it: with blocks, but nobody has said which biomes it has.
fn without_biomes(pos: ColumnPos) -> Column {
    let mut column = Column::empty(pos);
    column.biomes_mut().fill(BiomeId::UNKNOWN);
    column
}

/// A square of columns next to each other, before caves and ores: these tests are about the
/// land, and an opening is not a cliff of it.
struct Area {
    first: ColumnPos,
    edge: i32,
    columns: Vec<Column>,
}

impl Area {
    fn new(generator: &TerrainGenerator, first: ColumnPos, edge: i32) -> Self {
        let columns = (0..edge * edge)
            .map(|i| generator.surface_only(first.offset(i % edge, i / edge)))
            .collect();
        Self {
            first,
            edge,
            columns,
        }
    }

    /// Blocks along one side.
    fn blocks(&self) -> i32 {
        self.edge * SECTION_SIZE
    }

    /// By block column, counted from the first.
    fn column(&self, x: i32, z: i32) -> &Column {
        &self.columns[(z / SECTION_SIZE * self.edge + x / SECTION_SIZE) as usize]
    }

    fn height(&self, x: i32, z: i32) -> i32 {
        self.column(x, z).height(x, z)
    }

    fn biome(&self, x: i32, z: i32) -> BiomeId {
        self.column(x, z).biome(x, z)
    }

    fn top(&self, x: i32, z: i32) -> BlockPos {
        let origin = self.first.section(0).origin();
        BlockPos::new(origin.x + x, self.height(x, z) - 1, origin.z + z)
    }
}

/// In a square of 16,000 blocks there is at least 4% of each biome, for any seed.
#[test]
fn every_biome_has_a_fair_share() {
    const EDGE: i32 = 60;
    // Every ninth column, which is 288 blocks.
    const APART: i32 = 9;
    let content = content();
    for seed in [1, 2, 3, 0xFEDC_BA98_7654_3210] {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        let mut counts = vec![0; content.biomes.len()];
        for i in 0..EDGE * EDGE {
            let at = |i: i32| (i - EDGE / 2) * APART;
            let mut column = without_biomes(ColumnPos::new(at(i % EDGE), at(i / EDGE)));
            generator.fill_biomes(&mut column);
            for biome in column.biomes().iter() {
                counts[biome.index()] += 1;
            }
        }
        let all: usize = counts.iter().sum();
        for (i, count) in counts.into_iter().enumerate() {
            let share = count as f64 / all as f64;
            let name = content.biomes.name(BiomeId(i as u8)).unwrap();
            assert!(share >= 0.04, "seed {seed}: {share:.3} of {name}");
        }
    }
}

/// The base pack, but no biome changes the shape of the land.
fn without_relief() -> Arc<Content> {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base/data");
    let pack = tempfile::tempdir().unwrap();
    for folder in ["blocks", "biomes"] {
        let to = pack.path().join("data").join(folder);
        fs::create_dir_all(&to).unwrap();
        for file in fs::read_dir(data.join(folder)).unwrap() {
            let file = file.unwrap();
            let text = fs::read_to_string(file.path()).unwrap();
            let kept = text.lines().filter(|l| !l.trim().starts_with("relief:"));
            let text: String = kept.flat_map(|line| [line, "\n"]).collect();
            fs::write(to.join(file.file_name()), text).unwrap();
        }
    }
    Content::load(&[pack.path().to_owned()]).unwrap()
}

/// From one block to the next across the border of two biomes, the ground rises or falls by no
/// more than 3, unless there is a cliff in that place also without them. How far a border can move
/// the ground at most is tested in `biome`.
#[test]
fn no_border_is_a_cliff() {
    const HIGHEST: i32 = 3;
    let (content, plain) = (content(), without_relief());
    let (mut borders, mut cliffs) = (0, 0);
    for seed in [1, 2, 3] {
        let generator = TerrainGenerator::new(seed, Arc::clone(&content)).unwrap();
        let plain = TerrainGenerator::new(seed, Arc::clone(&plain)).unwrap();
        for i in 0..64 {
            let first = ColumnPos::new(i % 8 * 40 - 160, i / 8 * 40 - 160);
            let area = Area::new(&generator, first, 6);
            let mut plain_area = None;
            let end = area.blocks() - 1;
            for (x, z) in (0..end).flat_map(|z| (0..end).map(move |x| (x, z))) {
                for (nx, nz) in [(x + 1, z), (x, z + 1)] {
                    if area.biome(x, z) == area.biome(nx, nz) {
                        continue;
                    }
                    borders += 1;
                    if (area.height(x, z) - area.height(nx, nz)).abs() <= HIGHEST {
                        continue;
                    }
                    cliffs += 1;
                    let plain = plain_area.get_or_insert_with(|| Area::new(&plain, first, 6));
                    let around = |v: i32| (v - 8).max(0)..(v + 8).min(end);
                    let is_cliff = around(z).any(|z| {
                        around(x).any(|x| {
                            let here = plain.height(x, z);
                            let beside = [plain.height(x + 1, z), plain.height(x, z + 1)];
                            beside.iter().any(|other| (here - other).abs() > HIGHEST)
                        })
                    });
                    assert!(is_cliff, "seed {seed}: {:?}", area.top(x, z));
                }
            }
        }
    }
    assert!(borders > 10_000, "{borders}");
    assert!(cliffs * 1000 < borders, "{cliffs} of {borders}");
}

/// The biomes that an old world is given are those of a new one, and those that are known stay.
#[test]
fn unknown_biomes_are_filled_in() {
    let generator = TerrainGenerator::new(1, content()).unwrap();
    // More than one biome in some of them.
    let mut mixed = 0;
    for i in 0..400 {
        let pos = ColumnPos::new(i % 20 - 10, i / 20 - 10);
        let made = generator.generate(pos);
        let mut old = without_biomes(pos);
        old.biomes_mut()[77] = BiomeId(200);
        generator.fill_biomes(&mut old);
        assert_eq!(old.biomes()[77], BiomeId(200));
        old.biomes_mut()[77] = made.biomes()[77];
        assert_eq!(old.biomes(), made.biomes(), "{pos:?}");
        mixed += usize::from(made.biomes().iter().any(|&b| b != made.biomes()[0]));

        let known = made.clone();
        generator.fill_biomes(&mut old);
        assert!(old.biomes() == known.biomes());
    }
    assert!(mixed > 20, "{mixed}");
}

/// Sand lies at the water and in the desert. Of all other dry sand hardly any is further than 16
/// blocks from the sea, where a fifth was when only the height counted.
#[test]
fn sand_lies_at_the_water() {
    const FAR: i32 = 16;
    let content = content();
    let sand = content.blocks.state("sand").unwrap();
    let desert = content.biomes.id("desert").unwrap();
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
    let area = Area::new(&generator, ColumnPos::new(-16, -16), 32);
    let is_wet = |x: i32, z: i32| {
        area.height(x, z) <= SEA_LEVEL + 1 && {
            let top = area.column(x, z).get(area.top(x, z));
            !content.blocks.props(top).collision
        }
    };
    let (mut dry, mut far) = (0, 0);
    let inner = FAR..area.blocks() - FAR;
    for (x, z) in inner
        .clone()
        .flat_map(|z| inner.clone().map(move |x| (x, z)))
    {
        let is_sand = area.column(x, z).get(area.top(x, z)) == sand;
        if !is_sand || area.biome(x, z) == desert {
            continue;
        }
        dry += 1;
        let near = |z: i32| (x - FAR..=x + FAR).any(|x| is_wet(x, z));
        far += usize::from(!(z - FAR..=z + FAR).any(near));
    }
    assert!(dry > 5000, "{dry}");
    assert!(far * 50 < dry, "{far} of {dry}");
}
