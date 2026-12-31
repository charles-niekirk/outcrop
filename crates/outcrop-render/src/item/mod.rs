//! Items: on the ground, and as icons for the interface.
//!
//! What each item looks like is made once, in `mesh.rs`. [`Items`] draws those that lie about, and
//! makes the sheet of [`Icons`] whenever the interface has another scale.

mod mesh;

use std::path::PathBuf;

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Vec2};
use outcrop_content::Content;
use outcrop_types::{BlockPos, ItemId, Result};
use outcrop_ui::Icon;
use wgpu::util::DeviceExt as _;

use crate::moving::Resources;
use crate::{Pass, PassSetup, Prepare, Stage};
use mesh::{Look, Looks};

/// Pixels of an icon along each side at scale 1, as many as a slot has room for.
pub const ICON_SIZE: u32 = 16;
/// Icons in a row of the sheet.
const PER_ROW: u32 = 16;
/// For the slanted edges of blocks.
const SAMPLES: u32 = 4;

/// How large they lie on the ground, in 64ths of a block.
const BLOCK: u32 = 18;
const FLAT: u32 = 30;
/// Beyond this many blocks they are not drawn.
const FAR: f64 = 64.0;
/// Items there is room for at first.
const ROOM: usize = 64;

/// An item on the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LyingItem {
    pub item: ItemId,
    /// Many lie on top of each other, though not as many as there are.
    pub count: u8,
    /// The middle of its underside.
    pub position: DVec3,
    /// How far it has turned around itself, in radians.
    pub turn: f32,
    /// Sky light and block light around it, 0 to 15.
    pub light: (u8, u8),
}

/// Where the icons of all items lie on the sheet that was made last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Icons {
    count: u32,
    /// Pixels along the side of each.
    size: u32,
}

impl Icons {
    /// `None` for what is no item, and while there is no sheet.
    pub fn get(&self, item: ItemId) -> Option<Icon> {
        let index = u32::from(item.0);
        let [x, y] = [index % PER_ROW, index / PER_ROW].map(|at| at * self.size);
        // Fits: a sheet has no more than 2^16 pixels on a side, see `Items::icons`.
        (index < self.count && self.size > 0).then_some(Icon {
            x: x as u16,
            y: y as u16,
            w: self.size as u16,
            h: self.size as u16,
        })
    }
}

/// Draws [`LyingItem`]s with the light of the terrain, and icons. Made by
/// [`Terrain::items`](crate::Terrain::items).
#[derive(Debug)]
pub struct Items {
    looks: Vec<Look>,
    quads: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    /// With the textures of blocks, and with those of items.
    resources: [Resources; 2],
    solid: wgpu::RenderPipeline,
    blended: wgpu::RenderPipeline,
    icon: wgpu::RenderPipeline,
    shown: Vec<LyingItem>,
    placed: Vec<Placed>,
    draws: Vec<Draw>,
    /// None until there is something to draw.
    buffers: Option<Buffers>,
}

/// Instances that look the same.
#[derive(Clone, Copy, Debug)]
struct Draw {
    item: ItemId,
    first: u32,
    end: u32,
}

#[derive(Debug)]
struct Buffers {
    placed: wgpu::Buffer,
    groups: [wgpu::BindGroup; 2],
}

/// The two vectors of an instance that `shaders/item.wgsl` reads from `origins`.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct Placed {
    /// The block it is in, then its light and size. Of an icon: its cell, and whether it is flat.
    origin: [i32; 4],
    /// From the corner of that block, then the turn. Of an icon: the size of the sheet, then how
    /// it fits into its cell, see [`mesh::Fit`].
    place: [u32; 4],
}

/// What the terrain has made for this.
#[derive(Debug)]
pub(crate) struct Parts {
    pub shader: wgpu::ShaderModule,
    pub layout: wgpu::BindGroupLayout,
    /// With the textures of blocks.
    pub resources: Resources,
}

