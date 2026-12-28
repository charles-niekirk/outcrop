//! The client's copy of the world, and which of its sections need a new mesh.

use std::sync::Arc;

use glam::{DVec3, Vec3};
use outcrop_content::{BiomeTints, BlockRegistry, Content, Shape, Tint};
use outcrop_jobs::{JobId, JobPool};
use outcrop_mesh::{FLUID_REACH, FaceLinks, Neighbourhood, connectivity, fluid_surface};
use outcrop_render::{Camera, FluidView};
use outcrop_types::{
    BiomeId, BlockPos, BlockState, ColumnPos, Direction, LocalPos, MAX_Y, MIN_Y, SECTION_SIZE,
    SECTIONS_PER_COLUMN, SectionPos,
};
use outcrop_world::{Column, Light, LightSection};
use rustc_hash::FxHashMap;

use crate::MeshSink;
use crate::fluid::{Blocks, Openings};
use crate::meshing::{Answer, Mesher};

/// How much further away a section seems that the camera does not see, as a factor of the squared
/// distance. Those next to the player still come before those on the horizon.
const OUT_OF_VIEW: i64 = 4;

/// How soon the light in open water gets weaker, per block below the surface.
const SKY_LOST: f64 = 0.03;

/// How many block columns further on a biome shows in the colours of blocks, as in the mesher.
const TINT_REACH: i32 = 2;

/// The columns that the server sent, and their meshes on the way to the screen.
///
/// A section is meshed once all 26 around it are known, and again whenever one of them changes.
/// Until the new mesh is there, the old one stays on the screen.
pub struct ClientWorld {
    content: Arc<Content>,
    columns: FxHashMap<ColumnPos, Slot>,
    mesher: Mesher,
    /// Every section that needs a mesh and has its neighbours. Also holds some that no longer do,
    /// which are left out when their turn comes.
    queue: Vec<Queued>,
    /// Of sections that needed no job, for the sink, which is not there when they are found.
    links: Vec<(SectionPos, FaceLinks)>,
    /// Sections with an edit of the player's that the sink does not have yet, each once.
    edited: Vec<SectionPos>,
    /// Reused by [`Self::finish_meshes`].
    answers: Vec<Answer>,
    failed: usize,
    openings: Openings,
    meshed: u64,
}

struct Slot {
    column: Arc<Column>,
    /// How many of the 8 columns around this one are there.
    around: u8,
    sections: [SectionState; SECTIONS_PER_COLUMN],
}

#[derive(Clone, Copy, Debug, Default)]
struct SectionState {
    mesh: MeshState,
    /// Whether the sink has quads of it.
    shown: bool,
    /// Whether it is in `ClientWorld::edited`.
    edited: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum MeshState {
    /// Needs a mesh.
    #[default]
    Dirty,
    /// A job makes one. An answer to any other request is out of date.
    Meshing {
        request: u64,
        job: JobId,
    },
    Done,
}

#[derive(Clone, Copy, Debug)]
struct Queued {
    /// The lowest goes first.
    rank: i64,
    pos: SectionPos,
}

impl Queued {
    /// The position decides between equals, so that the order depends on nothing else.
    fn key(&self) -> (i64, i32, i32, i32) {
        (self.rank, self.pos.y, self.pos.z, self.pos.x)
    }
}

/// For the overlay and for benchmarks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorldStats {
    pub columns: usize,
    /// Sections that wait for a job.
    pub queued: usize,
    /// Sections that jobs are working on.
    pub meshing: usize,
    /// Sections whose mesh could not be made because of a bug. They stay as they were.
    pub failed: usize,
    /// Meshes made since the start. Only a change of blocks or light adds to it.
    pub meshed: u64,
}

impl ClientWorld {
    pub fn new(content: Arc<Content>, jobs: Arc<JobPool>) -> Self {
        Self {
            mesher: Mesher::new(Arc::clone(&content), jobs),
            content,
            columns: FxHashMap::default(),
            queue: Vec::new(),
            links: Vec::new(),
            edited: Vec::new(),
            answers: Vec::new(),
            failed: 0,
            openings: Openings::default(),
            meshed: 0,
        }
    }

