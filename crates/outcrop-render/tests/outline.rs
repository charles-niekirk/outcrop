//! The edges of what the player points at.

mod common;

use common::{base_content, camera, draw, mesh_of, renderer, state, terrain};
use glam::{DVec3, Vec3};
use outcrop_render::{
    DebugBox, DebugBoxes, FrameInput, Offscreen, Outline, OutlineBox, Renderer,
    testing::{self, Tolerance},
};
use outcrop_types::{BlockPos, BlockState, SectionPos};
use outcrop_world::Light;

const SIZE: (u32, u32) = (480, 300);

/// Far out, where `f32` could not tell blocks apart.
const HERE: BlockPos = BlockPos::new(12_345_678, 80, -23_456_789);

#[test]
fn a_block_is_outlined_where_it_can_be_seen() {
    let Some(gpu) = testing::gpu() else { return };
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, SIZE);
    let part = |pos, size, colour| DebugBox {
        min: pos,
        size,
        colour,
    };
    let boxes = [
        part(HERE, Vec3::ONE, Vec3::new(0.35, 0.3, 0.25)),
        // In front of a part of it, and level with its top.
        part(
            BlockPos::new(HERE.x + 1, HERE.y, HERE.z + 1),
            Vec3::ONE,
            Vec3::new(0.2, 0.4, 0.2),
        ),
        part(
            BlockPos::new(HERE.x - 3, HERE.y - 1, HERE.z - 3),
            Vec3::new(8.0, 1.0, 8.0),
            Vec3::new(0.4, 0.4, 0.42),
        ),
    ];
    let pass = DebugBoxes::new(&renderer.setup(), &boxes);
    renderer.add(pass);
    let outline = Outline::new(&renderer.setup());
    renderer.add(outline);

    let eye = HERE.min_corner() + DVec3::new(2.4, 2.3, 3.2);
    let frame = FrameInput::new(camera(eye, -35.0, -32.0, SIZE));
    let plain = draw(&gpu, &mut renderer, SIZE, &frame);

    let whole = OutlineBox {
        pos: HERE,
        min: Vec3::ZERO,
        size: Vec3::ONE,
        octants: u8::MAX,
    };
    let outline = renderer.pass_mut::<Outline>().unwrap();
    outline.show(Some(whole));
    outline.show_cross(true);
    let shown = draw(&gpu, &mut renderer, SIZE, &frame);
    // Thin lines, but there.
    let share = testing::differing_pixels(&plain, &shown, 8);
    assert!((0.002..0.05).contains(&share), "{share}");
    testing::assert_golden("outline", &shown, Tolerance::default());

    let outline = renderer.pass_mut::<Outline>().unwrap();
    outline.show(None);
    outline.show_cross(false);
    let gone = draw(&gpu, &mut renderer, SIZE, &frame);
    assert_eq!(testing::differing_pixels(&plain, &gone, 1), 0.0);
}

/// A block of this name on the ground, and the edges of what is filled of it.
fn outline_golden(golden: &str, name: &str, yaw: f32) {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut renderer = renderer(&gpu, &content, SIZE);
    let pos = BlockPos::new(4, 1, 4);
    let block = state(&content.blocks, name);
    let section = SectionPos::new(0, 0, 0);
    let mesh = mesh_of(&content.blocks, section, |at| {
        let ground = state(&content.blocks, "snow_block");
        let there = match at.y {
            ..=0 => ground,
            _ if at == pos => block,
            _ => BlockState::AIR,
        };
        (there, Light::FULL_SKY)
    });
    terrain(&mut renderer).upload(section, &mesh);
    let mut outline = Outline::new(&renderer.setup());
    outline.show(Some(OutlineBox {
        pos,
        min: Vec3::ZERO,
        size: Vec3::ONE,
        octants: content.blocks.props(block).octants(),
    }));
    renderer.add(outline);
    // Around the middle of the block, looking down on it.
    let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
    let eye = DVec3::new(4.5 - 1.75 * sin, 2.9, 4.5 + 1.75 * cos);
    let frame = FrameInput::new(camera(eye, yaw, -40.0, SIZE));
    let image = draw(&gpu, &mut renderer, SIZE, &frame);
    testing::assert_golden(golden, &image, Tolerance::default());
}

#[test]
fn the_outline_of_a_slab_matches_golden() {
    outline_golden("outline_slab", "planks_slab[half=bottom]", 28.0);
}

#[test]
fn the_outline_of_stairs_matches_golden() {
    outline_golden("outline_stairs", "planks_stairs[facing=north]", 28.0);
}

#[test]
fn the_outline_of_an_outer_corner_matches_golden() {
    let name = "planks_stairs[facing=north,corner=outer_left]";
    outline_golden("outline_outer_corner", name, 28.0);
}

#[test]
fn the_outline_of_an_inner_corner_matches_golden() {
    let name = "planks_stairs[facing=north,corner=inner_right]";
    outline_golden("outline_inner_corner", name, 28.0);
}
