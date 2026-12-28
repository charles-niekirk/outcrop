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
mod font;
mod frozen;
mod glass;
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
mod torch;
mod ui;
mod water;
mod wood;

#[cfg(test)]
mod tests;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use outcrop_content::Content;

use canvas::{Canvas, SIZE};

type Painter = fn() -> Canvas;

/// Every block texture of the base pack, by name.
/// Those of the interface have sizes of their own and are in [`ui::paint_all`].
const PAINTERS: &[(&str, Painter)] = &[
    ("block/bedrock", rock::bedrock),
    ("block/bricks", brick::bricks),
    ("block/clay", soil::clay),
    ("block/coal_ore", ore::coal),
    ("block/cobble", rock::cobble),
    ("block/copper_ore", ore::copper),
    ("block/dirt", soil::dirt),
    ("block/emberbell", plants::emberbell),
    ("block/glass", glass::glass),
    ("block/gold_ore", ore::gold),
    ("block/grass_block_side", soil::grass_side),
    ("block/grass_block_top", soil::grass_top),
    ("block/grass_tuft", plants::grass_tuft),
    ("block/gravel", soil::gravel),
    ("block/ice", frozen::ice),
    ("block/iron_ore", ore::iron),
    ("block/lava", lava::lava),
    ("block/leaves", leaves::leaves),
    ("block/log_side", wood::log_side),
    ("block/log_top", wood::log_top),
    ("block/planks", wood::planks),
    ("block/sand", sand::sand),
    ("block/sandstone", sand::sandstone),
    ("block/snow_block", frozen::snow),
    ("block/starstone_ore", ore::starstone),
    ("block/stone", rock::stone),
    ("block/torch", torch::torch),
    ("block/unknown", placeholder::unknown),
    ("block/water", water::water),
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
        save(path, &sheet::draw(&content, &paint_all())?.encode()?)?;
        println!("contact sheet: {}", path.display());
    }
    Ok(())
}

fn base_pack() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/base")
}

fn paint_all() -> Vec<(&'static str, Canvas)> {
    PAINTERS
        .iter()
        .map(|&(name, paint)| (name, paint()))
        .collect()
}

/// The bytes of every file, by name: blocks and interface.
fn encode_all() -> Result<Vec<(&'static str, Vec<u8>)>> {
    let mut files = Vec::new();
    for (name, canvas) in paint_all() {
        files.push((name, encode(&canvas)?));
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

fn encode(canvas: &Canvas) -> Result<Vec<u8>> {
    encode_pixels(SIZE as u32, SIZE as u32, canvas.bytes())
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