    pub fn column(&self, pos: ColumnPos) -> Option<&Arc<Column>> {
        self.columns.get(&pos).map(|slot| &slot.column)
    }

    /// The block at a place, or `None` where nothing is known.
    pub fn block(&self, pos: BlockPos) -> Option<BlockState> {
        self.column(pos.column()).map(|column| column.get(pos))
    }

    /// The light at a place, or `None` where nothing is known.
    pub fn light(&self, pos: BlockPos) -> Option<Light> {
        self.column(pos.column()).map(|column| column.light(pos))
    }

    pub fn stats(&self) -> WorldStats {
        WorldStats {
            columns: self.columns.len(),
            queued: self.queue.len(),
            meshing: self.mesher.out(),
            failed: self.failed,
            meshed: self.meshed,
        }
    }

    /// Whether everything that the player has changed was handed to the sink.
    pub fn has_shown_edits(&self) -> bool {
        self.edited.is_empty()
    }

    /// Whether every section that can be meshed has been, and handed to the sink.
    pub fn is_meshed(&self) -> bool {
        self.queue.is_empty() && self.mesher.out() == 0
    }

    /// Whether the column has all its neighbours, without which it is not drawn.
    pub fn is_surrounded(&self, pos: ColumnPos) -> bool {
        self.columns.get(&pos).is_some_and(|slot| slot.around == 8)
    }

    /// Whether the camera is in or right next to a block that occludes, or anywhere else from
    /// which the drawn world has holes: below the world, or where it is not drawn yet. See
    /// [`Terrain::set_eye_in_rock`](outcrop_render::Terrain::set_eye_in_rock).
    pub fn eye_in_rock(&self, camera: &Camera) -> bool {
        // A block that pokes through the near plane would let the eye see into rock, so it counts
        // as one the eye is in.
        let reach = near_reach(camera);
        let [low, high] = [-reach, reach].map(|by| BlockPos::containing(camera.position + by));
        (low.y..=high.y).any(|y| {
            (low.z..=high.z).any(|z| {
                (low.x..=high.x).any(|x| {
                    let pos = BlockPos::new(x, y, z);
                    if y < MIN_Y {
                        return true;
                    }
                    let column = self.columns.get(&pos.column());
                    let Some(slot) = column.filter(|slot| slot.around == 8) else {
                        return true;
                    };
                    y < MAX_Y && self.content.blocks.props(slot.column.get(pos)).occludes
                })
            })
        })
    }

    /// The fluid that the camera is in, or so close above that its near edge dips in.
    pub fn fluid_around(&mut self, camera: &Camera) -> Option<FluidView> {
        let eye = camera.position;
        let blocks = &self.content.blocks;
        let surface = fluid_surface(blocks, eye, near_reach(camera), |pos| self.block(pos))?;
        // Light is that of the middle of a block, and changes evenly in between.
        let first = eye - 0.5;
        let corner = BlockPos::containing(first);
        let part = first - first.floor();
        let (mut sky, mut block, mut total) = (0.0, 0.0, 0.0);
        for i in 0..8 {
            let [x, y, z] = [i & 1, i >> 1 & 1, i >> 2];
            let pos = BlockPos::new(corner.x + x, corner.y + y, corner.z + z);
            let known = self.column(pos.column()).filter(|column| {
                (MIN_Y..MAX_Y).contains(&pos.y) && !blocks.props(column.get(pos)).occludes
            });
            // Rock is dark inside, but does not darken what is in front of it.
            let Some(light) = known.map(|column| column.light(pos)) else {
                continue;
            };
            let share = |i: i32, part: f64| if i == 1 { part } else { 1.0 - part };
            let weight = share(x, part.x) * share(y, part.y) * share(z, part.z);
            sky += weight * f64::from(light.sky());
            block += weight * f64::from(light.block());
            total += weight;
        }
        let level = |sum: f64| if total > 0.0 { sum / total / 15.0 } else { 0.0 };
        // Light for blocks ends 15 of them below the surface. The fluid itself still glows with
        // what comes in from above, or the open sea would be black.
        let kind = blocks.props(surface.state).block;
        let mut openings = std::mem::take(&mut self.openings);
        let opening = openings.around(blocks, self, kind, (corner, part.to_array()));
        self.openings = openings;
        // The surface over the eye, or under a roof that of the nearest place without one.
        let (mut height, mut lift) = (surface.height, 0.0);
        if let Some(opening) = opening.filter(|_| !surface.open && eye.y < surface.height) {
            let middle = |top: BlockPos| top.min_corner() + DVec3::new(0.5, 0.0, 0.5);
            let get = |pos| self.block(pos);
            let there = opening.top.map(middle);
            let there = there.and_then(|top| fluid_surface(blocks, top, 0.0, get));
            height = there.map_or(eye.y, |there| there.height);
            lift = opening.lift();
        }
        let down = (height - eye.y).max(0.0);
        let above = opening.map_or(0.0, |opening| opening.light);
        Some(FluidView {
            surface: height + lift,
            tint: self.colour_around(blocks.props(surface.state).tint, eye),
            sky: level(sky).max(above / (1.0 + SKY_LOST * down)) as f32,
            block: level(block) as f32,
        })
    }

