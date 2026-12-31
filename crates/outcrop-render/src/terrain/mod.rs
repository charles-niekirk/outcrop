//! Draws the sections of the world.
//!
//! Quads lie in a few large storage buffers, the pages, and the vertex shader fetches them from
//! there: there are no vertex buffers. One index buffer serves all sections. A draw picks its
//! quads with `base_vertex` and its section's origin with `first_instance`.
//!
//! | File | Role |
//! | --- | --- |
//! | `store.rs` | What lies where, and what still has to go to the GPU |
//! | `ranges.rs` | Free space in a page |
//! | `cull.rs` | Which sections and directions to draw, and in what order |
//! | `textures.rs` | PNG files to a texture array with mip levels |
//! | `animation.rs` | Where the frames of textures that move lie in that array |
//!
//! What is blended lies in the same buffers, but [`Translucent`] draws it.

mod animation;
mod cull;
mod ranges;
mod store;
#[cfg(test)]
mod tests;
mod textures;

pub(crate) use animation::Strip;
pub(crate) use textures::{linear_of, load_sprites, outline_of};

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use glam::DVec3;
use outcrop_content::{Content, PALETTE};
use outcrop_mesh::{FaceLinks, Quad, SectionMesh, layout, model_layout};
use outcrop_types::{Axis, BlockPos, Direction, Result, SectionPos};
use wgpu::util::{DeviceExt as _, DrawIndexedIndirectArgs, StagingBelt};

use crate::{
    Frustum, Pass, PassSetup, Prepare, Stage, depth_test,
    frame::{FLUID_DEEP, FLUID_DENSITY},
    item::{Items, Parts},
    moving::{MovingBlocks, Resources},
    translucent::{Shared, Translucent, Visible, lock},
};
use cull::Rest;
pub use cull::SectionGraph;
pub(crate) use ranges::Ranges;
use store::{LAYERS, Store, Transfer};

const TERRAIN_WGSL: &str = include_str!("../shaders/terrain.wgsl");
const MODEL_WGSL: &str = include_str!("../shaders/model.wgsl");
const MOVING_WGSL: &str = include_str!("../shaders/moving.wgsl");
const ITEM_WGSL: &str = include_str!("../shaders/item.wgsl");

/// Lists of draws: one for each layer of block faces, and one for all other solid shapes.
const LISTS: usize = LAYERS + 1;

/// Of one storage buffer of quads, unless the device allows less. Holds 5.6 million.
const PAGE_BYTES: u64 = 64 << 20;
/// The most quads in one draw, so that 16-bit indices reach them. More take several draws.
const DRAW_QUADS: u32 = (1 << 16) / 4 - 1;
/// Uploads share buffers of this size.
const STAGING_BYTES: u64 = 2 << 20;
const DEFAULT_UPLOAD_BUDGET: u64 = 8 << 20;
/// Sections there is room for at first.
const ORIGINS: u32 = 1 << 14;
const ORIGIN_BYTES: u64 = size_of::<[i32; 4]>() as u64;
const DRAW_BYTES: u64 = size_of::<DrawIndexedIndirectArgs>() as u64;

/// What to do about sections that lie behind rock, see [`SectionGraph`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CullingView {
    /// Leave them out.
    #[default]
    On,
    /// Draw only them, to see what is left out.
    ShowCulled,
    /// Draw them too.
    Off,
}

impl CullingView {
    /// The next one, to go round with one key.
    pub fn next(self) -> Self {
        match self {
            Self::On => Self::ShowCulled,
            Self::ShowCulled => Self::Off,
            Self::Off => Self::On,
        }
    }
}

