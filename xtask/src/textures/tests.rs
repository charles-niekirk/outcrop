use std::collections::BTreeSet;
use std::fs;
use std::io::Cursor;

use outcrop_content::{Content, RenderLayer, Tint};
use outcrop_types::{BlockState, ItemId};

use super::*;

fn content() -> std::sync::Arc<Content> {
    Content::load(&[base_pack()]).expect("the base pack loads")
}

/// The first frame of a texture.
fn painted(name: &str) -> Canvas {
    frames(name)[0]
}

fn frames(name: &str) -> Vec<Canvas> {
    paint_all()
        .into_iter()
        .find(|texture| texture.name == name)
        .unwrap_or_else(|| panic!("nothing paints {name}"))
        .frames
}

fn pixels(canvas: &Canvas) -> impl Iterator<Item = canvas::Rgba> {
    canvas::points().map(move |(x, y)| canvas.get(x, y))
}

fn is_grey([r, g, b, _]: canvas::Rgba) -> bool {
    r == g && g == b
}

/// The acceptance check of the brief: `cargo xtask textures --check` passes twice in a row. On
/// CI this also shows that other systems paint the same bytes.
#[test]
fn files_on_disk_are_what_the_painter_makes() {
    let folder = base_pack().join("textures");
    check(&folder).expect("first check");
    check(&folder).expect("second check");
}

#[test]
fn painted_textures_are_exactly_those_the_content_names() {
    let content = content();
    let named: BTreeSet<&str> = content.textures().iter().map(String::as_str).collect();
    let all = paint_all();
    let painters: BTreeSet<&str> = all.iter().map(|texture| texture.name).collect();
    assert_eq!(painters, named);
    assert_eq!(painters.len(), all.len(), "a name is listed twice");

    let folder = base_pack().join("textures");
    let on_disk: BTreeSet<PathBuf> = files(&folder).unwrap().into_iter().collect();
    let interface = outcrop_ui::art::FILES.map(|file| file.name);
    let items: BTreeSet<&str> = (0..content.items.len())
        .filter_map(|i| content.items.texture(ItemId(i as u16)))
        .collect();
    let painters: BTreeSet<&str> = items::PAINTERS.iter().map(|(name, _)| *name).collect();
    assert_eq!(painters, items);
    let cracks = cracks::PAINTERS.iter().map(|(name, _)| *name);
    let all = named
        .iter()
        .copied()
        .chain(items)
        .chain(interface)
        .chain(cracks);
    let wanted: BTreeSet<PathBuf> = all.map(|name| file(&folder, name)).collect();
    assert_eq!(on_disk, wanted);
}