impl Items {
    pub(crate) fn new(
        setup: &PassSetup<'_>,
        parts: Parts,
        content: &Content,
        packs: &[PathBuf],
    ) -> Result<Self> {
        let Looks {
            looks,
            mut quads,
            textures,
            strips,
        } = Looks::new(setup.gpu, content, packs)?;
        if quads.is_empty() {
            quads.push(Zeroable::zeroed());
        }
        let device = &setup.gpu.device;
        let buffer = |label, contents| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let Parts {
            shader,
            layout,
            resources: blocks,
        } = parts;
        let own = Resources {
            textures,
            sampler: blocks.sampler.clone(),
            tints: blocks.tints.clone(),
            strips: buffer("item texture strips", bytemuck::cast_slice(&strips)),
        };
        Ok(Self {
            looks,
            quads: buffer("item quads", bytemuck::cast_slice(&quads)),
            solid: pipeline(setup, &layout, &shader, Kind::Solid),
            blended: pipeline(setup, &layout, &shader, Kind::Blended),
            icon: pipeline(setup, &layout, &shader, Kind::Icon),
            layout,
            resources: [blocks, own],
            shown: Vec::new(),
            placed: Vec::new(),
            draws: Vec::new(),
            buffers: None,
        })
    }

    /// Shows these from the next frame on, and no others.
    pub fn show(&mut self, items: impl IntoIterator<Item = LyingItem>) {
        self.shown.clear();
        self.shown.extend(items);
        let looks = &self.looks;
        self.shown.retain(|shown| {
            (looks.get(shown.item.index())).is_some_and(|look| !look.quads.is_empty())
        });
        // Those that let something through come last, over the others.
        (self.shown)
            .sort_unstable_by_key(|shown| (looks[shown.item.index()].blended, shown.item.0));
    }

    /// Draws the icons of all items for an interface of this scale, for
    /// [`UiPass::set_icons`](crate::UiPass::set_icons). Not for every frame.
    pub fn icons(&self, gpu: &crate::Gpu, scale: u32) -> (wgpu::TextureView, Icons) {
        let count = self.looks.len() as u32;
        let rows = count.div_ceil(PER_ROW).max(1);
        let most = gpu.device.limits().max_texture_dimension_2d.min(1 << 15);
        let size = (ICON_SIZE * scale.max(1))
            .min(most / rows.max(PER_ROW))
            .max(1);
        let sheet = wgpu::Extent3d {
            width: PER_ROW * size,
            height: rows * size,
            depth_or_array_layers: 1,
        };
        let device = &gpu.device;
        let view = |label, sample_count, format, usage| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: sheet,
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            });
            texture.create_view(&Default::default())
        };
        let target = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let samples = view("icon samples", SAMPLES, ICON_FORMAT, target);
        let depth = view("icon depth", SAMPLES, crate::DEPTH_FORMAT, target);
        let read = target | wgpu::TextureUsages::TEXTURE_BINDING;
        let icons = view("icons", 1, ICON_FORMAT, read);

        let placed: Vec<Placed> = (self.looks.iter().zip(0..))
            .map(|(look, i): (_, u32)| Placed {
                origin: [
                    i % PER_ROW * size,
                    i / PER_ROW * size,
                    size,
                    look.flat.into(),
                ]
                .map(|value| value as i32),
                place: [
                    sheet.width,
                    sheet.height,
                    look.fit.zoom.to_bits(),
                    look.fit.rise.to_bits(),
                ],
            })
            .collect();
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("icons"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &samples,
                    depth_slice: None,
                    resolve_target: Some(&icons),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if !placed.is_empty() {
                let buffers = self.buffers(device, placed.len());
                let bytes = bytemuck::cast_slice(&placed);
                gpu.queue.write_buffer(&buffers.placed, 0, bytes);
                pass.set_pipeline(&self.icon);
                for (look, i) in self.looks.iter().zip(0..) {
                    let group = &buffers.groups[usize::from(look.own_texture)];
                    pass.set_bind_group(1, group, &[]);
                    pass.draw(look.quads.start * 6..look.quads.end * 6, i..i + 1);
                }
            }
        }
        gpu.queue.submit([encoder.finish()]);
        (icons, Icons { count, size })
    }

    fn buffers(&self, device: &wgpu::Device, room: usize) -> Buffers {
        let placed = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("items"),
            size: (room * size_of::<Placed>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let groups = [0, 1].map(|i| {
            let resources = &self.resources[i];
            resources.group(device, "items", &self.layout, &self.quads, &placed)
        });
        Buffers { placed, groups }
    }

    /// Fills [`Self::placed`] and [`Self::draws`] with what can be seen.
    fn place(&mut self, ctx: &Prepare<'_>) {
        self.placed.clear();
        self.draws.clear();
        let eye = ctx.frame.camera.position;
        for shown in &self.shown {
            let reach = DVec3::new(0.5, 1.0, 0.5);
            let (min, max) = (shown.position - reach, shown.position + reach);
            if shown.position.distance(eye) > FAR || !ctx.frustum.sees_box(min, max) {
                continue;
            }
            let look = &self.looks[shown.item.index()];
            let size = if look.flat {
                FLAT
            } else {
                ((BLOCK as f32 * look.fit.zoom) as u32).min(FLAT)
            };
            let (sky, lamp) = shown.light;
            let light = i32::from(sky.min(15)) | i32::from(lamp.min(15)) << 4 | (size as i32) << 8;
            let first = self.placed.len() as u32;
            for i in 0..copies(shown.count) {
                // Next to each other as seen from the item, a little higher each.
                let aside = Vec2::from_angle(-shown.turn).rotate(Vec2::new(0.09, 0.11)) * i as f32;
                let up = f64::from(i) * 0.04;
                let position = shown.position + DVec3::new(aside.x.into(), up, aside.y.into());
                let origin = BlockPos::containing(position);
                let [x, y, z] = (position - origin.min_corner()).as_vec3().to_array();
                self.placed.push(Placed {
                    origin: [origin.x, origin.y, origin.z, light],
                    place: [x, y, z, shown.turn].map(f32::to_bits),
                });
            }
            let end = self.placed.len() as u32;
            match self.draws.last_mut().filter(|draw| draw.item == shown.item) {
                Some(draw) => draw.end = end,
                None => self.draws.push(Draw {
                    item: shown.item,
                    first,
                    end,
                }),
            }
        }
    }
}