    fn biome(&self, x: i32, z: i32) -> Option<BiomeId> {
        let column = self.column(BlockPos::new(x, MIN_Y, z).column())?;
        Some(column.biome(x, z))
    }

    /// The number of a tint for something at `pos`: the one that a block there would have.
    pub(crate) fn tint_at(&self, tint: Tint, pos: BlockPos) -> u8 {
        if !BiomeTints::is_by_biome(tint) {
            return tint as u8;
        }
        let tints = self.content.biomes.tints();
        let (mut sum, mut count) = ([0; 3], 0);
        for (dx, dz) in (-TINT_REACH..=TINT_REACH)
            .flat_map(|dz| (-TINT_REACH..=TINT_REACH).map(move |dx| (dx, dz)))
        {
            // The server may say any position.
            let (x, z) = (pos.x.saturating_add(dx), pos.z.saturating_add(dz));
            let biome = self.biome(x, z).unwrap_or(BiomeId::UNKNOWN);
            let colour = tints.colour(tint, biome).map(u32::from);
            sum = std::array::from_fn(|i| sum[i] + colour[i]);
            count += 1;
        }
        tints.blended(sum, count)
    }

    /// The colour of a tint around a point, sRGB from 0 to 1. In the middle of a block it is that
    /// of the block, and it changes evenly in between, unlike the numbers of the palette.
    fn colour_around(&self, tint: Tint, at: DVec3) -> Vec3 {
        let tints = self.content.biomes.tints();
        let reach = f64::from(TINT_REACH) + 0.5;
        // How much of a block is within reach along one axis.
        let share = |block: i32, at: f64| {
            let low = f64::from(block).max(at - reach);
            (f64::from(block + 1).min(at + reach) - low).max(0.0)
        };
        let ends = |at: f64| (at - reach).floor() as i32..=(at + reach).floor() as i32;
        let (mut sum, mut total) = (DVec3::ZERO, 0.0);
        for z in ends(at.z) {
            for x in ends(at.x) {
                let Some(biome) = self.biome(x, z) else {
                    continue;
                };
                let weight = share(x, at.x) * share(z, at.z);
                sum += weight * DVec3::from(tints.colour(tint, biome).map(f64::from));
                total += weight;
            }
        }
        if total > 0.0 {
            (sum / total / 255.0).as_vec3()
        } else {
            Vec3::from(tints.colour(tint, BiomeId::UNKNOWN).map(f32::from)) / 255.0
        }
    }

