//! A stand-in for the terrain renderer, and meshes made the simple way to compare with.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use glam::DVec3;
use outcrop_client::{ClientWorld, MeshSink};
use outcrop_content::Content;
use outcrop_mesh::{FaceLinks, Neighbourhood, Scratch, SectionMesh, mesh_section};
use outcrop_protocol::{ClientMsg, ClientTransport, ColumnGenerator, ServerMsg};
use outcrop_render::Camera;
use outcrop_types::{BiomeId, BlockState, COLUMN_AREA, ColumnPos, Result, SectionPos};
use outcrop_world::{Column, ColumnStage};
use outcrop_worldgen::TerrainGenerator;

pub fn content() -> Arc<Content> {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    Content::load(&[pack]).expect("the base pack loads")
}

/// A state that hides its neighbours.
pub fn solid(content: &Content) -> BlockState {
    let states = (0..content.blocks.len()).map(|i| BlockState(i as u16));
    states
        .into_iter()
        .find(|state| content.blocks.props(*state).occludes)
        .expect("in the base pack")
}

/// Real terrain, as the server would send it.
pub fn terrain(content: &Arc<Content>) -> impl Fn(ColumnPos) -> Arc<Column> + use<> {
    let generator = TerrainGenerator::new(1, Arc::clone(content)).expect("a complete pack");
    move |pos| {
        let mut column = generator.generate(pos);
        column.stage = ColumnStage::Lit;
        Arc::new(column)
    }
}

pub fn square(radius: i32) -> impl Iterator<Item = ColumnPos> {
    (-radius..=radius).flat_map(move |z| (-radius..=radius).map(move |x| ColumnPos::new(x, z)))
}

pub fn camera(position: DVec3) -> Camera {
    Camera {
        position,
        yaw: 0.4,
        pitch: -0.3,
        fov_y: 1.2,
        aspect: 1.6,
    }
}

/// Remembers what it was told, like the renderer.
#[derive(Default)]
pub struct Screen {
    pub meshes: HashMap<SectionPos, SectionMesh>,
    /// Every upload in order.
    pub uploads: Vec<SectionPos>,
    links: HashMap<SectionPos, FaceLinks>,
}

impl Screen {
    /// What culling would go by: open where nothing was said.
    pub fn links(&self, pos: SectionPos) -> FaceLinks {
        self.links.get(&pos).copied().unwrap_or_default()
    }
}

impl MeshSink for Screen {
    fn upload(&mut self, pos: SectionPos, mesh: &SectionMesh) {
        self.uploads.push(pos);
        self.links.insert(pos, mesh.links);
        if mesh.is_empty() {
            self.meshes.remove(&pos);
        } else {
            self.meshes.insert(pos, mesh.clone());
        }
    }

    fn set_links(&mut self, pos: SectionPos, links: FaceLinks) {
        self.meshes.remove(&pos);
        self.links.insert(pos, links);
    }

    fn remove(&mut self, pos: SectionPos) {
        self.meshes.remove(&pos);
        self.links.remove(&pos);
    }
}

/// Runs until there is nothing left to mesh.
pub fn settle(world: &mut ClientWorld, camera: &Camera, screen: &mut Screen) {
    while !world.is_meshed() {
        world.start_meshes(camera);
        world.wait_for_meshes(screen);
    }
    // What needed no job is passed on by this, as in every frame of the game.
    world.finish_meshes(screen);
}

/// The mesh that a section should have, from what the world holds now.
pub fn expected(world: &ClientWorld, content: &Content, pos: SectionPos) -> SectionMesh {
    let around = Neighbourhood::gather(pos, |at| {
        let i = at.index_in_column()?;
        let column = world.column(at.column())?;
        Some((
            Arc::clone(&column.sections[i]),
            Arc::clone(&column.light[i]),
        ))
    });
    // Of sections at the edge of what is known only what they have is compared.
    let biomes = std::array::from_fn(|i| {
        let i = i as i32;
        let near = pos.column().offset(i % 3 - 1, i / 3 - 1);
        world.column(near).map_or_else(
            || vec![BiomeId::UNKNOWN; COLUMN_AREA].into(),
            |column| Arc::clone(column.biomes()),
        )
    });
    let around = around.with_biomes(biomes, Arc::clone(content.biomes.tints()));
    let mut mesh = SectionMesh::default();
    mesh_section(&around, &content.blocks, &mut Scratch::default(), &mut mesh);
    mesh
}

/// What is on its way, each with the step at which it arrives.
#[derive(Default)]
pub struct Wire {
    pub now: u32,
    /// Steps that a message needs, one way.
    pub delay: u32,
    /// Steps that light takes longer than all else, as if the client had no time left to read it.
    /// What comes after it waits.
    pub light_delay: u32,
    pub up: VecDeque<(u32, ClientMsg)>,
    pub down: VecDeque<(u32, ServerMsg)>,
}

impl Wire {
    /// What the server sends in this step.
    pub fn send_down(&mut self, msg: ServerMsg) {
        let is_light = matches!(msg, ServerMsg::LightChanged { .. });
        let late = if is_light { self.light_delay } else { 0 };
        self.down.push_back((self.now + self.delay + late, msg));
    }
}

/// The client's end of the wire.
pub struct Delayed(pub Arc<Mutex<Wire>>);

impl ClientTransport for Delayed {
    fn send(&mut self, msg: ClientMsg) -> Result<()> {
        let mut wire = self.0.lock().unwrap();
        let at = wire.now + wire.delay;
        wire.up.push_back((at, msg));
        Ok(())
    }

    fn try_recv(&mut self) -> Result<Option<ServerMsg>> {
        let mut wire = self.0.lock().unwrap();
        let now = wire.now;
        let arrived = wire.down.pop_front_if(|(at, _)| *at <= now);
        Ok(arrived.map(|(_, msg)| msg))
    }
}