/// Draws sections of blocks. Hand it meshes with [`Self::upload`] through
/// [`Renderer::pass_mut`](crate::Renderer::pass_mut); neither that nor [`Self::remove`] touches
/// the GPU, which happens in the next frames within [`Self::set_upload_budget`].
///
/// Draws what is solid. For water and glass add [`Self::translucent`] to the same renderer.
#[derive(Debug)]
pub struct Terrain {
    store: Store,
    /// In the order of the lists of draws.
    pipelines: [wgpu::RenderPipeline; LISTS],
    group_layout: wgpu::BindGroupLayout,
    indices: wgpu::Buffer,
    origins: wgpu::Buffer,
    textures: wgpu::TextureView,
    sampler: wgpu::Sampler,
    tints: wgpu::Buffer,
    /// A [`Strip`](animation::Strip) per texture.
    strips: wgpu::Buffer,
    pages: Vec<Page>,
    belt: StagingBelt,
    upload_budget: u64,
    /// Which sections are linked through.
    graph: SectionGraph,
    view: CullingView,
    /// Frames that go without a walk.
    rest: Rest,
    /// See [`Self::set_eye_in_rock`].
    eye_in_rock: bool,
    /// The visible sections, see [`cull::visible`].
    order: Vec<u64>,
    /// The arguments of all draws, when they go to the GPU in a buffer.
    indirect: wgpu::Buffer,
    can_multi_draw: bool,
    multi_draw: bool,
    /// What the pass for blended faces has to know.
    shared: Arc<Mutex<Shared>>,
    stats: TerrainStats,
}

/// A buffer of quads.
#[derive(Debug)]
struct Page {
    quads: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// What to draw from it in this frame.
    draws: [Vec<DrawIndexedIndirectArgs>; LISTS],
    /// Where each list lies in `Terrain::indirect`, in bytes.
    offsets: [u64; LISTS],
}

/// Of the last frame that was drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerrainStats {
    /// Sections on the GPU.
    pub sections: usize,
    /// Quads on the GPU.
    pub quads: u64,
    /// Sections that still wait to go there.
    pub waiting: usize,
    /// Those of them that go before the others, see [`Terrain::hurry`].
    pub hurried: usize,
    /// Bytes that went there in this frame.
    pub uploaded: u64,
    /// Size of the buffers of quads.
    pub buffer_bytes: u64,
    pub visible_sections: usize,
    /// Sections that the camera looks at, but that were left out because they lie behind rock.
    pub culled_sections: usize,
    pub culling: CullingView,
    /// Whether this frame walked through the sections to find those.
    pub walked: bool,
    /// Set while walks are few and far between because the last one found little: what it left
    /// out. Frames without a walk leave out nothing.
    pub resting: Option<usize>,
    /// Those of blended faces included, as in `drawn_quads`.
    pub draws: usize,
    /// Quads in those draws.
    pub drawn_quads: u64,
}

impl Terrain {
    /// Loads the textures that `content` names from `packs`, the same folders that it came from.
    ///
    /// # Errors
    /// If a texture is missing, damaged or of the wrong size, with its path, or if the device
    /// cannot hold that many.
    pub fn new(setup: &PassSetup<'_>, content: &Content, packs: &[PathBuf]) -> Result<Self> {
        let page_bytes = PAGE_BYTES.min(setup.gpu.device.limits().max_storage_buffer_binding_size);
        let page_quads = page_bytes / layout::STRIDE as u64;
        // Fits: a page is at most `PAGE_BYTES`.
        Self::with_sizes(setup, content, packs, page_quads as u32, ORIGINS)
    }