    /// Takes in a column, also in place of an older one.
    pub fn load(&mut self, column: Arc<Column>) {
        let pos = column.pos;
        self.changed(pos.section(0), pos.section(SECTIONS_PER_COLUMN - 1));
        let sections = |pos: ColumnPos| (0..SECTIONS_PER_COLUMN).map(move |i| pos.section(i));
        if let Some(slot) = self.columns.get_mut(&pos) {
            slot.column = column;
            for changed in neighbours(pos).chain([pos]) {
                sections(changed).for_each(|section| self.mark(section));
            }
            return;
        }

        let mut around = 0;
        for neighbour in neighbours(pos) {
            if let Some(slot) = self.columns.get_mut(&neighbour) {
                slot.around += 1;
                around += 1;
                // It may have meshes from before this column went away for a while.
                for section in sections(neighbour) {
                    self.invalidate(section);
                }
            }
        }
        let slot = Slot {
            column,
            around,
            sections: Default::default(),
        };
        self.columns.insert(pos, slot);
        // Those that this column was missing for. None of them can be in the queue yet.
        for complete in neighbours(pos).chain([pos]) {
            self.enqueue(complete);
        }
    }

    /// Forgets a column, and takes it off the screen.
    pub fn unload(&mut self, pos: ColumnPos, sink: &mut impl MeshSink) {
        // First, or they would be said again of a column that is gone.
        self.pass_on_links(sink);
        self.edited.retain(|section| section.column() != pos);
        let Some(slot) = self.columns.remove(&pos) else {
            return;
        };
        self.changed(pos.section(0), pos.section(SECTIONS_PER_COLUMN - 1));
        for (i, section) in slot.sections.into_iter().enumerate() {
            if let MeshState::Meshing { job, .. } = section.mesh {
                self.mesher.cancel(job);
            }
            // Also those without quads, whose links the sink has.
            sink.remove(pos.section(i));
        }
        // They keep their meshes, which are still right.
        for neighbour in neighbours(pos) {
            if let Some(slot) = self.columns.get_mut(&neighbour) {
                slot.around -= 1;
            }
        }
    }

    /// Changes blocks in one section. Does nothing if it is not loaded.
    pub fn set_blocks(&mut self, section: SectionPos, blocks: &[(LocalPos, BlockState)]) {
        let Some(slot) = self.columns.get_mut(&section.column()) else {
            return;
        };
        // One bit for each of the 27 sections that see a change.
        let mut touched = 0;
        for &(local, state) in blocks {
            let pos = section.block(local);
            // The server also says what the client knows already, such as its own edits.
            if slot.column.get(pos) != state {
                let old = Arc::make_mut(&mut slot.column).set(pos, state);
                touched |= seen_from(&self.content.blocks, local, [old, state]);
            }
        }
        if touched != 0 {
            self.changed(section, section);
            self.touch(section, touched);
        }
    }

    /// Changes one block and its light together. If `edited`, the player did it and wants to see
    /// it before anything else. Does nothing if the section is not loaded.
    pub(crate) fn set_voxel(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        light: Light,
        edited: bool,
    ) {
        let section = pos.section();
        let slot = self.columns.get_mut(&pos.column());
        let (Some(slot), Some(i)) = (slot, section.index_in_column()) else {
            return;
        };
        if (slot.column.get(pos), slot.column.light(pos)) == (state, light) {
            return;
        }
        let column = Arc::make_mut(&mut slot.column);
        let old = column.set(pos, state);
        if column.light[i].get(pos.local()) != light {
            Arc::make_mut(&mut column.light[i]).set(pos.local(), light);
        }
        let touched = seen_from(&self.content.blocks, pos.local(), [old, state]);
        self.openings.changed(pos, pos);
        self.touch(section, touched);
        if edited {
            for near in around(section, touched) {
                if !self.is_surrounded(near.column()) {
                    continue;
                }
                if let Some(state) = self.state(near)
                    && !std::mem::replace(&mut state.edited, true)
                {
                    self.edited.push(near);
                }
            }
        }
    }

    /// Replaces the light of one section. Does nothing if it is not loaded.
    pub fn set_light(&mut self, section: SectionPos, light: Arc<LightSection>) {
        let slot = self.columns.get_mut(&section.column());
        if let (Some(slot), Some(i)) = (slot, section.index_in_column()) {
            Arc::make_mut(&mut slot.column).light[i] = light;
            self.changed(section, section);
            // Faces take their light from the voxels in front of them, also across borders.
            self.touch(section, (1 << 27) - 1);
        }
    }

