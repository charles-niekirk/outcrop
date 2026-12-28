//! Draws all that is blended, over everything solid: water, glass and ice, and what an eye in a
//! fluid sees where nothing else is.
//!
//! Sections go from the furthest to the nearest, and the faces of each in the order that
//! `sort.rs` finds, so that depth need not be written. The quads lie in the buffers of
//! [`Terrain`](crate::Terrain), which also says what is in view. Here are the index buffer, with
//! a place for each section, and the bounds of the faces for sorting.

mod sort;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use outcrop_mesh::{ModelQuad, layout};
use outcrop_types::SectionPos;
use wgpu::util::{DrawIndexedIndirectArgs, StagingBelt};

use crate::{Pass, PassSetup, Prepare, Stage, depth_test, terrain::Ranges, terrain::write};
use sort::{Bounds, Scratch, Valid};

const VEIL_WGSL: &str = include_str!("../shaders/translucent.wgsl");

/// The most sorting in a frame, in the units of [`sort::sort`]: some 0.2 ms. The rest waits with
/// the order it has. One section goes in any case.
const SORT_BUDGET: usize = 80_000;
/// Indices of a face, and their bytes.
const INDICES: u32 = layout::INDICES.len() as u32;
const FACE_BYTES: u64 = INDICES as u64 * size_of::<u32>() as u64;
/// Faces there is room for at first.
const FACES: u32 = 1 << 14;
const DRAWS: u64 = 256;
const DRAW_BYTES: u64 = size_of::<DrawIndexedIndirectArgs>() as u64;
const STAGING_BYTES: u64 = 1 << 18;

/// What [`Terrain`](crate::Terrain) tells the pass.
#[derive(Debug)]
pub(crate) struct Shared {
    /// By place in the buffer of origins.
    sections: Vec<Section>,
    /// Which places in the index buffer are taken, in faces.
    places: Ranges,
    /// Of the frame, nearest first.
    visible: Vec<Visible>,
    /// The bind groups of the buffers of quads.
    pub pages: Vec<wgpu::BindGroup>,
    pub multi_draw: bool,
}

/// The blended faces of a section.
#[derive(Debug, Default)]
struct Section {
    faces: Vec<Bounds>,
    /// Where its indices lie, in faces.
    place: u32,
    /// Whether it has indices yet.
    written: bool,
    /// How long they are in the right order. None were ever, without this.
    valid: Option<Valid>,
    /// In which frame they were sorted, and how much work it was. 0 if never.
    sorted: u64,
    work: usize,
}

/// A section to draw.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Visible {
    pub pos: SectionPos,
    pub slot: u32,
    pub page: u32,
    /// Its first blended face in the page, in [`ModelQuad`]s.
    pub first: u32,
}

impl Shared {
    /// Replaces the blended faces of a section.
    pub fn set(&mut self, slot: u32, quads: &[ModelQuad]) {
        let slot = slot as usize;
        if slot >= self.sections.len() {
            if quads.is_empty() {
                return;
            }
            self.sections.resize_with(slot + 1, Section::default);
        }
        let section = &mut self.sections[slot];
        let (old, new) = (section.faces.len() as u32, quads.len() as u32);
        section.faces.clear();
        section.faces.extend(quads.iter().map(ModelQuad::bounds));
        section.written = false;
        (section.sorted, section.work) = (0, 0);
        section.valid = sort::is_flat(&section.faces).then_some(Valid::ALWAYS);
        if old != new {
            // Copies and draws go to the GPU in order, so a place may be used again at once.
            self.places.free(section.place, old);
            section.place = 0;
            if new > 0 {
                section.place = self.places.allocate_or_grow(new);
            }
        }
    }

    pub fn clear_visible(&mut self) {
        self.visible.clear();
    }

    pub fn push_visible(&mut self, visible: Visible) {
        self.visible.push(visible);
    }
}