    fn with_sizes(
        setup: &PassSetup<'_>,
        content: &Content,
        packs: &[PathBuf],
        page_quads: u32,
        origins: u32,
    ) -> Result<Self> {
        let (textures, strips) = textures::load(setup.gpu, content, packs)?;
        let device = &setup.gpu.device;
        let group_layout = group_layout(device);
        let indices: Vec<u16> = (0..DRAW_QUADS)
            .flat_map(|quad| layout::INDICES.map(|vertex| (quad * 4 + vertex) as u16))
            .collect();
        let tints = content.biomes.tints().palette().map(|[r, g, b]| {
            let [r, g, b] = [r, g, b].map(textures::linear);
            [r, g, b, 1.0]
        });
        let init = |label, contents, usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let can_multi_draw = device
            .features()
            .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE);
        Ok(Self {
            store: Store::new(page_quads),
            pipelines: pipelines(setup, &group_layout),
            shared: Arc::new(Mutex::new(Shared::new(can_multi_draw))),
            group_layout,
            indices: init(
                "terrain indices",
                bytemuck::cast_slice(&indices),
                wgpu::BufferUsages::INDEX,
            ),
            origins: origin_buffer(device, origins),
            textures,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("block textures"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                // Anisotropic filtering demands this. The shader keeps pixels sharp up close.
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: 8,
                ..Default::default()
            }),
            tints: init(
                "tints",
                bytemuck::cast_slice(&tints),
                wgpu::BufferUsages::UNIFORM,
            ),
            strips: init(
                "texture strips",
                bytemuck::cast_slice(&strips),
                wgpu::BufferUsages::STORAGE,
            ),
            pages: Vec::new(),
            belt: StagingBelt::new(device.clone(), STAGING_BYTES),
            upload_budget: DEFAULT_UPLOAD_BUDGET,
            graph: SectionGraph::default(),
            view: CullingView::default(),
            rest: Rest::default(),
            eye_in_rock: false,
            order: Vec::new(),
            indirect: indirect_buffer(device, 1024),
            can_multi_draw,
            multi_draw: can_multi_draw,
            stats: TerrainStats::default(),
        })
    }

    /// The pass that draws what is blended. Add it to the same renderer, once.
    pub fn translucent(&self, setup: &PassSetup<'_>) -> Translucent {
        let shared = Arc::clone(&self.shared);
        Translucent::new(setup, shared, blended_pipeline(setup, &self.group_layout))
    }

    /// The pass that draws blocks outside of the grid. Add it to the same renderer, once.
    pub fn moving(&self, setup: &PassSetup<'_>) -> MovingBlocks {
        let kind = Kind {
            vertex: "vs_moving",
            fragment: "fs_opaque",
            double_sided: false,
            blended: false,
        };
        let layout = self.group_layout.clone();
        let pipeline = pipeline(setup, &layout, &shader(setup), &kind);
        MovingBlocks::new(pipeline, layout, self.resources())
    }

    /// The pass that draws items on the ground, and icons. Add it to the same renderer, once and
    /// after this one.
    ///
    /// # Errors
    /// If the picture of an item is missing or damaged, as in [`Self::new`].
    pub fn items(
        &self,
        setup: &PassSetup<'_>,
        content: &Content,
        packs: &[PathBuf],
    ) -> Result<Items> {
        let parts = Parts {
            shader: shader(setup),
            layout: self.group_layout.clone(),
            resources: self.resources(),
        };
        Items::new(setup, parts, content, packs)
    }

    fn resources(&self) -> Resources {
        Resources {
            textures: self.textures.clone(),
            sampler: self.sampler.clone(),
            tints: self.tints.clone(),
            strips: self.strips.clone(),
        }
    }

    /// Shows a section with these quads from one of the next frames on. Until then it stays as
    /// it was, and so do its [links](SectionMesh::links). Replaces an earlier mesh. An empty one
    /// is the same as [`Self::set_links`].
    ///
    /// Sections go in the order in which they came, those that are shown already before new ones.
    /// New ones still get a turn after every few of those.
    pub fn upload(&mut self, pos: SectionPos, mesh: &SectionMesh) {
        if mesh.is_empty() {
            self.set_links(pos, mesh.links);
        } else {
            self.store.upload(pos, mesh);
        }
    }

    /// Lets a section that was just [uploaded](Self::upload) go before all others that wait. For
    /// what the player did and wants to see.
    pub fn hurry(&mut self, pos: SectionPos) {
        self.store.hurry(pos);
    }

    /// Stops showing a section that has no quads, and takes note of which of its faces see each
    /// other, which matters for what lies behind it: air is open, rock is not.
    pub fn set_links(&mut self, pos: SectionPos, links: FaceLinks) {
        if let Some(slot) = self.store.remove(pos) {
            lock(&self.shared).set(slot, &[]);
        }
        self.graph.set(pos, links);
    }

    /// Stops showing a section, and forgets a mesh of it that is still waiting. It counts as
    /// open from then on.
    pub fn remove(&mut self, pos: SectionPos) {
        self.set_links(pos, FaceLinks::ALL);
    }

    /// Sections behind rock are left out, unless said otherwise. See [`CullingView`].
    ///
    /// While there is little to leave out, most frames do not look for it and draw everything.
    pub fn set_culling_view(&mut self, view: CullingView) {
        self.view = view;
    }

    pub fn culling_view(&self) -> CullingView {
        self.view
    }

    /// Makes the next frame walk, whatever the last walk found. For counts of a single frame,
    /// which must not depend on where in a rest that frame falls.
    pub fn end_rest(&mut self) {
        self.rest = Rest::default();
    }

    /// Say whether the camera is in or right next to a block that occludes, or anywhere else
    /// from which the drawn world has holes, such as below it. Nothing is culled then, because
    /// an eye in rock sees through it to what lies behind.
    pub fn set_eye_in_rock(&mut self, in_rock: bool) {
        self.eye_in_rock = in_rock;
    }

    /// The most bytes to send to the GPU in one frame, 8 MB unless set. The rest waits, but at
    /// least one section goes each frame.
    pub fn set_upload_budget(&mut self, bytes: u64) {
        self.upload_budget = bytes;
    }

    /// Whether to send all draws in one call, where the device can. The picture is the same.
    pub fn set_multi_draw(&mut self, on: bool) {
        self.multi_draw = on && self.can_multi_draw;
        lock(&self.shared).multi_draw = self.multi_draw;
    }

    pub fn stats(&self) -> TerrainStats {
        self.stats
    }
}