    /// Blocks or light are not what they were between two sections, both included.
    fn changed(&mut self, low: SectionPos, high: SectionPos) {
        let last = |pos: SectionPos| {
            let (low, most) = (pos.origin(), SECTION_SIZE - 1);
            BlockPos::new(low.x + most, low.y + most, low.z + most)
        };
        self.openings.changed(low.origin(), last(high));
    }

    /// Marks those of the sections around `middle` whose bit is set.
    fn touch(&mut self, middle: SectionPos, touched: u32) {
        for pos in around(middle, touched) {
            self.mark(pos);
        }
    }

    fn state(&mut self, pos: SectionPos) -> Option<&mut SectionState> {
        let index = pos.index_in_column()?;
        Some(&mut self.columns.get_mut(&pos.column())?.sections[index])
    }

    /// The section needs a new mesh, and one that is being made is out of date. Returns whether
    /// it did not need one before.
    fn invalidate(&mut self, pos: SectionPos) -> bool {
        let Some(state) = self.state(pos) else {
            return false;
        };
        let before = std::mem::replace(&mut state.mesh, MeshState::Dirty);
        if let MeshState::Meshing { job, .. } = before {
            self.mesher.cancel(job);
        }
        before != MeshState::Dirty
    }

    /// The section or something next to it has changed.
    fn mark(&mut self, pos: SectionPos) {
        // Otherwise it is in the queue already, or will be once it has all its neighbours.
        if self.invalidate(pos) && self.is_surrounded(pos.column()) {
            self.queue.push(Queued { rank: 0, pos });
        }
    }

    /// Queues what a column needs, if it has just got the last of its neighbours. Sections that
    /// are plainly without faces need no job.
    fn enqueue(&mut self, pos: ColumnPos) {
        let Some(around) = Around::find(&self.columns, pos) else {
            return;
        };
        let mut hidden = [false; SECTIONS_PER_COLUMN];
        for (i, hidden) in hidden.iter_mut().enumerate() {
            *hidden = around.hides(i, &self.content);
        }
        let Some(slot) = self.columns.get_mut(&pos) else {
            return;
        };
        for (i, state) in slot.sections.iter_mut().enumerate() {
            if state.mesh != MeshState::Dirty {
                continue;
            }
            if hidden[i] && !state.shown {
                state.mesh = MeshState::Done;
                // It is uniform, so this costs nothing.
                let links = connectivity(&slot.column.sections[i], &self.content.blocks);
                self.links.push((pos.section(i), links));
            } else {
                let pos = pos.section(i);
                self.queue.push(Queued { rank: 0, pos });
            }
        }
    }

    /// Hands sections to the job pool: those that the player has edited, then those on the screen
    /// that have changed, then the nearest, those in view first.
    pub fn start_meshes(&mut self, camera: &Camera) {
        let room = self.mesher.room(self.edited.len());
        if self.queue.is_empty() || room == 0 {
            return;
        }
        let frustum = camera.frustum();
        let columns = &self.columns;
        self.queue.retain_mut(|queued| {
            let Queued { rank, pos } = queued;
            let slot = columns.get(&pos.column()).filter(|slot| slot.around == 8);
            let state = slot.zip(pos.index_in_column()).map(|(s, i)| s.sections[i]);
            // It may have gone, or be here twice.
            let Some(state) = state.filter(|state| state.mesh == MeshState::Dirty) else {
                return false;
            };
            let middle = pos.origin().min_corner() + DVec3::splat(f64::from(SECTION_SIZE) / 2.0);
            let distance = middle.distance_squared(camera.position) as i64;
            // Each kind below all that follow, but still in order.
            *rank = match state.shown {
                _ if state.edited => distance - (i64::MAX >> 1) - (i64::MAX >> 2),
                true => distance - (i64::MAX >> 1),
                false if frustum.sees_section(*pos) => distance,
                false => distance * OUT_OF_VIEW,
            };
            true
        });
        if self.queue.len() > room {
            self.queue.select_nth_unstable_by_key(room, Queued::key);
        }
        let count = room.min(self.queue.len());
        self.queue[..count].sort_unstable_by_key(Queued::key);

        let mut started = 0;
        for i in 0..count {
            let Queued { rank, pos } = self.queue[i];
            // The second entry of a section that is here twice.
            let is_dirty = |s: &mut SectionState| s.mesh == MeshState::Dirty;
            if !self.state(pos).is_some_and(is_dirty) {
                continue;
            }
            let Some(around) = Around::find(&self.columns, pos.column()) else {
                continue;
            };
            let (request, job) = self
                .mesher
                .request(around.neighbourhood(pos, &self.content), rank);
            started += 1;
            if let Some(state) = self.state(pos) {
                state.mesh = MeshState::Meshing { request, job };
            }
        }
        debug_assert!(started <= room);
        self.queue.drain(..count);
    }

