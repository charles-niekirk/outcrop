//! Draws generated terrain from above, by height or by biome, or a vertical slice through it.
//!
//! ```bash
//! cargo run --release -p outcrop-worldgen --example map -- --seed 1 --out out/map.png
//! cargo run --release -p outcrop-worldgen --example map -- --seed 1 --biomes --size 16000 --scale 16 --out out/biomes.png
//! cargo run --release -p outcrop-worldgen --example map -- --seed 1 --slice 0 --out out/slice.png
//! ```
//!
//! A map also says how much of it each biome covers.

use std::error::Error;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use clap::Parser;
use outcrop_content::{Content, Tint};
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{BiomeId, BlockPos, ColumnPos, MAX_Y, MIN_Y, SEA_LEVEL, SECTION_SIZE};
use outcrop_world::Column;
use outcrop_worldgen::TerrainGenerator;

#[derive(Parser)]
struct Args {
    #[arg(long, default_value_t = 1)]
    seed: u64,
    #[arg(long, value_name = "FILE")]
    out: PathBuf,
    /// Edge length in blocks, rounded up to whole columns.
    #[arg(long, default_value_t = 2048, value_parser = clap::value_parser!(u32).range(1..=16384))]
    size: u32,
    /// Blocks per pixel of a map along each side: 1, 2, 4, 8, 16 or 32.
    #[arg(long, default_value_t = 1, value_parser = scale)]
    scale: u32,
    /// Draw a map by biome instead of by height.
    #[arg(long)]
    biomes: bool,
    /// World x and z of the middle.
    #[arg(long, num_args = 2, value_names = ["X", "Z"], default_values_t = [0, 0], allow_negative_numbers = true)]
    center: Vec<i32>,
    /// Draw the slice along x at this z instead, one pixel per block.
    #[arg(long, value_name = "Z", allow_negative_numbers = true)]
    slice: Option<i32>,
}

fn scale(text: &str) -> Result<u32, String> {
    let scale = text.parse().ok();
    scale
        .filter(|&scale: &u32| scale.is_power_of_two() && scale <= SECTION_SIZE as u32)
        .ok_or_else(|| "is a power of two up to 32".into())
}

type Rgb = [u8; 3];

struct Image {
    width: usize,
    height: usize,
    pixels: Vec<Rgb>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    let content = Content::load(&[pack])?;
    let generator = TerrainGenerator::new(args.seed, Arc::clone(&content))?;

    let columns = args.size.div_ceil(SECTION_SIZE as u32) as i32;
    let corner = |center: i32| (center >> 5) - columns / 2;
    let first = ColumnPos::new(corner(args.center[0]), corner(args.center[1]));
    let image = match args.slice {
        Some(z) => slice(&generator, &content, first.x, columns, z),
        None => map(&generator, &content, first, columns, &args),
    };
    if let Some(folder) = args.out.parent() {
        fs::create_dir_all(folder)?;
    }
    image.save(&args.out)
}