impl Pass for Terrain {
    fn name(&self) -> &'static str {
        "terrain"
    }

    fn stage(&self) -> Stage {
        Stage::Opaque
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        self.store.begin_frame();
        self.stats.uploaded = self.transfer(ctx);
        self.list_draws(ctx.frame.camera.position, ctx.frustum);
        if self.multi_draw {
            self.write_draws(ctx);
        }
        // The staging buffers come back once `ctx.encoder` is submitted, which always happens.
        self.belt.finish_and_recall_on_submit(ctx.encoder);
    }

    fn visible(&self) -> bool {
        self.stats.draws > 0
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        render_pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint16);
        for (layer, pipeline) in self.pipelines.iter().enumerate() {
            if self.pages.iter().all(|page| page.draws[layer].is_empty()) {
                continue;
            }
            render_pass.set_pipeline(pipeline);
            for page in &self.pages {
                if !page.draws[layer].is_empty() {
                    render_pass.set_bind_group(1, &page.group, &[]);
                    self.submit(render_pass, page, layer);
                }
            }
        }
    }
}

impl Terrain {
    /// Sends waiting sections to the GPU, as far as the budget allows.
    fn transfer(&mut self, ctx: &mut Prepare<'_>) -> u64 {
        let Self {
            store,
            group_layout,
            origins,
            textures,
            sampler,
            tints,
            strips,
            pages,
            belt,
            upload_budget,
            stats,
            graph,
            shared,
            ..
        } = self;
        let mut shared = lock(shared);
        let shared = &mut *shared;
        let device = &ctx.gpu.device;
        let encoder = &mut *ctx.encoder;
        let group = |quads: &wgpu::Buffer, origins: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("terrain"),
                layout: group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: quads.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: origins.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(textures),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: tints.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: strips.as_entire_binding(),
                    },
                ],
            })
        };
        let mut new_groups = false;
        let bytes = store.transfer(*upload_budget, |transfer| {
            let Transfer {
                pos,
                slot,
                page,
                page_quads,
                first,
                quads,
                blended,
                links,
            } = transfer;
            graph.set(pos, links);
            shared.set(slot, blended);
            // The store fills its pages in order, so at most one is new.
            if page as usize == pages.len() {
                let size = u64::from(page_quads) * layout::STRIDE as u64;
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("terrain quads"),
                    size,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                stats.buffer_bytes += size;
                new_groups = true;
                pages.push(Page {
                    group: group(&buffer, origins),
                    quads: buffer,
                    draws: Default::default(),
                    offsets: [0; LISTS],
                });
            }
            let at = u64::from(slot) * ORIGIN_BYTES;
            if at >= origins.size() {
                let larger = origin_buffer(device, 2 * slot);
                encoder.copy_buffer_to_buffer(origins, 0, &larger, 0, origins.size());
                *origins = larger;
                new_groups = true;
                for page in pages.iter_mut() {
                    page.group = group(&page.quads, origins);
                }
            }
            let corner = pos.origin();
            let corner = [corner.x, corner.y, corner.z, 0];
            write(belt, encoder, origins, at, bytemuck::bytes_of(&corner));
            let at = u64::from(first) * layout::STRIDE as u64;
            let page = &pages[page as usize];
            write(belt, encoder, &page.quads, at, bytemuck::cast_slice(quads));
        });
        if new_groups {
            shared.pages = pages.iter().map(|page| page.group.clone()).collect();
        }
        bytes
    }

    /// Finds out what to draw in this frame, for each page and list.
    fn list_draws(&mut self, eye: DVec3, frustum: &Frustum) {
        let sections = self.store.positions();
        let eye_section = BlockPos::containing(eye).section();
        // Only the usual view rests. After anything else it walks at once.
        let may_rest = self.view == CullingView::On && !self.eye_in_rock;
        if !may_rest {
            self.rest = Rest::default();
        }
        let walked = self.view != CullingView::Off
            && !self.eye_in_rock
            && self.rest.is_over(eye_section)
            && cull::bounds(sections).is_some_and(|bounds| self.graph.walk(eye, frustum, bounds));
        let (graph, only_culled) = (&self.graph, self.view == CullingView::ShowCulled);
        let mut culled_sections = 0;
        cull::visible(
            sections,
            eye,
            frustum,
            |pos| {
                let reached = !walked || graph.reached(pos);
                culled_sections += usize::from(!reached);
                reached != only_culled
            },
            &mut self.order,
        );
        if walked && may_rest {
            let in_view = self.order.len() + culled_sections;
            self.rest.walked(eye_section, culled_sections, in_view);
        }
        for page in &mut self.pages {
            page.draws.iter_mut().for_each(Vec::clear);
        }
        let mut drawn_quads = 0;
        let mut blended_draws = 0;
        let mut shared = lock(&self.shared);
        shared.clear_visible();
        // Near things first, to hide what is behind them, but within a page only.
        for &entry in &self.order {
            let index = entry as u32 as usize;
            let pos = sections[index];
            let facing = cull::facing(eye, pos);
            let placed = self.store.placed(index);
            let page = &mut self.pages[placed.page as usize];
            // From the start of the page, in quads of the size that the list has.
            let mut push = |list: usize, first: u32, count: u32| {
                drawn_quads += u64::from(count);
                for start in (0..count).step_by(DRAW_QUADS as usize) {
                    page.draws[list].push(DrawIndexedIndirectArgs {
                        index_count: (count - start).min(DRAW_QUADS) * 6,
                        instance_count: 1,
                        first_index: 0,
                        // Fits: a page has far fewer than 2^29 quads.
                        base_vertex: ((first + start) * 4) as i32,
                        first_instance: placed.slot,
                    });
                }
            };
            let parts = &placed.parts;
            let mut before = 0;
            for (layer, ends) in parts.ends.iter().enumerate() {
                cull::runs(before, ends, facing, |run| {
                    push(layer, placed.first + run.start, run.end - run.start);
                });
                before = ends[cull::ORDER.len() - 1];
            }
            push(LAYERS, placed.first_model(), parts.models);
            if parts.blended > 0 {
                drawn_quads += u64::from(parts.blended);
                blended_draws += 1;
                shared.push_visible(Visible {
                    pos,
                    slot: placed.slot,
                    page: placed.page,
                    first: placed.first_blended(),
                });
            }
        }
        drop(shared);

        let draws = self.pages.iter().flat_map(|page| &page.draws);
        self.stats = TerrainStats {
            sections: sections.len(),
            quads: self.store.quads(),
            waiting: self.store.waiting(),
            hurried: self.store.hurried(),
            visible_sections: self.order.len(),
            culled_sections,
            culling: self.view,
            walked,
            resting: self.rest.found_little(),
            draws: draws.map(Vec::len).sum::<usize>() + blended_draws,
            drawn_quads,
            ..self.stats
        };
    }

    /// Puts the arguments of all draws in a buffer for [`Self::submit`].
    fn write_draws(&mut self, ctx: &mut Prepare<'_>) {
        // A little more than needed, as blended ones are counted.
        let bytes = self.stats.draws as u64 * DRAW_BYTES;
        if bytes > self.indirect.size() {
            let draws = self.stats.draws.next_power_of_two() as u64;
            self.indirect = indirect_buffer(&ctx.gpu.device, draws);
        }
        let mut at = 0;
        for page in &mut self.pages {
            for (draws, offset) in page.draws.iter().zip(&mut page.offsets) {
                let bytes = bytemuck::cast_slice(draws);
                write(&mut self.belt, ctx.encoder, &self.indirect, at, bytes);
                *offset = at;
                at += bytes.len() as u64;
            }
        }
    }

    /// Records the draws of one list from one page, whose bind group and pipeline are set.
    fn submit(&self, render_pass: &mut wgpu::RenderPass<'static>, page: &Page, layer: usize) {
        let draws = &page.draws[layer];
        if self.multi_draw {
            let offset = page.offsets[layer];
            render_pass.multi_draw_indexed_indirect(&self.indirect, offset, draws.len() as u32);
            return;
        }
        for draw in draws {
            render_pass.draw_indexed(
                0..draw.index_count,
                draw.base_vertex,
                draw.first_instance..draw.first_instance + 1,
            );
        }
    }
}

