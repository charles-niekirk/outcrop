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

mod cull;
mod ranges;
mod store;
#[cfg(test)]
mod tests;
mod textures;

use std::{ops::Range, path::PathBuf};

use glam::DVec3;
use outcrop_content::Content;
use outcrop_mesh::{FaceLinks, Quad, SectionMesh, layout};
use outcrop_types::{Axis, BlockPos, Result, SectionPos};
use wgpu::util::{DeviceExt as _, DrawIndexedIndirectArgs, StagingBelt};

use crate::{Frustum, Pass, PassSetup, Prepare, Stage, depth_test};
use cull::Rest;
pub use cull::SectionGraph;
use store::{LAYERS, Store, Transfer};

const TERRAIN_WGSL: &str = include_str!("../shaders/terrain.wgsl");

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

/// sRGB by tint number: none, grass, foliage, water. Fixed until PR-301.
const TINTS: [[u8; 3]; 4] = [
    [0xFF, 0xFF, 0xFF],
    [0x8E, 0xB5, 0x57],
    [0x6C, 0x9C, 0x46],
    [0x4A, 0x7F, 0xC4],
];

/// Draws sections of blocks. Hand it meshes with [`Self::upload`] through
/// [`Renderer::pass_mut`](crate::Renderer::pass_mut); neither that nor [`Self::remove`] touches
/// the GPU, which happens in the next frames within [`Self::set_upload_budget`].
///
/// Translucent quads are drawn after all others, but only roughly from back to front: the
/// furthest section first within each buffer of quads, one buffer after the other, and in no
/// order within a section. As they write depth, a near one can hide one behind it. PR-205
/// replaces this.
#[derive(Debug)]
pub struct Terrain {
    store: Store,
    /// In the order of the layers.
    pipelines: [wgpu::RenderPipeline; LAYERS],
    group_layout: wgpu::BindGroupLayout,
    indices: wgpu::Buffer,
    origins: wgpu::Buffer,
    textures: wgpu::TextureView,
    sampler: wgpu::Sampler,
    tints: wgpu::Buffer,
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
    stats: TerrainStats,
}

