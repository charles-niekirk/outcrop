//! `cargo xtask textures`: paints the textures of the base pack.
//!
//! Each material family has a module; they share the canvas, the noise and the palette. The
//! output is the same on every system: integer maths only, and stored (uncompressed) PNG.
//!
//! # Alpha
//!
//! | How the texture is drawn | Alpha |
//! | --- | --- |
//! | Opaque, untinted block | 255; the renderer does not read it |
//! | Opaque, tinted block | Tint mask: 255 takes the tint (grey), 0 stays as painted |
//! | Cutout | 0 (a hole) or 255 |
//! | Translucent | Opacity |
//!
//! `block/dirt` is the underside of the tinted grass block, so it is 0 throughout, although the
//! untinted dirt block shares it. Image viewers show it as empty.

mod brick;
mod canvas;
mod cells;
mod cracks;
mod crystal;
mod font;
mod frozen;
mod furniture;
mod glass;
mod items;
mod lava;
mod leaves;
mod noise;
mod ore;
mod palette;
mod placeholder;
mod plants;
mod rock;
mod sand;
mod sheet;
mod soil;
mod storage;
mod torch;
mod ui;
mod water;
mod wood;
mod wool;

#[cfg(test)]
mod tests;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use outcrop_content::Content;

use canvas::{Canvas, SIZE};

pub type Painter = fn() -> Canvas;

/// Every still block texture of the base pack, by name.
/// Those of items are in [`items::PAINTERS`], and the cracks in [`cracks::PAINTERS`].
/// Those of the interface have sizes of their own and are in [`ui::paint_all`].
const PAINTERS: &[(&str, Painter)] = &[
    ("block/basalt_glass", crystal::basalt_glass),
    ("block/bedrock", rock::bedrock),
    ("block/berry_bush", plants::berry_bush),
    ("block/black_wool", wool::black),
    ("block/blue_wool", wool::blue),
    ("block/bricks", brick::bricks),
    ("block/cactus_side", plants::cactus_side),
    ("block/cactus_top", plants::cactus_top),
    ("block/chest_front", furniture::chest_front),
    ("block/chest_side", furniture::chest_side),
    ("block/chest_top", furniture::chest_top),
    ("block/clay", soil::clay),
    ("block/coal_block", storage::coal),
    ("block/coal_ore", ore::coal),
    ("block/cobble", rock::cobble),
    ("block/copper_block", storage::copper),
    ("block/copper_ore", ore::copper),
    ("block/dead_bush", plants::dead_bush),
    ("block/dirt", soil::dirt),
    ("block/emberbell", plants::emberbell),
    ("block/emberstone", crystal::emberstone),
    ("block/fern", plants::fern),
    ("block/furnace_front", furniture::furnace_front),
    ("block/furnace_side", furniture::furnace_side),
    ("block/furnace_top", furniture::furnace_top),
    ("block/glass", glass::glass),
    ("block/gold_block", storage::gold),
    ("block/gold_ore", ore::gold),
    ("block/grass_block_side", soil::grass_side),
    ("block/grass_block_top", soil::grass_top),
    ("block/grass_tuft", plants::grass_tuft),
    ("block/gravel", soil::gravel),
    ("block/green_wool", wool::green),
    ("block/ice", frozen::ice),
    ("block/iron_block", storage::iron),
    ("block/iron_ore", ore::iron),
    ("block/leaves", leaves::leaves),
    ("block/log_side", wood::log_side),
    ("block/log_top", wood::log_top),
    ("block/moonpetal", plants::moonpetal),
    ("block/mossy_cobble", rock::mossy_cobble),
    ("block/pine_leaves", leaves::needles),
    ("block/pine_log_side", wood::pine_log_side),
    ("block/pine_log_top", wood::pine_log_top),
    ("block/pine_planks", wood::pine_planks),
    ("block/planks", wood::planks),
    ("block/red_wool", wool::red),
    ("block/sand", sand::sand),
    ("block/sandstone", sand::sandstone),
    ("block/skyflax", plants::skyflax),
    ("block/snow_block", frozen::snow),
    ("block/starstone_block", storage::starstone),
    ("block/starstone_ore", ore::starstone),
    ("block/stone", rock::stone),
    ("block/stone_bricks", rock::stone_bricks),
    ("block/torch", torch::torch),
    ("block/unknown", placeholder::unknown),
    ("block/wool", wool::white),
    ("block/workbench_side", furniture::workbench_side),
    ("block/workbench_top", furniture::workbench_top),
    ("block/yellow_wool", wool::yellow),
];