/// Copies `bytes` to `buffer` before the frame is drawn.
pub(crate) fn write(
    belt: &mut StagingBelt,
    encoder: &mut wgpu::CommandEncoder,
    buffer: &wgpu::Buffer,
    at: u64,
    bytes: &[u8],
) {
    if let Some(size) = wgpu::BufferSize::new(bytes.len() as u64) {
        belt.write_buffer(encoder, buffer, at, size)
            .copy_from_slice(bytes);
    }
}

fn origin_buffer(device: &wgpu::Device, sections: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("section origins"),
        size: u64::from(sections) * ORIGIN_BYTES,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn indirect_buffer(device: &wgpu::Device, draws: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("terrain draws"),
        size: draws * DRAW_BYTES,
        usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    };
    let buffer = |ty, size| wgpu::BindingType::Buffer {
        ty,
        has_dynamic_offset: false,
        min_binding_size: wgpu::BufferSize::new(size),
    };
    let storage = wgpu::BufferBindingType::Storage { read_only: true };
    let texture = wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        view_dimension: wgpu::TextureViewDimension::D2Array,
        multisampled: false,
    };
    let sampler = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
    let tints = size_of::<[[f32; 4]; PALETTE]>() as u64;
    let (vertex, fragment) = (wgpu::ShaderStages::VERTEX, wgpu::ShaderStages::FRAGMENT);
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("terrain"),
        entries: &[
            entry(0, vertex, buffer(storage, size_of::<Quad>() as u64)),
            entry(1, vertex, buffer(storage, ORIGIN_BYTES)),
            entry(2, fragment, texture),
            entry(3, fragment, sampler),
            entry(4, fragment, buffer(wgpu::BufferBindingType::Uniform, tints)),
            entry(
                5,
                vertex,
                buffer(storage, size_of::<animation::Strip>() as u64),
            ),
        ],
    })
}