pub(crate) fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    // Whoever panicked with it left at worst a wrong order.
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Draws water, glass and all else that is blended. Made by
/// [`Terrain::translucent`](crate::Terrain::translucent), and to be added to the same renderer.
#[derive(Debug)]
pub struct Translucent {
    shared: Arc<Mutex<Shared>>,
    faces: wgpu::RenderPipeline,
    veil: wgpu::RenderPipeline,
    indices: wgpu::Buffer,
    indirect: wgpu::Buffer,
    belt: StagingBelt,
    /// Furthest first.
    draws: Vec<DrawIndexedIndirectArgs>,
    /// The draws in a row that use the same page: that, and where they end.
    runs: Vec<(u32, usize)>,
    in_fluid: bool,
    sorter: Sorter,
}

#[derive(Debug, Default)]
struct Sorter {
    scratch: Scratch,
    order: Vec<u32>,
    words: Vec<u32>,
    frame: u64,
    /// Sections in view that need a new order: when they had the last one, and their place in the
    /// list of those in view.
    waiting: Vec<(u64, usize)>,
    stats: TranslucentStats,
}

/// Of the last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TranslucentStats {
    pub sections: usize,
    pub faces: usize,
    /// Sections whose faces were sorted in this frame.
    pub sorted: usize,
    /// Sections that wait for that with an order that may be wrong in places.
    pub waiting: usize,
}

impl Shared {
    pub fn new(multi_draw: bool) -> Self {
        Self {
            sections: Vec::new(),
            places: Ranges::new(FACES),
            visible: Vec::new(),
            pages: Vec::new(),
            multi_draw,
        }
    }
}

impl Translucent {
    /// `faces` draws quads with the bind groups in `shared`.
    pub(crate) fn new(
        setup: &PassSetup<'_>,
        shared: Arc<Mutex<Shared>>,
        faces: wgpu::RenderPipeline,
    ) -> Self {
        let device = &setup.gpu.device;
        Self {
            shared,
            faces,
            veil: veil_pipeline(setup),
            indices: index_buffer(device, FACES),
            indirect: indirect_buffer(device, DRAWS),
            belt: StagingBelt::new(device.clone(), STAGING_BYTES),
            draws: Vec::new(),
            runs: Vec::new(),
            in_fluid: false,
            sorter: Sorter::default(),
        }
    }

    pub fn stats(&self) -> TranslucentStats {
        self.sorter.stats
    }

    /// Lists the draws of the frame, the furthest first.
    fn list(&mut self, shared: &Shared) {
        self.draws.clear();
        self.runs.clear();
        for visible in shared.visible.iter().rev() {
            let section = &shared.sections[visible.slot as usize];
            self.draws.push(DrawIndexedIndirectArgs {
                index_count: section.faces.len() as u32 * INDICES,
                instance_count: 1,
                first_index: section.place * INDICES,
                // Fits: a page has far fewer than 2^29 quads.
                base_vertex: (visible.first * 4) as i32,
                first_instance: visible.slot,
            });
            match self.runs.last_mut() {
                Some((page, end)) if *page == visible.page => *end = self.draws.len(),
                _ => self.runs.push((visible.page, self.draws.len())),
            }
        }
    }
}

impl Sorter {
    /// Finds an order for the sections in view that need one, as far as the budget allows, and
    /// hands it to `write` with the place it belongs in.
    fn run(&mut self, shared: &mut Shared, eye: glam::DVec3, mut write: impl FnMut(u32, &[u32])) {
        self.frame += 1;
        self.waiting.clear();
        for (i, visible) in shared.visible.iter().enumerate() {
            let section = &mut shared.sections[visible.slot as usize];
            self.stats.faces += section.faces.len();
            if !section
                .valid
                .is_some_and(|v| v.holds(from_section(eye, visible)))
            {
                self.waiting.push((section.sorted, i));
            } else if !section.written {
                self.order.clear();
                self.order.extend(0..section.faces.len() as u32);
                write(section.place, indices(&self.order, &mut self.words));
                section.written = true;
            }
        }

        // Whoever has waited the longest goes first, or some that need it in every frame would
        // never leave any time for the others. Of those the nearest.
        self.waiting.sort_unstable();
        let mut budget = SORT_BUDGET;
        for &(_, i) in &self.waiting {
            let visible = &shared.visible[i];
            let section = &mut shared.sections[visible.slot as usize];
            if self.stats.sorted == 0 || section.work.max(section.faces.len()) <= budget {
                let eye = from_section(eye, visible);
                let (scratch, order) = (&mut self.scratch, &mut self.order);
                let (valid, work) = sort::sort(&section.faces, eye, scratch, order);
                section.valid = Some(valid);
                (section.sorted, section.work) = (self.frame, work);
                budget = budget.saturating_sub(work);
                self.stats.sorted += 1;
            } else {
                self.stats.waiting += 1;
                if section.written {
                    continue;
                }
                self.order.clear();
                self.order.extend(0..section.faces.len() as u32);
            }
            section.written = true;
            write(section.place, indices(&self.order, &mut self.words));
        }
    }
}

