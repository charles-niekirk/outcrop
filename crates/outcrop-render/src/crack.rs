//! Cracks on blocks that are being dug.
//!
//! They lie on the faces that the block is drawn with, whatever its shape, and show only where
//! those have pixels, so that they are right on slabs, stairs, plants and leaves alike.

use std::{collections::hash_map::Entry, path::PathBuf, sync::Arc};

use bytemuck::{Pod, Zeroable};
use outcrop_content::{BlockRegistry, Content, RenderLayer, TextureId};
use outcrop_mesh::mesh_block;
use outcrop_types::{BlockPos, BlockState, Result};
use rustc_hash::FxHashMap;

use crate::{
    Pass, PassSetup, Prepare, Stage, depth_test,
    terrain::{load_sprites, outline_of},
};

const CRACK_WGSL: &str = include_str!("shaders/crack.wgsl");

/// The pictures of the stages, from the first crack to nearly gone.
const STAGES: [&str; 10] = [
    "crack/stage_0",
    "crack/stage_1",
    "crack/stage_2",
    "crack/stage_3",
    "crack/stage_4",
    "crack/stage_5",
    "crack/stage_6",
    "crack/stage_7",
    "crack/stage_8",
    "crack/stage_9",
];

/// No more blocks than these show cracks at once.
const MOST_CRACKS: usize = 64;

/// A block that is being dug.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crack {
    pub pos: BlockPos,
    /// What is there, for its shape.
    pub state: BlockState,
    /// From 0 to 9.
    pub stage: u8,
}

/// Which pixels of a face there are, a bit for each, two rows of 16 in a word.
type Mask = [u32; 8];

/// `Face` in `shaders/crack.wgsl`. The layouts are compared in a test.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct Face {
    block: [i32; 3],
    stage: u32,
    /// In blocks, from the lowest corner of the block. The fourth number is not used.
    corners: [[f32; 4]; 4],
    /// Of the texture that the face shows there.
    pixels: [[f32; 2]; 4],
    mask: Mask,
}

/// The faces of a block of one state, without where it is.
fn faces_of(
    blocks: &BlockRegistry,
    masks: &FxHashMap<TextureId, Mask>,
    state: BlockState,
) -> Vec<Face> {
    let cutout = blocks.props(state).render == RenderLayer::Cutout;
    let mut faces = Vec::new();
    for quad in mesh_block(blocks, state) {
        let quad = quad.fields();
        let mask = masks.get(&quad.texture).filter(|_| cutout && quad.cutout);
        let mut face = Face {
            corners: quad.corners.map(|corner| {
                let [x, y, z] = corner.at.map(|at| f32::from(at) / 16.0);
                [x, y, z, 0.0]
            }),
            pixels: quad.corners.map(|corner| corner.uv.map(f32::from)),
            mask: mask.copied().unwrap_or([u32::MAX; 8]),
            ..Face::zeroed()
        };
        faces.push(face);
        // Only one side of a face is drawn, so what is seen from both is there twice.
        if quad.double_sided {
            face.corners.reverse();
            face.pixels.reverse();
            faces.push(face);
        }
    }
    faces
}

/// The masks of all textures that a block with holes shows. Reads their files.
fn masks(content: &Content, packs: &[PathBuf]) -> Result<FxHashMap<TextureId, Mask>> {
    let blocks = &content.blocks;
    let mut masks = FxHashMap::default();
    for state in (0..blocks.len()).map(|i| BlockState(i as u16)) {
        let props = blocks.props(state);
        if props.render != RenderLayer::Cutout {
            continue;
        }
        for texture in props.textures {
            if let Entry::Vacant(mask) = masks.entry(texture) {
                let rows = outline_of(content, texture, packs)?;
                let pair = |i: usize| u32::from(rows[2 * i]) | u32::from(rows[2 * i + 1]) << 16;
                mask.insert(std::array::from_fn(pair));
            }
        }
    }
    Ok(masks)
}

/// Draws [`Crack`]s. Shows none until told to.
#[derive(Debug)]
pub struct Cracks {
    content: Arc<Content>,
    masks: FxHashMap<TextureId, Mask>,
    /// By state, made when it is first asked for.
    shapes: FxHashMap<BlockState, Vec<Face>>,
    shown: Vec<Crack>,
    /// What `show` was last given.
    next: Vec<Crack>,
    faces: Vec<Face>,
    /// Whether `faces` are not in the buffer yet.
    changed: bool,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    stages: wgpu::TextureView,
    /// None until there is something to draw.
    buffer: Option<(wgpu::Buffer, wgpu::BindGroup)>,
}