/// All shaders for quads.
fn shader(setup: &PassSetup<'_>) -> wgpu::ShaderModule {
    setup.shader(
        "terrain",
        &[
            &layout_wgsl(),
            TERRAIN_WGSL,
            &model_layout_wgsl(),
            MODEL_WGSL,
            MOVING_WGSL,
            ITEM_WGSL,
        ]
        .concat(),
    )
}

/// How a pipeline for quads differs from the others.
struct Kind {
    vertex: &'static str,
    fragment: &'static str,
    /// Whether the vertex shader leaves out what faces away, and not the GPU.
    double_sided: bool,
    blended: bool,
}

/// For the lists of draws, in their order.
fn pipelines(
    setup: &PassSetup<'_>,
    group_layout: &wgpu::BindGroupLayout,
) -> [wgpu::RenderPipeline; LISTS] {
    let shader = shader(setup);
    [
        ("vs_main", "fs_opaque", false),
        ("vs_main", "fs_cutout", false),
        ("vs_model", "fs_model", true),
    ]
    .map(|(vertex, fragment, double_sided)| {
        let kind = Kind {
            vertex,
            fragment,
            double_sided,
            blended: false,
        };
        pipeline(setup, group_layout, &shader, &kind)
    })
}

fn blended_pipeline(
    setup: &PassSetup<'_>,
    group_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let kind = Kind {
        vertex: "vs_model",
        fragment: "fs_blended",
        double_sided: true,
        blended: true,
    };
    pipeline(setup, group_layout, &shader(setup), &kind)
}

