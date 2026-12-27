//! Small worlds from a function of the position, meshed for the terrain renderer. Shared by the
//! tests and the benchmark, neither of which uses all of it.
#![allow(dead_code)]

use std::{path::PathBuf, sync::Arc};

use glam::DVec3;
use outcrop_content::{BlockRegistry, Content};
use outcrop_mesh::{Neighbourhood, Scratch, SectionMesh, mesh_section};
use outcrop_render::{Camera, FrameInput, Gpu, Image, Offscreen, Renderer, Terrain};
use outcrop_types::{BlockPos, BlockState, LocalPos, SECTION_VOLUME, SectionPos};
use outcrop_world::{Light, LightSection, Section};

pub fn packs() -> [PathBuf; 1] {
    [PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/base")]
}

pub fn base_content() -> Arc<Content> {
    Content::load(&packs()).expect("the base pack loads")
}

pub fn state(registry: &BlockRegistry, name: &str) -> BlockState {
    registry.state(name).expect("in the base pack")
}

pub type Voxel = (BlockState, Light);

/// Meshes one section of the world that `voxel` describes.
pub fn mesh_of(
    registry: &BlockRegistry,
    pos: SectionPos,
    voxel: impl Fn(BlockPos) -> Voxel,
) -> SectionMesh {
    let around = Neighbourhood::gather(pos, |at| {
        let origin = at.origin();
        let mut blocks = [BlockState::AIR; SECTION_VOLUME];
        let mut light = LightSection::uniform(Light::FULL_SKY);
        for (i, block) in blocks.iter_mut().enumerate() {
            let local = LocalPos::from_index(i).expect("inside a section");
            let (state, lit) = voxel(BlockPos::new(
                origin.x + local.x() as i32,
                origin.y + local.y() as i32,
                origin.z + local.z() as i32,
            ));
            *block = state;
            if lit != Light::FULL_SKY {
                light.set(local, lit);
            }
        }
        Some((Arc::new(Section::from_blocks(&blocks)), Arc::new(light)))
    });
    let mut mesh = SectionMesh::default();
    mesh_section(&around, registry, &mut Scratch::default(), &mut mesh);
    mesh
}

/// A renderer with only terrain in it.
pub fn renderer(gpu: &Gpu, content: &Content, size: (u32, u32)) -> Renderer {
    let mut renderer = Renderer::new(gpu, Offscreen::FORMAT, size);
    let terrain = Terrain::new(&renderer.setup(), content, &packs()).expect("textures load");
    let translucent = terrain.translucent(&renderer.setup());
    renderer.add(terrain);
    renderer.add(translucent);
    renderer
}

pub fn terrain(renderer: &mut Renderer) -> &mut Terrain {
    renderer.pass_mut().expect("there is terrain")
}

pub fn draw(gpu: &Gpu, renderer: &mut Renderer, size: (u32, u32), frame: &FrameInput<'_>) -> Image {
    let target = Offscreen::new(gpu, size.0, size.1);
    renderer.render(target.view(), frame);
    target.read(gpu).expect("read back")
}

/// Degrees, for legible scenes.
pub fn camera(position: DVec3, yaw: f32, pitch: f32, size: (u32, u32)) -> Camera {
    Camera {
        position,
        yaw: yaw.to_radians(),
        pitch: pitch.to_radians(),
        fov_y: 65_f32.to_radians(),
        aspect: size.0 as f32 / size.1 as f32,
    }
}