/// How many are drawn for a stack.
fn copies(count: u8) -> u32 {
    match count {
        0..=1 => 1,
        2..=16 => 2,
        _ => 3,
    }
}

/// Of the sheet of icons.
const ICON_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Solid,
    Blended,
    Icon,
}

fn pipeline(
    setup: &PassSetup<'_>,
    group_layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    kind: Kind,
) -> wgpu::RenderPipeline {
    let device = &setup.gpu.device;
    let is_icon = kind == Kind::Icon;
    let (vertex, fragment) = if is_icon {
        ("vs_icon", "fs_icon")
    } else {
        ("vs_item", "fs_item")
    };
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("items"),
        // Icons know no frame.
        bind_group_layouts: &[(!is_icon).then_some(setup.frame_layout), Some(group_layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: Some(wgpu::Face::Back),
            ..Default::default()
        },
        // Also what is blended: nothing of an item shows through its own front.
        depth_stencil: Some(crate::depth_test(true)),
        multisample: wgpu::MultisampleState {
            count: if is_icon { SAMPLES } else { 1 },
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: if is_icon {
                    ICON_FORMAT
                } else {
                    setup.color_format
                },
                blend: (kind == Kind::Blended).then_some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl Pass for Items {
    fn name(&self) -> &'static str {
        "items"
    }

    fn stage(&self) -> Stage {
        Stage::Opaque
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        self.place(ctx);
        if self.placed.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&self.placed);
        let fits = |buffers: &Buffers| buffers.placed.size() >= bytes.len() as u64;
        let buffers = match self.buffers.take().filter(fits) {
            Some(buffers) => buffers,
            None => {
                let room = self.placed.len().next_power_of_two().max(ROOM);
                self.buffers(&ctx.gpu.device, room)
            }
        };
        ctx.gpu.queue.write_buffer(&buffers.placed, 0, bytes);
        self.buffers = Some(buffers);
    }

    fn visible(&self) -> bool {
        !self.placed.is_empty()
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        let Some(buffers) = &self.buffers else { return };
        for draw in &self.draws {
            let look = &self.looks[draw.item.index()];
            render_pass.set_pipeline(if look.blended {
                &self.blended
            } else {
                &self.solid
            });
            let group = &buffers.groups[usize::from(look.own_texture)];
            render_pass.set_bind_group(1, group, &[]);
            let vertices = look.quads.start * 6..look.quads.end * 6;
            render_pass.draw(vertices, draw.first..draw.end);
        }
    }
}