    /// Tells the sink what was found out without a job. Before any answer, which is newer.
    fn pass_on_links(&mut self, sink: &mut impl MeshSink) {
        for (pos, links) in self.links.drain(..) {
            sink.set_links(pos, links);
        }
    }

    /// Passes on the meshes that are finished.
    pub fn finish_meshes(&mut self, sink: &mut impl MeshSink) {
        self.pass_on_links(sink);
        while let Some(answer) = self.mesher.answer() {
            self.finish(answer, sink);
        }
    }

    /// Waits for all meshes that were started and passes them on, always in the same order. Only
    /// for scripts, which have to repeat exactly.
    pub fn wait_for_meshes(&mut self, sink: &mut impl MeshSink) {
        self.pass_on_links(sink);
        let mut answers = std::mem::take(&mut self.answers);
        self.mesher.wait(&mut answers);
        for answer in answers.drain(..) {
            self.finish(answer, sink);
        }
        self.answers = answers;
    }

    fn finish(&mut self, answer: Answer, sink: &mut impl MeshSink) {
        let Answer {
            pos,
            request,
            done,
            mesh,
        } = answer;
        let current = |s: &&mut SectionState| matches!(s.mesh, MeshState::Meshing { request: latest, .. } if latest == request);
        // Otherwise the section has changed since, or is gone.
        if let Some(state) = self.state(pos).filter(current) {
            state.mesh = MeshState::Done;
            let edited = std::mem::take(&mut state.edited);
            if done {
                if state.shown || !mesh.is_empty() {
                    sink.upload(pos, &mesh);
                    if edited {
                        sink.hurry(pos);
                    }
                } else {
                    sink.set_links(pos, mesh.links);
                }
                state.shown = !mesh.is_empty();
                self.meshed += 1;
            } else {
                // It would panic again, so it waits for the next change.
                tracing::error!(?pos, "a section could not be meshed");
                self.failed += 1;
            }
            if edited {
                self.edited.retain(|other| *other != pos);
            }
        }
        self.mesher.recycle(mesh);
    }
}

impl Drop for ClientWorld {
    /// The pool goes on without this world, so it must not keep its jobs.
    fn drop(&mut self) {
        for state in self.columns.values().flat_map(|slot| &slot.sections) {
            if let MeshState::Meshing { job, .. } = state.mesh {
                self.mesher.cancel(job);
            }
        }
    }
}

impl Blocks for ClientWorld {
    fn block(&self, pos: BlockPos) -> Option<BlockState> {
        self.block(pos)
    }

    fn sky_light(&self, pos: BlockPos) -> u8 {
        self.column(pos.column())
            .map_or(0, |column| column.light(pos).sky())
    }
}

/// How far the corners of the near plane are from the eye.
fn near_reach(camera: &Camera) -> f64 {
    let tan = f64::from(camera.fov_y / 2.0).tan();
    let aspect = f64::from(camera.aspect);
    f64::from(Camera::NEAR) * (1.0 + tan * tan * (1.0 + aspect * aspect)).sqrt()
}