/// A buffer of quads.
#[derive(Debug)]
struct Page {
    quads: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// What to draw from it in this frame, by layer.
    draws: [Vec<DrawIndexedIndirectArgs>; LAYERS],
    /// Where each list lies in `Terrain::indirect`, in bytes.
    offsets: [u64; LAYERS],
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
        let textures = textures::load(setup.gpu, content, packs)?;
        let device = &setup.gpu.device;
        let group_layout = group_layout(device);
        let indices: Vec<u16> = (0..DRAW_QUADS)
            .flat_map(|quad| layout::INDICES.map(|vertex| (quad * 4 + vertex) as u16))
            .collect();
        let tints = TINTS.map(|[r, g, b]| {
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
        self.store.remove(pos);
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
            pages,
            belt,
            upload_budget,
            stats,
            graph,
            ..
        } = self;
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
                ],
            })
        };
        store.transfer(*upload_budget, |transfer| {
            let Transfer {
                pos,
                slot,
                page,
                page_quads,
                first,
                quads,
                links,
            } = transfer;
            graph.set(pos, links);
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
                pages.push(Page {
                    group: group(&buffer, origins),
                    quads: buffer,
                    draws: Default::default(),
                    offsets: [0; LAYERS],
                });
            }
            let at = u64::from(slot) * ORIGIN_BYTES;
            if at >= origins.size() {
                let larger = origin_buffer(device, 2 * slot);
                encoder.copy_buffer_to_buffer(origins, 0, &larger, 0, origins.size());
                *origins = larger;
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
        })
    }

    /// Finds out what to draw in this frame, for each page and layer.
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
        let mut list = |entry: u64, layers: Range<usize>| {
            let index = entry as u32 as usize;
            let facing = cull::facing(eye, sections[index]);
            let placed = self.store.placed(index);
            let page = &mut self.pages[placed.page as usize];
            for layer in layers {
                let before = match layer {
                    0 => 0,
                    _ => placed.ends[layer - 1][cull::ORDER.len() - 1],
                };
                cull::runs(before, &placed.ends[layer], facing, |run| {
                    drawn_quads += u64::from(run.end - run.start);
                    for start in run.clone().step_by(DRAW_QUADS as usize) {
                        page.draws[layer].push(DrawIndexedIndirectArgs {
                            index_count: (run.end - start).min(DRAW_QUADS) * 6,
                            instance_count: 1,
                            first_index: 0,
                            // Fits: a page has far fewer than 2^29 quads.
                            base_vertex: ((placed.first + start) * 4) as i32,
                            first_instance: placed.slot,
                        });
                    }
                });
            }
        };
        // Near things first, to hide what is behind them, but blended ones on top of that. Both
        // hold within a page only, which costs time for the former and order for the latter.
        for &entry in &self.order {
            list(entry, 0..LAYERS - 1);
        }
        for &entry in self.order.iter().rev() {
            list(entry, LAYERS - 1..LAYERS);
        }

        let draws = self.pages.iter().flat_map(|page| &page.draws);
        self.stats = TerrainStats {
            sections: sections.len(),
            quads: self.store.quads(),
            waiting: self.store.waiting(),
            visible_sections: self.order.len(),
            culled_sections,
            culling: self.view,
            walked,
            resting: self.rest.found_little(),
            draws: draws.map(Vec::len).sum(),
            drawn_quads,
            ..self.stats
        };
    }

    /// Puts the arguments of all draws in a buffer for [`Self::submit`].
    fn write_draws(&mut self, ctx: &mut Prepare<'_>) {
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

    /// Records the draws of one layer from one page, whose bind group and pipeline are set.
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
fn write(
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
    let tints = size_of::<[[f32; 4]; TINTS.len()]>() as u64;
    let (vertex, fragment) = (wgpu::ShaderStages::VERTEX, wgpu::ShaderStages::FRAGMENT);
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("terrain"),
        entries: &[
            entry(0, vertex, buffer(storage, size_of::<Quad>() as u64)),
            entry(1, vertex, buffer(storage, ORIGIN_BYTES)),
            entry(2, fragment, texture),
            entry(3, fragment, sampler),
            entry(4, fragment, buffer(wgpu::BufferBindingType::Uniform, tints)),
        ],
    })
}

fn pipelines(
    setup: &PassSetup<'_>,
    group_layout: &wgpu::BindGroupLayout,
) -> [wgpu::RenderPipeline; LAYERS] {
    let device = &setup.gpu.device;
    let shader = setup.shader("terrain", &[&layout_wgsl(), TERRAIN_WGSL].concat());
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("terrain"),
        bind_group_layouts: &[Some(setup.frame_layout), Some(group_layout)],
        immediate_size: 0,
    });
    let opaque = wgpu::ColorTargetState::from(setup.color_format);
    let blended = wgpu::ColorTargetState {
        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
        ..opaque.clone()
    };
    // Where blended quads overlap, a line would show.
    let layers: [(_, _, &[(&str, f64)]); LAYERS] = [
        ("fs_opaque", opaque.clone(), &[]),
        ("fs_cutout", opaque, &[]),
        ("fs_translucent", blended, &[("OVERLAP", 0.0)]),
    ];
    layers.map(|(fragment, target, constants)| {
        let compilation_options = wgpu::PipelineCompilationOptions {
            constants,
            ..Default::default()
        };
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(fragment),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: compilation_options.clone(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            // Blended quads write depth too, until PR-205 sorts them: the sky, drawn later,
            // would otherwise cover water that has nothing behind it.
            depth_stencil: Some(depth_test(true)),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fragment),
                compilation_options,
                targets: &[Some(target)],
            }),
            multiview_mask: None,
            cache: None,
        })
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
