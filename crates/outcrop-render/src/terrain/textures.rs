//! Block textures: PNG files to a texture array with mip levels.

use std::{
    fs::File,
    io::{BufRead, BufReader, Seek},
    path::{Path, PathBuf},
};

use outcrop_content::{Content, MAX_FRAMES, RenderLayer, Shape, TextureId};
use outcrop_types::{BlockState, Error, Result};

use super::animation::Strip;
use crate::Gpu;

/// Pixels along the side of a block texture.
pub(super) const SIZE: usize = 16;
/// Down to one pixel.
const LEVELS: usize = SIZE.ilog2() as usize + 1;

/// A pixel in linear colour and alpha, 0 to 1.
type Pixel = [f32; 4];

/// Bytes of pixels by mip level.
type Levels = [Vec<u8>; LEVELS];

/// The array has one layer per name in [`Content::textures`], at that number, and behind those one
/// for each further frame of the animated ones. At least one in all. The [`Strip`]s say, for each
/// name, where its frames lie.
pub(super) fn load(
    gpu: &Gpu,
    content: &Content,
    packs: &[PathBuf],
) -> Result<(wgpu::TextureView, Vec<Strip>)> {
    let names = content.textures();
    let limit = gpu.device.limits().max_texture_array_layers as usize;
    let too_many = |layers| {
        Error::Graphics(format!(
            "the block textures of the packs need {layers} layers, but {} takes at most {limit}",
            gpu.describe(),
        ))
    };
    if names.len() > limit {
        return Err(too_many(names.len()));
    }

    let mut levels = Levels::default();
    let mut further = Levels::default();
    let mut strips = Vec::with_capacity(names.len());
    let mut layers = names.len();
    for (index, (name, meaning)) in names.iter().zip(alpha_meanings(content)).enumerate() {
        // Fits: content takes at most `MAX_TEXTURES`.
        let animation = content.animation(TextureId(index as u16));
        let pixels = read(&find(packs, name)?, animation.is_some())?;
        let frames = pixels.len() / (SIZE * SIZE);
        strips.push(match animation {
            Some(animation) => Strip::moving(frames as u32, animation.frame_ms, layers as u32),
            None => Strip::STILL,
        });
        layers += frames - 1;
        if layers > limit {
            return Err(too_many(layers));
        }
        for (frame, pixels) in pixels.as_chunks::<{ SIZE * SIZE }>().0.iter().enumerate() {
            let into = if frame == 0 {
                &mut levels
            } else {
                &mut further
            };
            for (level, bytes) in into.iter_mut().zip(mip_levels(pixels, meaning)) {
                level.extend(bytes);
            }
        }
    }
    for (level, further) in levels.iter_mut().zip(further) {
        level.extend(further);
    }
    if strips.is_empty() {
        strips.push(Strip::STILL);
    }
    Ok((upload(gpu, "block textures", levels, layers), strips))
}

/// Textures that are no blocks', one layer for each, and whether each of their pixels is there.
/// At least one layer in all.
pub(crate) fn load_sprites(
    gpu: &Gpu,
    names: &[&str],
    packs: &[PathBuf],
) -> Result<(wgpu::TextureView, Vec<Strip>, Vec<Outline>)> {
    let limit = gpu.device.limits().max_texture_array_layers as usize;
    if names.len() > limit {
        return Err(Error::Graphics(format!(
            "the packs have {} pictures of items, but {} takes at most {limit}",
            names.len(),
            gpu.describe(),
        )));
    }
    let mut levels = Levels::default();
    let mut outlines = Vec::with_capacity(names.len());
    for name in names {
        let pixels = read(&find(packs, name)?, false)?;
        outlines.push(outline(&pixels));
        for (level, bytes) in levels.iter_mut().zip(mip_levels(&pixels, Alpha::Cutout)) {
            level.extend(bytes);
        }
    }
    let view = upload(gpu, "item textures", levels, names.len());
    Ok((view, vec![Strip::STILL; names.len().max(1)], outlines))
}

/// Which pixels of a texture there are, row by row from the top, a bit for each from the left.
pub(crate) type Outline = [u16; SIZE];

