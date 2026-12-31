//! Cracks on blocks that are being dug.

mod common;

use common::{base_content, camera, draw, mesh_of, packs, renderer, state, terrain};
use glam::DVec3;
use outcrop_render::{Crack, Cracks, FrameInput, testing};
use outcrop_types::{BlockPos, BlockState, SectionPos};
use outcrop_world::Light;

const SIZE: (u32, u32) = (640, 360);

/// One of each kind of shape, in a row.
const BLOCKS: [&str; 5] = [
    "stone",
    "cobble_slab[half=bottom]",
    "cobble_stairs[facing=north]",
    "leaves",
    "berry_bush",
];

#[test]
fn cracks_show_on_every_shape_and_grow() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut renderer = renderer(&gpu, &content, SIZE);
    let ground = state(&content.blocks, "snow_block");
    let row: Vec<(BlockPos, BlockState)> = (BLOCKS.iter().zip(0..))
        .map(|(name, i)| {
            let pos = BlockPos::new(2 + 2 * i, 1, 6);
            (pos, state(&content.blocks, name))
        })
        .collect();
    let section = SectionPos::new(0, 0, 0);
    let mesh = mesh_of(&content.blocks, section, |at| {
        let there = match row.iter().find(|(pos, _)| *pos == at) {
            Some(&(_, state)) => state,
            None if at.y <= 0 => ground,
            None => BlockState::AIR,
        };
        (there, Light::FULL_SKY)
    });
    terrain(&mut renderer).upload(section, &mesh);
    let cracks = Cracks::new(&renderer.setup(), content.clone(), &packs()).unwrap();
    renderer.add(cracks);

    let eye = DVec3::new(6.5, 4.0, 11.0);
    let frame = FrameInput::new(camera(eye, 0.0, -28.0, SIZE));
    let plain = draw(&gpu, &mut renderer, SIZE, &frame);
    let mut shown = |only: Option<usize>, stage| {
        let cracks = renderer.pass_mut::<Cracks>().unwrap();
        let blocks = row.iter().enumerate();
        let blocks = blocks.filter(|(i, _)| only.is_none_or(|only| *i == only));
        cracks.show(blocks.map(|(_, &(pos, state))| Crack { pos, state, stage }));
        draw(&gpu, &mut renderer, SIZE, &frame)
    };

    // Each of them shows it, more the further it is.
    for (i, name) in BLOCKS.iter().enumerate() {
        let early = testing::differing_pixels(&plain, &shown(Some(i), 1), 8);
        let late = testing::differing_pixels(&plain, &shown(Some(i), 9), 8);
        assert!(early > 0.0 && late > early, "{name}: {early} then {late}");
        // A block in a picture of this size, and no more than that.
        assert!(late < 0.02, "{name}: {late}");
    }
    let all = shown(None, 6);
    if let Some(path) = std::env::var_os("OUTCROP_CRACK_SHOT") {
        all.save_png(std::path::Path::new(&path)).unwrap();
    }
    let cracks = renderer.pass_mut::<Cracks>().unwrap();
    cracks.show([]);
    let gone = draw(&gpu, &mut renderer, SIZE, &frame);
    assert_eq!(testing::differing_pixels(&plain, &gone, 0), 0.0);
}