#[test]
fn files_decode_to_the_painted_pixels_as_strips_of_16x16_rgba() {
    for Texture { name, frames } in paint_all() {
        let decoder = png::Decoder::new(Cursor::new(encode(&frames).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut bytes).unwrap();
        let height = 16 * frames.len() as u32;
        assert_eq!((info.width, info.height), (16, height), "{name}");
        assert_eq!(info.color_type, png::ColorType::Rgba, "{name}");
        assert_eq!(info.bit_depth, png::BitDepth::Eight, "{name}");
        let painted: Vec<u8> = frames.iter().flat_map(Canvas::bytes).copied().collect();
        assert_eq!(bytes, painted, "{name}");
    }
}

/// What the content says moves is what the painter draws in frames, and no more.
#[test]
fn animated_textures_are_those_of_the_pack() {
    let content = content();
    for (id, name) in (0..)
        .map(outcrop_content::TextureId)
        .zip(content.textures())
    {
        let frames = frames(name).len() as u32;
        assert_eq!(content.animation(id).is_some(), frames > 1, "{name}");
        assert!(frames <= outcrop_content::MAX_FRAMES, "{name}");
    }
}

/// The renderer draws the waves of water against the mean of its texture, which is a constant in
/// `model.wgsl`. So every frame has to have it, and lava must not pulse either. Both hold if each
/// frame has the same pixels as the first in other places.
#[test]
fn every_frame_of_a_fluid_has_the_same_colours() {
    for name in ["block/water", "block/lava"] {
        let frames = frames(name);
        let colours = |canvas: &Canvas| {
            let mut colours: Vec<_> = pixels(canvas).collect();
            colours.sort_unstable();
            colours
        };
        for (i, frame) in frames.iter().enumerate().skip(1) {
            assert_eq!(colours(frame), colours(&frames[0]), "{name} frame {i}");
            assert_ne!(*frame, frames[i - 1], "{name} frame {i} stands still");
        }
        assert_ne!(frames[0], frames[frames.len() - 1], "{name}");
    }
}

#[test]
fn interface_pictures_have_the_sizes_that_the_toolkit_expects() {
    for ((name, picture), file) in ui::paint_all().iter().zip(outcrop_ui::art::FILES) {
        assert_eq!(*name, file.name);
        let expected = (u32::from(file.width), u32::from(file.height));
        assert_eq!((picture.width, picture.height), expected, "{name}");
    }
}

/// The rules of `docs/content.md` for alpha and tinting, applied to whatever uses each texture.
#[test]
fn alpha_and_grey_follow_how_each_texture_is_drawn() {
    let content = content();
    let states = (1..content.blocks.len()).map(|state| BlockState(state as u16));
    let mut tint_masked = BTreeSet::new();
    let mut uses = Vec::new();
    for state in states {
        let props = content.blocks.props(state);
        for id in props.textures {
            let name = content.textures()[id.index()].as_str();
            if props.render == RenderLayer::Opaque && props.tint != Tint::None {
                tint_masked.insert(name);
            }
            uses.push((name, props.render, props.tint));
        }
    }

    for (name, layer, tint) in uses {
        let canvas = painted(name);
        match layer {
            RenderLayer::Opaque if tint_masked.contains(name) => {
                assert!(
                    pixels(&canvas).all(|p| p[3] == 0 || (p[3] == 255 && is_grey(p))),
                    "{name}: a tint mask is 0, or 255 over grey"
                );
            }
            RenderLayer::Opaque => {
                assert!(pixels(&canvas).all(|p| p[3] == 255), "{name}");
            }
            RenderLayer::Cutout => {
                assert!(pixels(&canvas).all(|p| matches!(p[3], 0 | 255)), "{name}");
                assert!(pixels(&canvas).any(|p| p[3] == 0), "{name} has no holes");
            }
            RenderLayer::Translucent => {
                assert!(pixels(&canvas).all(|p| p[3] > 0), "{name}");
                assert!(pixels(&canvas).any(|p| p[3] < 255), "{name}");
            }
        }
        if tint != Tint::None && layer != RenderLayer::Opaque {
            assert!(pixels(&canvas).all(is_grey), "{name} is tinted");
        }
    }
}

/// The renderer makes a plate of an item's picture, one pixel for one part of it.
#[test]
fn items_are_shapes_with_holes_around_them() {
    let mut seen = Vec::new();
    for (name, paint) in items::PAINTERS {
        let canvas = paint();
        assert!(pixels(&canvas).all(|p| matches!(p[3], 0 | 255)), "{name}");
        let full = pixels(&canvas).filter(|p| p[3] == 255).count();
        assert!((30..200).contains(&full), "{name}: {full} pixels");
        assert!(!seen.contains(&canvas), "{name} looks like another");
        seen.push(canvas);
    }
}

#[test]
fn grass_block_takes_its_tint_where_it_should() {
    let (top, side, dirt) = (
        painted("block/grass_block_top"),
        painted("block/grass_block_side"),
        painted("block/dirt"),
    );
    assert!(pixels(&top).all(|p| p[3] == 255 && is_grey(p)));
    // The underside of a tinted block: any alpha would turn it green.
    assert!(pixels(&dirt).all(|p| p[3] == 0));
    // Grass hangs from the upper edge of the side, and dirt fills the rest.
    for x in 0..SIZE {
        assert_eq!(side.get(x, 0)[3], 255, "no grass at column {x}");
        let depth = (0..SIZE).take_while(|&y| side.get(x, y)[3] == 255).count() as i32;
        assert!((depth..SIZE).all(|y| side.get(x, y)[3] == 0), "column {x}");
        // Below the shadow of the overhang it is the dirt texture.
        assert!((depth + 1..SIZE).all(|y| side.get(x, y) == dirt.get(x, y)));
    }
}

/// Noise tiles only if nothing jumps at the edge, so no step, the one from pixel 15 to pixel 16
/// included, may be steeper than a lattice cell can be: smoothstep climbs at most 1.5 times as
/// fast as a straight line from 0 to 255 over one cell.
#[test]
fn noise_has_no_seam_across_the_edges() {
    /// What rounding in the fixed point can add.
    const SLACK: i32 = 3;
    for cell in [2, 4, 8, 16] {
        let steepest = 255 * 3 / (2 * cell) + SLACK;
        for seed in 0..32 {
            for (along, across) in canvas::points() {
                let x_step = noise::value(seed, along + 1, across, cell, 4)
                    - noise::value(seed, along, across, cell, 4);
                let y_step = noise::value(seed, across, along + 1, 4, cell)
                    - noise::value(seed, across, along, 4, cell);
                for (axis, step) in [("x", x_step), ("y", y_step)] {
                    assert!(
                        step.abs() <= steepest,
                        "{axis} from {along}: a step of {step} with cells of {cell}, seed {seed}"
                    );
                }
            }
        }
    }
}

#[test]
fn check_names_changed_missing_and_stray_files() {
    let folder = tempfile::tempdir().unwrap();
    let count = PAINTERS.len()
        + ANIMATED.len()
        + items::PAINTERS.len()
        + cracks::PAINTERS.len()
        + outcrop_ui::art::FILES.len();
    assert_eq!(write(folder.path()).unwrap(), count);
    assert_eq!(write(folder.path()).unwrap(), 0, "nothing left to write");
    check(folder.path()).unwrap();

    let (changed, missing) = (PAINTERS[0].0, PAINTERS[1].0);
    fs::write(file(folder.path(), changed), b"not a png").unwrap();
    fs::remove_file(file(folder.path(), missing)).unwrap();
    fs::write(folder.path().join("block/stray.png"), b"").unwrap();
    fs::write(folder.path().join("block/.DS_Store"), b"").unwrap();

    let error = check(folder.path()).unwrap_err().to_string();
    assert!(error.contains("differs:"), "{error}");
    assert!(error.contains("missing:"), "{error}");
    assert!(error.contains("stray.png"), "{error}");
    assert!(!error.contains("DS_Store"), "{error}");
}

#[test]
fn the_contact_sheet_is_drawn_for_the_base_pack() {
    let families = sheet::families(&base_pack()).unwrap();
    let bytes = sheet::draw(&content(), &paint_all(), &families)
        .unwrap()
        .encode()
        .unwrap();
    let reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    assert!(reader.info().width >= 3 * 16 * 8);
}