/// The same for a texture of a block, in its first frame.
pub(crate) fn outline_of(content: &Content, id: TextureId, packs: &[PathBuf]) -> Result<Outline> {
    let Some(name) = content.textures().get(id.index()) else {
        return Ok([0; SIZE]);
    };
    let animated = content.animation(id).is_some();
    Ok(outline(&read(&find(packs, name)?, animated)?))
}

fn outline(pixels: &[Pixel]) -> Outline {
    std::array::from_fn(|row| {
        let row = &pixels[row * SIZE..][..SIZE];
        let bits = (0..SIZE).filter(|&x| row[x][3] >= 0.5);
        bits.fold(0, |bits, x| bits | 1 << x)
    })
}

/// Makes an array of so many layers, or of one if there are none.
fn upload(gpu: &Gpu, label: &str, mut levels: Levels, layers: usize) -> wgpu::TextureView {
    let layers = layers.max(1);
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: SIZE as u32,
            height: SIZE as u32,
            depth_or_array_layers: layers as u32,
        },
        mip_level_count: LEVELS as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, bytes) in levels.iter_mut().enumerate() {
        let size = (SIZE >> level) as u32;
        bytes.resize(layers * (size * size * 4) as usize, 255);
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                mip_level: level as u32,
                ..texture.as_image_copy()
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: layers as u32,
            },
        );
    }
    texture.create_view(&wgpu::TextureViewDescriptor {
        // One layer alone would not be seen as an array.
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// The file of a texture. Names are unique across packs, but a pack may use the textures of
/// another, so all are searched.
fn find(packs: &[PathBuf], name: &str) -> Result<PathBuf> {
    let file = format!("textures/{name}.png");
    let mut candidates = packs.iter().map(|pack| pack.join(&file));
    candidates.find(|path| path.is_file()).ok_or_else(|| {
        let packs: Vec<_> = packs.iter().map(|p| p.display().to_string()).collect();
        Error::Content {
            message: format!("not found in {}", packs.join(", ")),
            file,
        }
    })
}

/// The pixels of all frames of a texture, one frame after the other.
fn read(path: &Path, animated: bool) -> Result<Vec<Pixel>> {
    let file = File::open(path).map_err(|source| Error::Io {
        path: path.to_owned(),
        source,
    })?;
    let rgba = decode(BufReader::new(file), animated).map_err(|message| Error::Content {
        file: path.display().to_string(),
        message,
    })?;
    let pixels = rgba.as_chunks::<4>().0.iter();
    Ok(pixels
        .map(|&[r, g, b, a]| [linear(r), linear(g), linear(b), f32::from(a) / 255.0])
        .collect())
}

/// Not [`crate::Image::load_png`], which believes whatever size the file claims. An `animated`
/// texture is a strip of frames, one below the other.
fn decode(file: impl BufRead + Seek, animated: bool) -> Result<Vec<u8>, String> {
    let side = SIZE as u32;
    let frames = if animated { 2..=MAX_FRAMES } else { 1..=1 };
    let check = |(width, height): (u32, u32), colour, depth| {
        let fits =
            width == side && height.is_multiple_of(side) && frames.contains(&(height / side));
        if !fits && animated {
            Err(format!(
                "{width}×{height} pixels, expected a strip of {} to {} frames of {SIZE}×{SIZE}",
                frames.start(),
                frames.end(),
            ))
        } else if !fits {
            Err(format!("{width}×{height} pixels, expected {SIZE}×{SIZE}"))
        } else if (colour, depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
            Err("expected 8 bits per channel and RGBA".to_owned())
        } else {
            Ok(())
        }
    };
    let text = |e: png::DecodingError| e.to_string();

    let mut decoder = png::Decoder::new_with_limits(file, png::Limits { bytes: 1 << 20 });
    let info = decoder.read_header_info().map_err(text)?;
    let size = info.size();
    check(size, info.color_type, info.bit_depth)?;
    // Bounded by the check.
    let mut rgba = vec![0; (size.0 * size.1 * 4) as usize];
    let mut reader = decoder.read_info().map_err(text)?;
    let info = reader.next_frame(&mut rgba).map_err(text)?;
    // The first frame of an animated PNG may be smaller than the image.
    if (info.width, info.height) != size {
        return Err("the first frame does not fill the image".to_owned());
    }
    check(size, info.color_type, info.bit_depth)?;
    Ok(rgba)
}

/// What the alpha of a texture says, which decides how its pixels are averaged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Alpha {
    /// How much of the tint a pixel takes. Says nothing about how much a pixel counts.
    TintMask,
    /// Whether there is anything, at a threshold of one half.
    Cutout,
    /// How much hides what is behind.
    Coverage,
}

/// By `TextureId`. A texture that several blocks draw in different ways is treated as the
/// first of the variants that applies: averages without weights are never far off.
fn alpha_meanings(content: &Content) -> Vec<Alpha> {
    let mut meanings = vec![None; content.textures().len()];
    for state in 0..content.blocks.len() {
        let props = content.blocks.props(BlockState(state as u16));
        if props.shape == Shape::None {
            continue;
        }
        let meaning = match props.render {
            RenderLayer::Opaque => Alpha::TintMask,
            RenderLayer::Cutout => Alpha::Cutout,
            RenderLayer::Translucent => Alpha::Coverage,
        };
        for texture in props.textures {
            let known = &mut meanings[texture.index()];
            *known = Some(match (*known, meaning) {
                (None, meaning) => meaning,
                (Some(Alpha::TintMask), _) | (_, Alpha::TintMask) => Alpha::TintMask,
                (Some(Alpha::Cutout), _) | (_, Alpha::Cutout) => Alpha::Cutout,
                _ => Alpha::Coverage,
            });
        }
    }
    let used = |meaning: Option<Alpha>| meaning.unwrap_or(Alpha::TintMask);
    meanings.into_iter().map(used).collect()
}

/// All levels of a texture as sRGB bytes, the largest first. That one is `base` unchanged.
fn mip_levels(base: &[Pixel], alpha: Alpha) -> impl Iterator<Item = Vec<u8>> {
    let covered = base.iter().filter(|p| p[3] >= 0.5).count() as f32 / base.len() as f32;
    // Each level is made from the exact values of the one before, not from its bytes.
    let levels = std::iter::successors(Some(base.to_vec()), move |level| {
        (level.len() > 1).then(|| halve(level, alpha))
    });
    levels.enumerate().map(move |(i, level)| {
        let scale = if alpha == Alpha::Cutout && i > 0 {
            coverage_scale(&level, covered)
        } else {
            1.0
        };
        level
            .iter()
            .flat_map(|&[r, g, b, a]| [srgb(r), srgb(g), srgb(b), byte(a * scale)])
            .collect()
    })
}

/// Averages blocks of 2×2 pixels.
fn halve(level: &[Pixel], alpha: Alpha) -> Vec<Pixel> {
    let size = level.len().isqrt();
    let half = size / 2;
    let quarter = |i: usize| {
        let at = i / half * 2 * size + i % half * 2;
        let pixels = [at, at + 1, at + size, at + size + 1].map(|i| level[i]);
        let weights = match alpha {
            Alpha::TintMask => [1.0; 4],
            // Colour that nobody sees must not bleed into what is seen.
            Alpha::Cutout | Alpha::Coverage => pixels.map(|p| p[3]),
        };
        let total: f32 = weights.iter().sum();
        let mut sum = [0.0; 4];
        for (pixel, weight) in pixels.iter().zip(weights) {
            let weight = if total > 0.0 { weight / total } else { 0.25 };
            for channel in 0..3 {
                sum[channel] += pixel[channel] * weight;
            }
            sum[3] += pixel[3] / 4.0;
        }
        sum
    };
    (0..half * half).map(quarter).collect()
}

/// What to multiply alpha with so that as close as possible to the share `covered` of the pixels
/// reaches one half. Averages alone move towards the middle, and leaves would thin out or close
/// up with distance.
fn coverage_scale(level: &[Pixel], covered: f32) -> f32 {
    let mut alphas: Vec<f32> = level.iter().map(|p| p[3]).collect();
    alphas.sort_unstable_by(|a, b| b.total_cmp(a));
    // The cut may lie after any pixel that is followed by a lower one, or by none. It may also
    // lie before all of them: thin plants are better gone than solid.
    let cuts = (1..=alphas.len()).filter(|&n| alphas.get(n).is_none_or(|a| *a < alphas[n - 1]));
    let cuts = std::iter::once(0).chain(cuts);
    let miss = |n: usize| (n as f32 / alphas.len() as f32 - covered).abs();
    let best = cuts.min_by(|a, b| miss(*a).total_cmp(&miss(*b)));
    match best {
        Some(0) => 0.0,
        Some(n) if alphas[n - 1] > 0.0 => {
            let below = alphas.get(n).copied().unwrap_or(0.0);
            0.5 / ((alphas[n - 1] + below) / 2.0)
        }
        _ => 1.0,
    }
}

/// sRGB to linear.
pub(super) fn linear(value: u8) -> f32 {
    linear_of(f32::from(value) / 255.0)
}

/// The same for a value from 0 to 1.
pub(crate) fn linear_of(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb(value: f32) -> u8 {
    byte(if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    })
}

fn byte(value: f32) -> u8 {
    (value * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base")
    }

    fn content() -> std::sync::Arc<Content> {
        Content::load(&[pack()]).unwrap()
    }

    /// Those of the first frame.
    fn levels(name: &str) -> Vec<Vec<u8>> {
        let content = content();
        let index = content.textures().iter().position(|t| t == name).unwrap();
        let animated = content.animation(TextureId(index as u16)).is_some();
        let pixels = read(&find(&[pack()], name).unwrap(), animated).unwrap();
        mip_levels(&pixels[..SIZE * SIZE], alpha_meanings(&content)[index]).collect()
    }

    /// Linear, over all pixels of a level.
    fn mean(level: &[u8]) -> [f32; 4] {
        let pixels = level.as_chunks::<4>().0;
        let mut sum = [0.0; 4];
        for &[r, g, b, a] in pixels {
            let pixel = [linear(r), linear(g), linear(b), f32::from(a) / 255.0];
            for (sum, value) in sum.iter_mut().zip(pixel) {
                *sum += value / pixels.len() as f32;
            }
        }
        sum
    }

    #[test]
    fn levels_halve_and_the_first_is_the_file() {
        for name in content().textures() {
            let levels = levels(name);
            let sizes: Vec<_> = levels.iter().map(|level| level.len() / 4).collect();
            assert_eq!(sizes, [256, 64, 16, 4, 1], "{name}");
            let path = find(&[pack()], name).unwrap();
            let file = crate::Image::load_png(path).unwrap().rgba;
            assert_eq!(levels[0], file[..SIZE * SIZE * 4]);
        }
    }

    /// Dirt has alpha 0 everywhere, because no part of it takes the tint of the grass above.
    /// Averages weighted by that would be black.
    #[test]
    fn dirt_keeps_its_colour_at_a_distance() {
        let levels = levels("block/dirt");
        let [r, g, b, a] = mean(&levels[0]);
        assert!(r > g && g > b && b > 0.03 && a == 0.0);
        for level in &levels[1..] {
            assert!(
                level
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[0] > 80 && p[3] == 0)
            );
        }
    }

    #[test]
    fn opaque_textures_keep_their_mean_colour_and_tint() {
        let content = content();
        for (name, alpha) in content.textures().iter().zip(alpha_meanings(&content)) {
            if alpha != Alpha::TintMask {
                continue;
            }
            let levels = levels(name);
            let base = mean(&levels[0]);
            for level in &levels {
                for (channel, base) in mean(level).into_iter().zip(base) {
                    assert!((channel - base).abs() < 0.005, "{name}");
                }
            }
        }
    }

    #[test]
    fn leaves_neither_thin_out_nor_close_up() {
        let levels = levels("block/leaves");
        let covered = |level: &[u8]| {
            let pixels = level.as_chunks::<4>().0;
            pixels.iter().filter(|p| p[3] >= 128).count() as f32 / pixels.len() as f32
        };
        let base = covered(&levels[0]);
        assert!((0.7..0.9).contains(&base));
        for level in &levels {
            // As close as the number of pixels allows, give or take equal ones.
            let step = 4.0 / level.len() as f32;
            let miss = (covered(level) - base).abs();
            assert!(miss <= 1.5 * step, "{miss} at {} pixels", level.len() / 4);
        }
    }

    #[test]
    fn hidden_colour_does_not_bleed_out_of_holes() {
        let (red, hole) = ([1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 1.0, 0.0]);
        for alpha in [Alpha::Cutout, Alpha::Coverage] {
            let [r, g, b, a] = halve(&[red, hole, hole, hole], alpha)[0];
            assert_eq!([r, g, b, a], [1.0, 0.0, 0.0, 0.25]);
        }
        // With nothing to see at all there is no weight to divide by.
        assert_eq!(halve(&[hole; 4], Alpha::Cutout)[0], hole);
    }

    #[test]
    fn coverage_is_kept_as_well_as_it_can_be() {
        let level =
            |alphas: &[f32]| -> Vec<Pixel> { alphas.iter().map(|a| [0.0, 0.0, 0.0, *a]).collect() };
        let kept = |alphas: &[f32], covered| {
            let scale = coverage_scale(&level(alphas), covered);
            alphas.iter().filter(|a| *a * scale >= 0.5).count()
        };
        assert_eq!(kept(&[0.4, 0.3, 0.2, 0.1], 0.5), 2);
        assert_eq!(kept(&[0.9, 0.8, 0.7, 0.6], 0.25), 1);
        assert_eq!(kept(&[0.3], 0.8), 1);
        assert_eq!(kept(&[0.2, 0.2, 0.2, 0.2], 0.9), 4);
        assert_eq!(kept(&[0.0; 4], 0.0), 0);
        // One pixel for a thin plant, and one for a dense one.
        assert_eq!(kept(&[0.3], 0.3), 0);
        assert_eq!(kept(&[0.3, 0.3, 0.3, 0.2], 0.3), 0);
        assert_eq!(kept(&[0.6], 0.6), 1);
        assert_eq!(kept(&[1.0; 4], 1.0), 4);
    }

    #[test]
    fn a_strip_holds_from_two_frames_up_to_the_most() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("strip.png");
        let read_strip = |width: u32, height: u32| {
            let image = crate::Image {
                width,
                height,
                rgba: vec![9; (width * height * 4) as usize],
            };
            image.save_png(&file).unwrap();
            read(&file, true)
        };
        let most = SIZE as u32 * MAX_FRAMES;
        for height in [32, 48, most] {
            let pixels = read_strip(16, height).unwrap();
            assert_eq!(pixels.len(), 16 * height as usize);
        }
        for (width, height) in [(16, 16), (16, 24), (32, 32), (16, most + 16)] {
            let message = read_strip(width, height).unwrap_err().to_string();
            assert!(message.contains("strip of 2 to 64 frames"), "{message}");
        }
    }

    #[test]
    fn a_texture_that_is_missing_or_wrong_is_an_error_that_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("textures/block/stone.png");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let load =
            || find(&[dir.path().to_owned()], "block/stone").and_then(|path| read(&path, false));
        let fails = |why: &str| {
            let message = load().unwrap_err().to_string();
            assert!(message.contains("block/stone.png"), "{message}");
            assert!(message.contains(why), "{message}");
        };
        fails("not found");

        let good = std::fs::read(pack().join("textures/block/stone.png")).unwrap();
        std::fs::write(&file, &good).unwrap();
        let whole = load().unwrap();
        assert_eq!(whole.len(), SIZE * SIZE);

        for (width, height) in [(16, 8), (32, 32), (1, 1), (8, 32)] {
            let image = crate::Image {
                width,
                height,
                rgba: vec![9; (width * height * 4) as usize],
            };
            image.save_png(&file).unwrap();
            fails(&format!("{width}×{height}"));
        }
        // A header that claims an image of 16 GB, which must not be believed.
        let mut huge = good.clone();
        huge[16..24].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
        std::fs::write(&file, &huge).unwrap();
        assert!(load().is_err());

        // However it is damaged, it is an error or an image but never a panic.
        for at in 0..good.len() {
            let mut damaged = good.clone();
            damaged[at] ^= 0x55;
            std::fs::write(&file, &damaged).unwrap();
            let _ = load();
            std::fs::write(&file, &good[..at]).unwrap();
            // Only the end marker may be missing.
            assert!(load().map_or(true, |pixels| pixels == whole), "{at} bytes");
        }
    }
}