fn pipeline(
    setup: &PassSetup<'_>,
    group_layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    kind: &Kind,
) -> wgpu::RenderPipeline {
    let device = &setup.gpu.device;
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("terrain"),
        bind_group_layouts: &[Some(setup.frame_layout), Some(group_layout)],
        immediate_size: 0,
    });
    // Blended twice where they overlap, quads would leave lines. This much only closes the gaps
    // that rounding to a 256th of a pixel leaves.
    let constants: &[(&str, f64)] = if kind.blended {
        &[("OVERLAP", 0.00002)]
    } else {
        &[]
    };
    let compilation_options = wgpu::PipelineCompilationOptions {
        constants,
        ..Default::default()
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(kind.fragment),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(kind.vertex),
            compilation_options: compilation_options.clone(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: (!kind.double_sided).then_some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(depth_test(!kind.blended)),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(kind.fragment),
            compilation_options,
            targets: &[Some(wgpu::ColorTargetState {
                blend: kind.blended.then_some(wgpu::BlendState::ALPHA_BLENDING),
                ..setup.color_format.into()
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// [`outcrop_mesh::layout`] in WGSL, so that the shader cannot disagree with the mesher.
fn layout_wgsl() -> String {
    macro_rules! numbers {
        ($($name:ident)*) => {
            [$((stringify!($name), layout::$name)),*]
        };
    }
    let mut source = String::new();
    for (name, value) in numbers!(
        X_SHIFT Y_SHIFT Z_SHIFT WIDTH_SHIFT HEIGHT_SHIFT COORD_BITS FACE_SHIFT FACE_BITS
        TEXTURE_SHIFT TEXTURE_BITS AO_SHIFT AO_BITS TINT_SHIFT TINT_BITS FLIP_SHIFT
        LIGHT_BITS BLOCK_LIGHT_SHIFT SKY_LIGHT_SHIFT
    ) {
        source += &format!("const {name}: u32 = {value}u;\n");
    }
    let unit = |axis| match axis {
        Axis::X => [1, 0, 0],
        Axis::Y => [0, 1, 0],
        Axis::Z => [0, 0, 1],
    };
    for (name, vectors) in [
        ("AXIS_U", layout::AXES.map(|[u, _]| unit(u))),
        ("AXIS_V", layout::AXES.map(|[_, v]| unit(v))),
        ("TEXTURE_S", layout::TEXTURE_AXES.map(|[s, _]| s)),
        ("TEXTURE_T", layout::TEXTURE_AXES.map(|[_, t]| t)),
    ] {
        let vectors = vectors.map(|[x, y, z]| format!("vec3<f32>({x}.0, {y}.0, {z}.0)"));
        let vectors = vectors.join(", ");
        source += &format!("const {name} = array<vec3<f32>, 6>({vectors});\n");
    }
    let corners = layout::CORNERS.map(|[u, v]| format!("vec2<f32>({u}.0, {v}.0)"));
    let corners = corners.join(", ");
    source += &format!("const CORNERS = array<vec2<f32>, 4>({corners});\n");
    source
}

/// The same for [`model_layout`], and what fluids look like.
fn model_layout_wgsl() -> String {
    macro_rules! numbers {
        ($($name:ident)*) => {
            [$((stringify!($name), model_layout::$name)),*]
        };
    }
    let mut source = String::new();
    for (name, value) in numbers!(
        PLACE_BITS MODEL_AO_SHIFT MODEL_LIGHT_SHIFT MODEL_SIDE_SHIFT MODEL_TINT_SHIFT
        CUTOUT_SHIFT DOUBLE_SHIFT FLUID_SHIFT NO_SIDE
    ) {
        source += &format!("const {name}: u32 = {value}u;\n");
    }
    source += &format!("const UP: u32 = {}u;\n", Direction::Up as u32);
    let [r, g, b] = FLUID_DEEP.to_array();
    source += &format!("const FLUID_DENSITY: f32 = {FLUID_DENSITY:?};\n");
    source += &format!("const FLUID_DEEP = vec3<f32>({r:?}, {g:?}, {b:?});\n");
    source
}
