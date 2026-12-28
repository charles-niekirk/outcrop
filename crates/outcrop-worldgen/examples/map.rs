//! Draws generated terrain from above, or a vertical slice through it.
//!
//! ```bash
//! cargo run --release -p outcrop-worldgen --example map -- --seed 1 --out out/map.png
//! cargo run --release -p outcrop-worldgen --example map -- --seed 1 --slice 0 --out out/slice.png
//! ```

use std::error::Error;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use clap::Parser;
use outcrop_content::{Content, Tint};
use outcrop_protocol::ColumnGenerator;
use outcrop_types::{BlockPos, ColumnPos, MAX_Y, MIN_Y, SEA_LEVEL, SECTION_SIZE};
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
    /// World x and z of the middle.
    #[arg(long, num_args = 2, value_names = ["X", "Z"], default_values_t = [0, 0], allow_negative_numbers = true)]
    center: Vec<i32>,
    /// Draw the slice along x at this z instead, one pixel per block.
    #[arg(long, value_name = "Z", allow_negative_numbers = true)]
    slice: Option<i32>,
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
        None => map(&generator, &content, first, columns),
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

fn map(generator: &TerrainGenerator, content: &Content, first: ColumnPos, columns: i32) -> Image {
    const SIZE: usize = SECTION_SIZE as usize;
    let width = columns as usize * SIZE;
    let mut heights = vec![0; width * width];
    // One thread per group of column rows. The order does not matter to the generator.
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let rows = (columns as usize).div_ceil(threads);
    thread::scope(|scope| {
        for (group, heights) in heights.chunks_mut(rows * SIZE * width).enumerate() {
            scope.spawn(move || {
                for (row, heights) in heights.chunks_mut(SIZE * width).enumerate() {
                    for i in 0..columns {
                        let pos = first.offset(i, (group * rows + row) as i32);
                        let column = generator.generate(pos);
                        let origin = pos.section(0).origin();
                        for z in 0..SECTION_SIZE {
                            for x in 0..SECTION_SIZE {
                                let at = z as usize * width + (i * SECTION_SIZE + x) as usize;
                                heights[at] = ground(&column, content, origin.x + x, origin.z + z);
                            }
                        }
                    }
                }
            });
        }
    });
    let height = |x: usize, z: usize| heights[z.min(width - 1) * width + x.min(width - 1)];
    let pixels = (0..width * width)
        .map(|i| {
            let (x, z) = (i % width, i / width);
            // Lit from the north-west.
            let slope = height(x + 1, z + 1) - height(x, z);
            let light = (1.0 + 0.12 * slope as f32).clamp(0.45, 1.5);
            shade(color(height(x, z)), light)
        })
        .collect();
    Image {
        width,
        height: width,
        pixels,
    }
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