impl Image {
    fn save(&self, path: &Path) -> Result<(), Box<dyn Error>> {
        let file = BufWriter::new(File::create(path)?);
        let mut encoder = png::Encoder::new(file, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(self.pixels.as_flattened())?;
        writer.finish()?;
        Ok(())
    }
}

/// Height of the solid ground, below any water.
fn ground(column: &Column, content: &Content, x: i32, z: i32) -> i32 {
    let solid = |y: &i32| {
        let state = column.get(BlockPos::new(x, *y, z));
        content.blocks.props(state).collision
    };
    (MIN_Y..column.height(x, z))
        .rev()
        .find(solid)
        .unwrap_or(MIN_Y)
}

/// What a map shows of one place.
#[derive(Clone, Copy, Default)]
struct Spot {
    ground: i32,
    biome: BiomeId,
}

fn map(
    generator: &TerrainGenerator,
    content: &Content,
    first: ColumnPos,
    columns: i32,
    args: &Args,
) -> Image {
    let scale = args.scale as usize;
    let size = SECTION_SIZE as usize / scale;
    let width = columns as usize * size;
    let mut spots = vec![Spot::default(); width * width];
    // One thread per group of column rows. The order does not matter to the generator.
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let rows = (columns as usize).div_ceil(threads);
    thread::scope(|scope| {
        for (group, spots) in spots.chunks_mut(rows * size * width).enumerate() {
            scope.spawn(move || {
                for (row, spots) in spots.chunks_mut(size * width).enumerate() {
                    for i in 0..columns {
                        let pos = first.offset(i, (group * rows + row) as i32);
                        let column = generator.generate(pos);
                        let origin = pos.section(0).origin();
                        for z in 0..size {
                            for x in 0..size {
                                let at = z * width + i as usize * size + x;
                                let [x, z] = [x, z].map(|v| (v * scale) as i32);
                                let (x, z) = (origin.x + x, origin.z + z);
                                spots[at] = Spot {
                                    ground: ground(&column, content, x, z),
                                    biome: column.biome(x, z),
                                };
                            }
                        }
                    }
                }
            });
        }
    });
    print_shares(&spots, content);
    let spot = |x: usize, z: usize| spots[z.min(width - 1) * width + x.min(width - 1)];
    let pixels = (0..width * width)
        .map(|i| {
            let (x, z) = (i % width, i / width);
            // Lit from the north-west.
            let here = spot(x, z);
            let slope = (spot(x + 1, z + 1).ground - here.ground) as f32 / args.scale as f32;
            let light = (1.0 + 0.12 * slope).clamp(0.45, 1.5);
            if !args.biomes {
                return shade(color(here.ground), light);
            }
            // Water is darker, so that coasts show.
            let wet = if here.ground < SEA_LEVEL { 0.7 } else { 1.0 };
            shade(biome_color(here.biome), light * wet)
        })
        .collect();
    Image {
        width,
        height: width,
        pixels,
    }
}

#[expect(clippy::print_stdout, reason = "this is what the tool is for")]
fn print_shares(spots: &[Spot], content: &Content) {
    let mut counts = vec![0_usize; content.biomes.len()];
    for spot in spots {
        counts[spot.biome.index()] += 1;
    }
    for (i, count) in counts.into_iter().enumerate() {
        let name = content.biomes.name(BiomeId(i as u8)).unwrap_or("?");
        let share = 100.0 * count as f64 / spots.len() as f64;
        println!("{name:<16}{share:>6.1} %");
    }
}

/// Colours that are easy to tell apart, whatever the biomes are.
fn biome_color(biome: BiomeId) -> Rgb {
    const COLORS: [Rgb; 8] = [
        [226, 198, 116],
        [58, 124, 62],
        [146, 134, 128],
        [70, 122, 196],
        [152, 200, 96],
        [222, 236, 244],
        [196, 110, 80],
        [140, 96, 170],
    ];
    COLORS[biome.index() % COLORS.len()]
}

/// Blue below the sea, then green, brown and white.
fn color(y: i32) -> Rgb {
    const STOPS: [(i32, Rgb); 9] = [
        (0, [12, 28, 70]),
        (SEA_LEVEL - 12, [34, 84, 150]),
        (SEA_LEVEL - 1, [92, 164, 204]),
        (SEA_LEVEL, [222, 208, 150]),
        (SEA_LEVEL + 3, [130, 178, 88]),
        (SEA_LEVEL + 30, [66, 128, 58]),
        (SEA_LEVEL + 80, [142, 122, 88]),
        (SEA_LEVEL + 140, [160, 156, 152]),
        (SEA_LEVEL + 200, [250, 250, 252]),
    ];
    let i = STOPS.iter().filter(|(stop, _)| *stop <= y).count();
    let (low, high) = (STOPS[i.max(1) - 1], STOPS[i.min(STOPS.len() - 1)]);
    let span = (high.0 - low.0).max(1);
    let t = (y - low.0).clamp(0, span) as f32 / span as f32;
    std::array::from_fn(|c| (f32::from(low.1[c]) * (1.0 - t) + f32::from(high.1[c]) * t) as u8)
}

fn shade(color: Rgb, light: f32) -> Rgb {
    color.map(|c| (f32::from(c) * light).min(255.0) as u8)
}

fn slice(
    generator: &TerrainGenerator,
    content: &Content,
    first: i32,
    columns: i32,
    z: i32,
) -> Image {
    let width = (columns * SECTION_SIZE) as usize;
    let height = (MAX_Y - MIN_Y) as usize;
    let mut pixels = vec![[0; 3]; width * height];
    for i in 0..columns {
        let column = generator.generate(ColumnPos::new(first + i, z >> 5));
        let origin = column.pos.section(0).origin();
        for x in 0..SECTION_SIZE {
            for y in MIN_Y..MAX_Y {
                let state = column.get(BlockPos::new(origin.x + x, y, z));
                let props = content.blocks.props(state);
                let color = match props.tint {
                    _ if state.is_air() => [196, 222, 240],
                    Tint::Water => [52, 104, 176],
                    Tint::Lava => [226, 96, 24],
                    Tint::Grass | Tint::Foliage => [84, 164, 60],
                    Tint::None if props.hardness.is_infinite() => [20, 20, 20],
                    // Softer blocks are drawn in warmer colours.
                    Tint::None if props.hardness < 1.0 => [176, 138, 92],
                    Tint::None => [120, 120, 124],
                };
                let row = (MAX_Y - 1 - y) as usize;
                pixels[row * width + (i * SECTION_SIZE + x) as usize] = color;
            }
        }
    }
    Image {
        width,
        height,
        pixels,
    }
}
