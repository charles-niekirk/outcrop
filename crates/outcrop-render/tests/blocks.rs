//! Every block of the base pack in one picture, and the textures that move.

mod common;

use common::{base_content, camera, draw, mesh_of, packs, state, terrain};
use glam::DVec3;
use outcrop_content::{BlockRegistry, Content, Property, Shape};
use outcrop_render::{
    FrameInput, Gpu, Image, MovingBlock, MovingBlocks, Offscreen, Renderer, Terrain,
    testing::{self, Tolerance},
};
use outcrop_types::{BlockId, BlockPos, BlockState, SectionPos};
use outcrop_world::Light;

const SIZE: (u32, u32) = (960, 640);
/// Blocks side by side in the picture, with a gap after each.
const PER_ROW: i32 = 9;

/// One state of every block in the order of the registry, by name, with fronts to the south,
/// and behind a furnace one that burns.
fn every_block(blocks: &BlockRegistry) -> Vec<BlockState> {
    let mut defaults: Vec<BlockState> = Vec::new();
    for index in 0..blocks.len() {
        let block = blocks.block_of(BlockState(index as u16));
        let first = blocks.default_state(block);
        if block != BlockId::AIR && !defaults.contains(&first) {
            defaults.push(first);
        }
    }
    let mut shown = Vec::new();
    for mut state in defaults {
        let properties = blocks.properties(state);
        // Stairs rise to the north, so their steps are seen as they are.
        if blocks.props(state).shape == Shape::Cube && properties.contains(&Property::Facing) {
            state = blocks.with(state, Property::Facing, "south").unwrap();
        }
        shown.push(state);
        if properties.contains(&Property::Lit) {
            shown.push(blocks.with(state, Property::Lit, "true").unwrap());
        }
    }
    shown
}

/// A renderer with all that draws blocks, and these in the section at the origin.
fn scene(
    gpu: &Gpu,
    content: &Content,
    size: (u32, u32),
    voxel: impl Fn(BlockPos) -> BlockState,
) -> Renderer {
    let mut renderer = Renderer::new(gpu, Offscreen::FORMAT, size);
    let terrain_pass = Terrain::new(&renderer.setup(), content, &packs()).expect("textures load");
    let translucent = terrain_pass.translucent(&renderer.setup());
    let moving = terrain_pass.moving(&renderer.setup());
    renderer.add(terrain_pass);
    renderer.add(moving);
    renderer.add(translucent);
    let pos = SectionPos::new(0, 0, 0);
    let mesh = mesh_of(&content.blocks, pos, |p| (voxel(p), Light::FULL_SKY));
    terrain(&mut renderer).upload(pos, &mesh);
    renderer
}

#[test]
fn every_block_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let shown = every_block(&content.blocks);
    assert!(shown.len() > 60, "{}", shown.len());
    let floor = state(&content.blocks, "stone");
    let rows = shown.len().div_ceil(PER_ROW as usize) as i32;
    assert!(2 * rows < 30, "they no longer fit into one section");

    let mut renderer = scene(&gpu, &content, SIZE, |BlockPos { x, y, z }| {
        let (column, row) = ((x - 1) / 2, (z - 1) / 2);
        let in_grid = x % 2 == 1 && z % 2 == 1 && column < PER_ROW && row < rows;
        match y {
            0 => floor,
            1 if in_grid && x > 0 && z > 0 => {
                let index = (row * PER_ROW + column) as usize;
                shown.get(index).copied().unwrap_or(BlockState::AIR)
            }
            _ => BlockState::AIR,
        }
    });
    let position = DVec3::new(9.5, 12.0, 2.0 * f64::from(rows) + 1.5);
    let frame = FrameInput::new(camera(position, 0.0, -55.0, SIZE));
    let image = draw(&gpu, &mut renderer, SIZE, &frame);
    testing::assert_golden("blocks_all", &image, Tolerance::default());
}

/// Frames of a texture and how long each shows, in seconds.
fn timing(content: &Content, name: &str) -> (u32, f64) {
    let id = content.textures().iter().position(|t| t == name).unwrap();
    let animation = content
        .animation(outcrop_content::TextureId(id as u16))
        .unwrap();
    let path = packs()[0].join(format!("textures/{name}.png"));
    let frames = Image::load_png(path).unwrap().height / 16;
    (frames, f64::from(animation.frame_ms) / 1000.0)
}

#[test]
fn textures_move_with_the_time_of_the_frame_and_nothing_is_uploaded() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let size = (96, 96);
    let cases = [
        ("block/water", "water"),
        ("block/lava", "lava"),
        ("block/furnace_front_lit", "furnace[facing=south,lit=true]"),
    ];
    for (texture, block) in cases {
        let block = state(&content.blocks, block);
        let mut renderer = scene(&gpu, &content, size, |BlockPos { x, y, z }| {
            if (x, y, z) == (8, 0, 8) {
                block
            } else {
                BlockState::AIR
            }
        });
        // Seen from the south and above: the top of a fluid and the front of a furnace.
        let eye = camera(DVec3::new(8.5, 1.8, 10.4), 0.0, -34.0, size);
        let (frames, seconds) = timing(&content, texture);
        let mut at = |animation: f64| {
            let frame = FrameInput {
                animation,
                ..FrameInput::new(eye)
            };
            let image = draw(&gpu, &mut renderer, size, &frame);
            (image.rgba, terrain(&mut renderer).stats().uploaded)
        };
        let (first, uploaded) = at(0.0);
        assert!(uploaded > 0, "the mesh goes with the first frame");
        // In the middle of each frame's time.
        let (second, uploaded) = at(1.5 * seconds);
        assert_eq!(uploaded, 0, "{texture}");
        assert_ne!(first, second, "{texture}");
        let (again, _) = at((f64::from(frames) + 0.5) * seconds);
        assert_eq!(first, again, "{texture} starts over");
    }
}

#[test]
fn blocks_outside_the_grid_move_as_well() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let size = (96, 96);
    let lava = content.blocks.props(state(&content.blocks, "lava"));
    let block = MovingBlock {
        position: DVec3::new(8.5, 1.0, 8.5),
        textures: lava.textures,
        tint: 0,
        light: (15, 0),
    };
    let mut renderer = scene(&gpu, &content, size, |_| BlockState::AIR);
    renderer.pass_mut::<MovingBlocks>().unwrap().show([block]);
    let eye = camera(DVec3::new(8.5, 2.6, 10.4), 0.0, -30.0, size);
    let (_, seconds) = timing(&content, "block/lava");
    let mut at = |animation: f64| {
        let frame = FrameInput {
            animation,
            ..FrameInput::new(eye)
        };
        draw(&gpu, &mut renderer, size, &frame).rgba
    };
    assert_ne!(at(0.0), at(1.5 * seconds));
}