/// The eye in the units of [`Bounds`].
fn from_section(eye: glam::DVec3, visible: &Visible) -> [f64; 3] {
    ((eye - visible.pos.origin().min_corner()) * 16.0).to_array()
}

/// The indices of the corners of faces.
fn indices<'a>(faces: &[u32], words: &'a mut Vec<u32>) -> &'a [u32] {
    words.clear();
    let corners = |&face: &u32| layout::INDICES.map(|corner| 4 * face + corner);
    words.extend(faces.iter().flat_map(corners));
    words
}

impl Pass for Translucent {
    fn name(&self) -> &'static str {
        "translucent"
    }

    fn stage(&self) -> Stage {
        Stage::Translucent
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        let shared = Arc::clone(&self.shared);
        let shared = &mut *lock(&shared);
        self.in_fluid = ctx.frame.fluid.is_some();
        self.sorter.stats = TranslucentStats {
            sections: shared.visible.len(),
            ..Default::default()
        };
        if shared.visible.is_empty() {
            self.draws.clear();
            self.runs.clear();
            return;
        }

        let device = &ctx.gpu.device;
        let encoder = &mut *ctx.encoder;
        if u64::from(shared.places.len()) * FACE_BYTES > self.indices.size() {
            let larger = index_buffer(device, shared.places.len());
            encoder.copy_buffer_to_buffer(&self.indices, 0, &larger, 0, self.indices.size());
            self.indices = larger;
        }
        let (belt, indices) = (&mut self.belt, &self.indices);
        self.sorter
            .run(shared, ctx.frame.camera.position, |place, words| {
                let at = u64::from(place) * FACE_BYTES;
                write(belt, encoder, indices, at, bytemuck::cast_slice(words));
            });
        self.list(shared);
        if shared.multi_draw {
            let draws = self.draws.len() as u64;
            if draws * DRAW_BYTES > self.indirect.size() {
                self.indirect = indirect_buffer(device, draws.next_power_of_two());
            }
            let bytes = bytemuck::cast_slice(&self.draws);
            write(&mut self.belt, encoder, &self.indirect, 0, bytes);
        }
        self.belt.finish_and_recall_on_submit(encoder);
    }

    fn visible(&self) -> bool {
        self.in_fluid || !self.draws.is_empty()
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        if self.in_fluid {
            render_pass.set_pipeline(&self.veil);
            render_pass.draw(0..3, 0..1);
        }
        if self.draws.is_empty() {
            return;
        }
        let shared = lock(&self.shared);
        render_pass.set_pipeline(&self.faces);
        render_pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        let mut from = 0;
        for &(page, end) in &self.runs {
            render_pass.set_bind_group(1, &shared.pages[page as usize], &[]);
            if shared.multi_draw {
                let (at, count) = (from as u64 * DRAW_BYTES, (end - from) as u32);
                render_pass.multi_draw_indexed_indirect(&self.indirect, at, count);
            } else {
                for draw in &self.draws[from..end] {
                    render_pass.draw_indexed(
                        draw.first_index..draw.first_index + draw.index_count,
                        draw.base_vertex,
                        draw.first_instance..draw.first_instance + 1,
                    );
                }
            }
            from = end;
        }
    }
}