impl Cracks {
    /// # Errors
    /// If a picture of a crack or of a block with holes is missing or damaged.
    pub fn new(setup: &PassSetup<'_>, content: Arc<Content>, packs: &[PathBuf]) -> Result<Self> {
        let (stages, ..) = load_sprites(setup.gpu, &STAGES, packs)?;
        let masks = masks(&content, packs)?;
        let device = &setup.gpu.device;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cracks"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<Face>() as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let shader = setup.shader("cracks", CRACK_WGSL);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cracks"),
            bind_group_layouts: &[Some(setup.frame_layout), Some(&layout)],
            immediate_size: 0,
        });
        // Twice the product of the two, so that half grey leaves what is there as it is. Darker
        // darkens it and lighter lightens it, by as much in the dark as by day.
        let multiply = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Dst,
            dst_factor: wgpu::BlendFactor::Src,
            operation: wgpu::BlendOperation::Add,
        };
        let keep = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cracks"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_crack"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(depth_test(false)),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_crack"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: setup.color_format,
                    blend: Some(wgpu::BlendState {
                        color: multiply,
                        alpha: keep,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Ok(Self {
            content,
            masks,
            shapes: FxHashMap::default(),
            shown: Vec::new(),
            next: Vec::new(),
            faces: Vec::new(),
            changed: false,
            pipeline,
            layout,
            stages,
            buffer: None,
        })
    }

    /// Shows these from the next frame on, and no others. Costs next to nothing while they stay
    /// the same.
    pub fn show(&mut self, cracks: impl IntoIterator<Item = Crack>) {
        self.next.clear();
        self.next.extend(cracks.into_iter().take(MOST_CRACKS));
        if self.next == self.shown {
            return;
        }
        std::mem::swap(&mut self.next, &mut self.shown);
        self.faces.clear();
        for crack in &self.shown {
            let shape = (self.shapes.entry(crack.state))
                .or_insert_with(|| faces_of(&self.content.blocks, &self.masks, crack.state));
            self.faces.extend(shape.iter().map(|face| Face {
                block: [crack.pos.x, crack.pos.y, crack.pos.z],
                stage: u32::from(crack.stage).min(STAGES.len() as u32 - 1),
                ..*face
            }));
        }
        self.changed = true;
    }
}

impl Pass for Cracks {
    fn name(&self) -> &'static str {
        "cracks"
    }

    fn stage(&self) -> Stage {
        Stage::Translucent
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        if !self.changed || self.faces.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&self.faces);
        let fits = |(buffer, _): &(wgpu::Buffer, _)| buffer.size() >= bytes.len() as u64;
        let (buffer, group) = match self.buffer.take().filter(fits) {
            Some(found) => found,
            None => {
                let device = &ctx.gpu.device;
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("cracks"),
                    size: (bytes.len() as u64).next_power_of_two(),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("cracks"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&self.stages),
                        },
                    ],
                });
                (buffer, group)
            }
        };
        ctx.gpu.queue.write_buffer(&buffer, 0, bytes);
        self.buffer = Some((buffer, group));
        self.changed = false;
    }

    fn visible(&self) -> bool {
        !self.faces.is_empty()
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        if let Some((_, group)) = &self.buffer {
            render_pass.set_pipeline(&self.pipeline);
            render_pass.set_bind_group(1, group, &[]);
            // Fits: a few faces for each of at most `MOST_CRACKS`.
            render_pass.draw(0..6, 0..self.faces.len() as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FRAME_WGSL, layout};

    #[test]
    fn crack_layout_matches_the_shader() {
        let source = [FRAME_WGSL, CRACK_WGSL].concat();
        let rust = layout::rust!(Face: block, stage, corners, pixels, mask);
        assert_eq!(layout::wgsl(&source, "Face"), rust);
    }

    #[test]
    fn cracks_lie_on_the_faces_that_a_block_is_drawn_with() {
        let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let packs = [pack];
        let content = Content::load(&packs).unwrap();
        let masks = masks(&content, &packs).unwrap();
        let faces = |name| {
            let state = content.blocks.state(name).unwrap();
            faces_of(&content.blocks, &masks, state)
        };
        let is_whole = |face: &Face| face.mask == [u32::MAX; 8];

        assert_eq!(faces("stone").len(), 6);
        assert!(faces("stone").iter().all(is_whole));
        let slab = faces("cobble_slab[half=bottom]");
        let heights = slab.iter().flat_map(|face| face.corners.map(|c| c[1]));
        assert_eq!(heights.fold(0.0, f32::max), 0.5);
        assert!(faces("cobble_stairs[facing=north]").len() > 6);
        // Two planes, each seen from both sides, and only where the plant is.
        let plant = faces("berry_bush");
        assert_eq!(plant.len(), 4);
        assert!(plant.iter().all(|face| !is_whole(face)));
        assert!(faces("leaves").iter().all(|face| !is_whole(face)));
    }
}