/// The name of a texture that moves, how many frames it has, and each frame by its number.
type Animated = (&'static str, u32, fn(u32) -> Canvas);

/// Every texture that moves.
const ANIMATED: &[Animated] = &[
    (
        "block/furnace_front_lit",
        furniture::FIRE_FRAMES,
        furniture::furnace_front_lit,
    ),
    ("block/lava", lava::FRAMES, lava::lava),
    ("block/water", water::FRAMES, water::water),
];

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Write nothing; fail if the textures on disk differ from what the painter makes.
    #[arg(long)]
    check: bool,
    /// Also write a contact sheet of the textures to this file.
    #[arg(long, value_name = "PNG")]
    sheet: Option<PathBuf>,
}

pub fn run(args: &Args) -> Result<()> {
    let folder = base_pack().join("textures");
    let count = encode_all()?.len();
    if args.check {
        check(&folder)?;
        println!("{count} textures are up to date");
    } else {
        let written = write(&folder)?;
        println!("{written} of {count} textures written");
    }
    if let Some(path) = &args.sheet {
        let content = Content::load(&[base_pack()])?;
        let families = sheet::families(&base_pack())?;
        save(
            path,
            &sheet::draw(&content, &paint_all(), &families)?.encode()?,
        )?;
        println!("contact sheet: {}", path.display());
    }
    Ok(())
}

fn base_pack() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/base")
}

/// A texture and its frames: one if it is still.
pub struct Texture {
    pub name: &'static str,
    pub frames: Vec<Canvas>,
}

/// All block textures, by name.
fn paint_all() -> Vec<Texture> {
    let still = PAINTERS.iter().map(|&(name, paint)| Texture {
        name,
        frames: vec![paint()],
    });
    let moving = ANIMATED.iter().map(|&(name, frames, paint)| Texture {
        name,
        frames: (0..frames).map(paint).collect(),
    });
    let mut all: Vec<_> = still.chain(moving).collect();
    all.sort_by_key(|texture| texture.name);
    all
}

/// The bytes of every file: blocks, items, cracks and interface.
fn encode_all() -> Result<Vec<(&'static str, Vec<u8>)>> {
    let mut files = Vec::new();
    for Texture { name, frames } in paint_all() {
        files.push((name, encode(&frames)?));
    }
    for &(name, paint) in items::PAINTERS.iter().chain(cracks::PAINTERS) {
        files.push((name, encode(&[paint()])?));
    }
    for (name, picture) in ui::paint_all() {
        let bytes = encode_pixels(picture.width, picture.height, picture.bytes())?;
        files.push((name, bytes));
    }
    Ok(files)
}

/// The file of a texture below the `textures` folder.
fn file(folder: &Path, name: &str) -> PathBuf {
    let mut path = folder.to_owned();
    path.extend(name.split('/'));
    path.set_extension("png");
    path
}

/// A block texture as the bytes of its file: its frames below each other.
fn encode(frames: &[Canvas]) -> Result<Vec<u8>> {
    let height = SIZE as u32 * u32::try_from(frames.len())?;
    let pixels: Vec<u8> = frames.iter().flat_map(Canvas::bytes).copied().collect();
    encode_pixels(SIZE as u32, height, &pixels)
}

/// An image as the bytes of its file.
///
/// The data is stored rather than compressed: a compressor may make different bytes after a
/// dependency changes or with other cargo features, and these files are a few hundred bytes of
/// pixels anyway.
fn encode_pixels(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::NoCompression);
    encoder.set_filter(png::Filter::NoFilter);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(bytes)
}

/// Writes the files that differ and returns how many there were.
fn write(folder: &Path) -> Result<usize> {
    let mut written = 0;
    for (name, bytes) in encode_all()? {
        let path = file(folder, name);
        if fs::read(&path).is_ok_and(|old| old == bytes) {
            continue;
        }
        save(&path, &bytes)?;
        written += 1;
    }
    Ok(written)
}

fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))
}

/// Fails, naming each file, if the folder does not hold exactly the painted textures.
fn check(folder: &Path) -> Result<()> {
    let mut problems = Vec::new();
    let mut expected = Vec::new();
    for (name, painted) in encode_all()? {
        let path = file(folder, name);
        match fs::read(&path) {
            Ok(bytes) if bytes == painted => {}
            Ok(_) => problems.push(format!("differs: {}", path.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                problems.push(format!("missing: {}", path.display()));
            }
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", path.display()));
            }
        }
        expected.push(path);
    }
    for path in files(folder)? {
        if !expected.contains(&path) {
            problems.push(format!("not painted by anything: {}", path.display()));
        }
    }
    if !problems.is_empty() {
        bail!(
            "textures are out of date; run `cargo xtask textures` and remove stray files\n{}",
            problems.join("\n")
        );
    }
    Ok(())
}

/// All files below a folder, hidden ones (such as `.DS_Store`) left out.
fn files(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("listing {}", folder.display()));
            }
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            } else {
                found.push(entry.path());
            }
        }
    }
    found.sort();
    Ok(found)
}