fn index_buffer(device: &wgpu::Device, faces: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("translucent indices"),
        size: u64::from(faces) * FACE_BYTES,
        usage: wgpu::BufferUsages::INDEX
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn indirect_buffer(device: &wgpu::Device, draws: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("translucent draws"),
        size: draws * DRAW_BYTES,
        usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Fog over the background, for an eye in a fluid.
fn veil_pipeline(setup: &PassSetup<'_>) -> wgpu::RenderPipeline {
    let device = &setup.gpu.device;
    let shader = setup.shader("veil", VEIL_WGSL);
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("veil"),
        bind_group_layouts: &[Some(setup.frame_layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("veil"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_veil"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            // Only where nothing was drawn: it lies at depth 0.
            depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
            ..depth_test(false)
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_veil"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                ..setup.color_format.into()
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use outcrop_mesh::{ModelCorner, ModelFields};

    use super::*;

    /// A flat piece at a height, in sixteenths.
    fn piece(y: u16) -> ModelQuad {
        let corner = |x, z| ModelCorner {
            at: [x, y, z],
            uv: [0; 2],
            ao: 3,
            light: Default::default(),
        };
        ModelQuad::new(&ModelFields {
            corners: [corner(0, 0), corner(0, 16), corner(16, 16), corner(16, 0)],
            texture: outcrop_content::TextureId(0),
            tint: 0,
            side: None,
            cutout: false,
            double_sided: true,
            fluid: false,
        })
    }

    #[test]
    fn places_are_kept_given_back_and_never_shared() {
        let mut shared = Shared::new(false);
        let many: Vec<_> = (0..5000).map(|i| piece(i % 512)).collect();
        shared.set(9, &[]);
        assert!(shared.sections.is_empty());
        for (slot, count) in [
            (3, 5000),
            (0, 4000),
            (1, 5000),
            (7, 3000),
            (0, 10),
            (3, 0),
            (4, 4999),
        ] {
            shared.set(slot, &many[..count]);
            let mut taken: Vec<_> = (shared.sections.iter())
                .filter(|s| !s.faces.is_empty())
                .map(|s| s.place..s.place + s.faces.len() as u32)
                .collect();
            taken.sort_by_key(|range| range.start);
            assert!(taken.windows(2).all(|w| w[0].end <= w[1].start));
            assert!(taken.iter().all(|range| range.end <= shared.places.len()));
        }
        // More than there was room for at first.
        assert!(shared.places.len() > FACES);
        // The same number of faces stays where it is, but needs new indices.
        let place = shared.sections[4].place;
        shared.sections[4].written = true;
        shared.set(4, &many[1..5000]);
        assert_eq!(shared.sections[4].place, place);
        assert!(!shared.sections[4].written);
    }

    /// Panes in three directions, a block apart, which have to be sorted again wherever the eye
    /// goes.
    fn lattice(size: u16) -> Section {
        let cell = |i: u16| [i % size, i / size % size, i / size / size].map(|c| 16 * c);
        let faces = (0..size.pow(3)).flat_map(|i| {
            let low = cell(i);
            (0..3).map(move |axis| {
                let mut high = low.map(|c| c + 16);
                high[axis] = low[axis];
                [low, high]
            })
        });
        Section {
            faces: faces.collect(),
            ..Section::default()
        }
    }

    /// One takes more than the budget of a frame, and more others need sorting than fit in it.
    #[test]
    fn no_section_waits_for_ever() {
        let mut shared = Shared::new(false);
        for (slot, size) in [18, 7, 7, 7, 14, 7, 7, 7, 7, 7].into_iter().enumerate() {
            shared.sections.push(lattice(size));
            shared.push_visible(Visible {
                pos: SectionPos::new(slot as i32, 0, 0),
                slot: slot as u32,
                page: 0,
                first: 0,
            });
        }
        let mut sorter = Sorter::default();
        let mut waited = [0; 10];
        for frame in 0..60 {
            sorter.stats = TranslucentStats::default();
            // Flies through all of them.
            let eye = glam::DVec3::new(
                -3.0 + 1.1 * f64::from(frame),
                5.5,
                0.5 + 0.3 * f64::from(frame),
            );
            // All need it: some because their planes are crossed, the rest are made to.
            shared
                .sections
                .iter_mut()
                .for_each(|section| section.valid = None);
            sorter.run(&mut shared, eye, |_, _| {});
            assert!(sorter.stats.sorted > 0);
            for (section, waited) in shared.sections.iter().zip(&mut waited) {
                *waited = if section.sorted == sorter.frame {
                    0
                } else {
                    *waited + 1
                };
                assert!(*waited <= 10, "frame {frame}: {waited}");
            }
        }
    }
}
