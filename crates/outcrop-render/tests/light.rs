//! Light from the light engine, as it looks.

mod common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use common::{camera, draw, packs, renderer, state, terrain};
use glam::DVec3;
use outcrop_content::Content;
use outcrop_mesh::{Neighbourhood, Scratch, SectionMesh, mesh_section};
use outcrop_render::{
    FrameInput,
    testing::{self, Tolerance},
};
use outcrop_types::{BlockPos, BlockState, ColumnPos, LocalPos, SECTIONS_PER_COLUMN};
use outcrop_world::{Column, Section, light_column};

const SIZE: (u32, u32) = (480, 300);

/// Columns lit and drawn on each side of the middle one. One more has blocks.
const DRAWN: i32 = 1;

fn content() -> Arc<Content> {
    let lamp = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/pack");
    let [base] = packs();
    Content::load(&[base, lamp]).unwrap()
}

/// Everything in the drawn columns, lit by the light engine.
fn meshes(
    content: &Content,
    block: impl Fn(BlockPos) -> BlockState,
) -> Vec<(outcrop_types::SectionPos, SectionMesh)> {
    let square = |r: i32| (-r..=r).flat_map(move |x| (-r..=r).map(move |z| ColumnPos::new(x, z)));
    let make = |pos: ColumnPos| {
        let mut column = Column::empty(pos);
        for (i, section) in column.sections.iter_mut().enumerate() {
            let at = |i| {
                pos.section(i / 32_768)
                    .block(LocalPos::from_index(i % 32_768).unwrap())
            };
            let blocks = std::array::from_fn(|local| block(at(i * 32_768 + local)));
            *section = Arc::new(Section::from_blocks(&blocks));
        }
        (pos, column)
    };
    let mut columns: HashMap<_, _> = square(DRAWN + 1).map(make).collect();
    for pos in square(DRAWN) {
        let around = std::array::from_fn(|i| {
            let (dx, dz) = (i as i32 % 3 - 1, i as i32 / 3 - 1);
            &columns[&pos.offset(dx, dz)]
        });
        let light = light_column(&around, &content.blocks);
        columns.get_mut(&pos).unwrap().light = light;
    }

    let mut scratch = Scratch::default();
    let mut meshes = vec![];
    for section in square(DRAWN).flat_map(|p| (0..SECTIONS_PER_COLUMN).map(move |i| p.section(i))) {
        let around = Neighbourhood::gather(section, |at| {
            let i = at.index_in_column()?;
            let column = &columns[&at.column()];
            Some((
                Arc::clone(&column.sections[i]),
                Arc::clone(&column.light[i]),
            ))
        });
        let mut mesh = SectionMesh::default();
        mesh_section(&around, &content.blocks, &mut scratch, &mut mesh);
        if !mesh.is_empty() {
            meshes.push((section, mesh));
        }
    }
    meshes
}

fn matches(
    golden: &str,
    block: impl Fn(&dyn Fn(&str) -> BlockState, BlockPos) -> BlockState,
    (eye, yaw, pitch): (DVec3, f32, f32),
) {
    let Some(gpu) = testing::gpu() else { return };
    let content = content();
    let names = |name: &str| state(&content.blocks, name);
    let mut renderer = renderer(&gpu, &content, SIZE);
    for (pos, mesh) in meshes(&content, |pos| block(&names, pos)) {
        terrain(&mut renderer).upload(pos, &mesh);
    }
    let frame = FrameInput::new(camera(eye, yaw, pitch, SIZE));
    let image = draw(&gpu, &mut renderer, SIZE, &frame);
    testing::assert_golden(golden, &image, Tolerance::default());
}

/// Underground, without a way out. The lamp stands next to a pillar, whose far side and the
/// corner behind it are the darkest.
#[test]
fn a_room_with_one_torch_matches_golden() {
    let room = |state: &dyn Fn(&str) -> BlockState, BlockPos { x, y, z }| {
        let inside = (1..=17).contains(&x) && (1..=5).contains(&y) && (1..=13).contains(&z);
        match (x, y, z) {
            (6, 1, 6) => state("lamp"),
            (8..=9, 1..=5, 5..=6) => state("bricks"),
            _ if inside => BlockState::AIR,
            (_, 0, _) => state("planks"),
            _ => state("stone"),
        }
    };
    let eye = DVec3::new(3.3, 4.7, 12.4);
    matches("light_room", room, (eye, 48.0, -17.0));
}

/// From the dark end of a tunnel to the open sky. On the way a side passage goes off, which only
/// gets what comes round the corner.
#[test]
fn a_cave_mouth_matches_golden() {
    let hill = |state: &dyn Fn(&str) -> BlockState, BlockPos { x, y, z }| {
        // Rises to the south, from the mouth on.
        let ground = 64 + (z * 2).clamp(0, 14);
        let tunnel = (-2..=2).contains(&x) && (0..=20).contains(&z);
        let passage = (3..=12).contains(&x) && (6..=8).contains(&z);
        if (65..=68).contains(&y) && (tunnel || passage) || y > ground {
            BlockState::AIR
        } else if y == ground {
            state("grass_block")
        } else if y > ground - 3 {
            state("dirt")
        } else {
            state("stone")
        }
    };
    let eye = DVec3::new(-0.9, 67.3, 16.6);
    matches("light_cave_mouth", hill, (eye, 6.0, -5.0));
}