/// Which of the 27 sections around a voxel's have faces that depend on it, when it changes from one
/// of `states` to the other: a bit for each, in `y`, `z`, `x` order.
fn seen_from(blocks: &BlockRegistry, local: LocalPos, states: [BlockState; 2]) -> u32 {
    let reach = |at: u32| {
        [
            -i32::from(at == 0),
            i32::from(at == SECTION_SIZE as u32 - 1),
        ]
    };
    let [x, mut y, z] = [local.x(), local.y(), local.z()].map(reach);
    // The surface of a fluid shows how deep it is, so it sees further down than the rest.
    let is_fluid = |state| blocks.props(state).shape == Shape::Fluid;
    if local.y() + FLUID_REACH >= SECTION_SIZE as u32 && states.into_iter().any(is_fluid) {
        y[1] = 1;
    }
    let mut seen = 0;
    for dy in y[0]..=y[1] {
        for dz in z[0]..=z[1] {
            for dx in x[0]..=x[1] {
                seen |= 1 << ((dy + 1) * 9 + (dz + 1) * 3 + dx + 1);
            }
        }
    }
    seen
}

/// Those of the 27 sections around `middle` whose bit is set.
fn around(middle: SectionPos, bits: u32) -> impl Iterator<Item = SectionPos> {
    (0..27).filter(move |i| bits >> i & 1 == 1).map(move |i| {
        let [dx, dy, dz] = [i % 3 - 1, i / 9 - 1, i / 3 % 3 - 1];
        SectionPos::new(middle.x + dx, middle.y + dy, middle.z + dz)
    })
}

/// The 8 columns around one.
fn neighbours(pos: ColumnPos) -> impl Iterator<Item = ColumnPos> {
    let offsets = (-1..=1).flat_map(|dz| (-1..=1).map(move |dx| (dx, dz)));
    offsets
        .filter(|&offset| offset != (0, 0))
        .map(move |(dx, dz)| pos.offset(dx, dz))
}

/// A column and the 8 around it, in `z`, `x` order.
struct Around<'a> {
    columns: [&'a Arc<Column>; 9],
    middle: ColumnPos,
}

impl<'a> Around<'a> {
    /// `None` unless all are there.
    fn find(columns: &'a FxHashMap<ColumnPos, Slot>, middle: ColumnPos) -> Option<Self> {
        let slot = columns.get(&middle).filter(|slot| slot.around == 8)?;
        let mut found = [&slot.column; 9];
        for (i, column) in (0..).zip(&mut found) {
            let pos = middle.offset(i % 3 - 1, i / 3 - 1);
            *column = &columns.get(&pos)?.column;
        }
        Some(Self {
            columns: found,
            middle,
        })
    }

    fn column(&self, pos: ColumnPos) -> &'a Column {
        let (dx, dz) = (pos.x - self.middle.x, pos.z - self.middle.z);
        self.columns[((dz + 1) * 3 + dx + 1) as usize]
    }

    fn neighbourhood(&self, pos: SectionPos, content: &Content) -> Neighbourhood {
        Neighbourhood::gather(pos, |at| {
            let i = at.index_in_column()?;
            let column = self.column(at.column());
            Some((
                Arc::clone(&column.sections[i]),
                Arc::clone(&column.light[i]),
            ))
        })
        .with_biomes(
            self.columns.map(|column| Arc::clone(column.biomes())),
            Arc::clone(content.biomes.tints()),
        )
    }

    /// Whether it is plain without a look at single blocks that a section has no faces: all air,
    /// or solid between solid neighbours. True for most sections.
    fn hides(&self, index: usize, content: &Content) -> bool {
        let uniform = |pos: SectionPos| {
            let i = pos.index_in_column()?;
            let state = self.column(pos.column()).sections[i].as_uniform()?;
            Some(content.blocks.props(state))
        };
        let pos = self.middle.section(index);
        let Some(props) = uniform(pos) else {
            return false;
        };
        let solid = |pos: SectionPos| match pos.index_in_column() {
            // Below the world counts as solid, above it is open.
            None => pos.y < self.middle.section(0).y,
            Some(_) => uniform(pos).is_some_and(|props| props.occludes),
        };
        props.shape == Shape::None
            || props.occludes && Direction::ALL.into_iter().all(|side| solid(pos.step(side)))
    }
}
