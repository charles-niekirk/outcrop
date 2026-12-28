use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use outcrop_types::BlockPos;

use crate::{Pass, PassSetup, Prepare, Stage, depth_test};

const OUTLINE_WGSL: &str = include_str!("shaders/outline.wgsl");

/// The height of a picture in which a pixel of the cross is one pixel.
const CROSS_HEIGHT: u32 = 720;

/// The most lines there can be: two halves of each of the 9 along each axis.
const MOST_LINES: usize = 2 * 9 * 3;

/// A box, or a part of one, to draw the edges of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutlineBox {
    /// The block that it is around, or around a part of.
    pub pos: BlockPos,
    /// The lowest corner, counted from that of the block.
    pub min: Vec3,
    /// In blocks.
    pub size: Vec3,
    /// Which eighths of the box are filled, in the order of
    /// [`StateProps::octants`](outcrop_content::StateProps::octants). The lines go around these
    /// together, and never through a side that is flat.
    pub octants: u8,
}

/// One edge, in the unit box. `low` is the end with the lower coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
#[repr(C)]
struct Line {
    low: [f32; 3],
    _pad0: u32,
    high: [f32; 3],
    _pad1: u32,
}

/// Calls `found` with the ends of every edge around these eighths, in halves of the box.
fn edges(octants: u8, mut found: impl FnMut([u8; 3], [u8; 3])) {
    let is_filled = |at: [i8; 3]| {
        let [x, y, z] = at;
        at.iter().all(|c| (0..2).contains(c)) && octants >> (x + 2 * z + 4 * y) & 1 == 1
    };
    for axis in 0..3 {
        let [a, b] = [(axis + 1) % 3, (axis + 2) % 3];
        for (i, j) in (0..3).flat_map(|i| (0..3).map(move |j| (i, j))) {
            // Whether an edge goes along here, in the lower half and in the upper one. What is
            // filled around it has to change across both other axes: where it does across one
            // only, the surface goes straight on.
            let [low, high] = [0, 1].map(|half| {
                let beside = |da: i8, db: i8| {
                    let mut at = [half; 3];
                    (at[a], at[b]) = (i - da, j - db);
                    is_filled(at)
                };
                let around = [beside(1, 1), beside(0, 1), beside(1, 0), beside(0, 0)];
                let same =
                    |[p, q, r, s]: [usize; 4]| around[p] == around[q] && around[r] == around[s];
                !same([0, 1, 2, 3]) && !same([0, 2, 1, 3])
            });
            let mut line = |from, to| {
                let at = |along| {
                    let mut at = [along; 3];
                    (at[a], at[b]) = (i as u8, j as u8);
                    at
                };
                found(at(from), at(to));
            };
            match (low, high) {
                (true, true) => line(0, 2),
                (true, false) => line(0, 1),
                (false, true) => line(1, 2),
                (false, false) => {}
            }
        }
    }
}

/// Shows what the player points at: the edges of a block, and a cross in the middle of the
/// picture. Shows neither until told to.
#[derive(Debug)]
pub struct Outline {
    bars: wgpu::RenderPipeline,
    cross: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
    shown: Option<OutlineBox>,
    /// The edges of `shown`, and how many there are.
    lines: [Line; MOST_LINES],
    count: u32,
    show_cross: bool,
}

/// `Outline` in `shaders/outline.wgsl`. The layouts are compared in a test.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct OutlineData {
    block: [i32; 3],
    scale: f32,
    min: [f32; 3],
    _pad0: u32,
    size: [f32; 3],
    _pad1: u32,
    target_size: [f32; 2],
    _pad2: [u32; 2],
    lines: [Line; MOST_LINES],
}

impl Outline {
    pub fn new(setup: &PassSetup<'_>) -> Self {
        let device = &setup.gpu.device;
        let size = size_of::<OutlineData>() as u64;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("outline"),
            size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("outline"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(size),
                },
                count: None,
            }],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("outline"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let shader = setup.shader("outline", OUTLINE_WGSL);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("outline"),
            bind_group_layouts: &[Some(setup.frame_layout), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label, vertex, fragment, depth_write| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(depth_test(depth_write)),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: setup.color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            // Bars overlap where they meet. With depth, the second leaves the first alone.
            bars: pipeline("outline", "vs_bar", "fs_bar", true),
            cross: pipeline("cross", "vs_cross", "fs_cross", false),
            buffer,
            group,
            shown: None,
            lines: [Line::default(); MOST_LINES],
            count: 0,
            show_cross: false,
        }
    }

    /// Draws the edges of this from the next frame on, or none.
    pub fn show(&mut self, shown: Option<OutlineBox>) {
        let octants = |shown: Option<OutlineBox>| shown.map_or(0, |shown| shown.octants);
        if octants(shown) != octants(self.shown) {
            let mut count = 0;
            edges(octants(shown), |low, high| {
                let [low, high] = [low, high].map(|end| end.map(|half| f32::from(half) / 2.0));
                self.lines[count] = Line {
                    low,
                    high,
                    ..Line::default()
                };
                count += 1;
            });
            // Fits: at most `MOST_LINES`.
            self.count = count as u32;
        }
        self.shown = shown;
    }

    pub fn show_cross(&mut self, on: bool) {
        self.show_cross = on;
    }
}

impl Pass for Outline {
    fn name(&self) -> &'static str {
        "outline"
    }

    fn stage(&self) -> Stage {
        Stage::Translucent
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        if !self.visible() {
            return;
        }
        let (width, height) = ctx.size;
        let shown = self.shown.unwrap_or(OutlineBox {
            pos: BlockPos::default(),
            min: Vec3::ZERO,
            size: Vec3::ZERO,
            octants: 0,
        });
        let data = OutlineData {
            block: [shown.pos.x, shown.pos.y, shown.pos.z],
            // Whole pixels keep it sharp.
            scale: ((height + CROSS_HEIGHT / 2) / CROSS_HEIGHT).max(1) as f32,
            min: shown.min.to_array(),
            size: shown.size.to_array(),
            target_size: [width as f32, height as f32],
            lines: self.lines,
            ..OutlineData::zeroed()
        };
        let queue = &ctx.gpu.queue;
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&data));
    }

    fn visible(&self) -> bool {
        self.shown.is_some() || self.show_cross
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        render_pass.set_bind_group(1, &self.group, &[]);
        if self.shown.is_some() {
            render_pass.set_pipeline(&self.bars);
            render_pass.draw(0..36, 0..self.count);
        }
        if self.show_cross {
            render_pass.set_pipeline(&self.cross);
            render_pass.draw(0..6, 0..4);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FRAME_WGSL, layout};

    #[test]
    fn outline_layout_matches_the_shader() {
        let source = [FRAME_WGSL, OUTLINE_WGSL].concat();
        let rust = layout::rust!(OutlineData: block, scale, min, size, target_size, lines);
        assert_eq!(layout::wgsl(&source, "Outline"), rust);
        let rust = layout::rust!(Line: low, high);
        assert_eq!(layout::wgsl(&source, "Line"), rust);
    }

    /// Every half line of the box, against what is filled at points right next to its middle.
    #[test]
    fn edges_are_where_the_surface_turns() {
        // In quarters of the box, so that the middle of each eighth is at 1 or 3.
        let is_filled = |octants: u8, at: [i32; 3]| {
            let [x, y, z] = at.map(|c| c.div_euclid(2));
            at.iter().all(|c| (0..4).contains(c)) && octants >> (x + 2 * z + 4 * y) & 1 == 1
        };
        for octants in 0..=u8::MAX {
            let mut lines = Vec::new();
            edges(octants, |from, to| lines.push((from, to)));
            assert!(lines.len() <= MOST_LINES);
            let mut halves = 0;
            for axis in 0..3 {
                let [a, b] = [(axis + 1) % 3, (axis + 2) % 3];
                for i in 0..18 {
                    let (along, u, v) = (i % 2, i / 2 % 3, i / 6);
                    let near = |du: i32, dv: i32| {
                        let mut at = [2 * along + 1; 3];
                        (at[a], at[b]) = (2 * u + du, 2 * v + dv);
                        is_filled(octants, at)
                    };
                    let count = [near(-1, -1), near(0, -1), near(-1, 0), near(0, 0)];
                    let count = count.into_iter().filter(|filled| *filled).count();
                    let is_edge = match count {
                        1 | 3 => true,
                        // Only where two touch along the line and nowhere else.
                        2 => near(-1, -1) == near(0, 0),
                        _ => false,
                    };
                    let covering = lines.iter().filter(|(from, to)| {
                        let ends = [from, to].map(|end| end.map(i32::from));
                        ends.iter().all(|end| (end[a], end[b]) == (u, v))
                            && ends[0][axis] <= along
                            && along < ends[1][axis]
                    });
                    assert_eq!(
                        covering.count(),
                        usize::from(is_edge),
                        "{octants:b} {axis} {i}"
                    );
                    halves += usize::from(is_edge);
                }
            }
            // And nothing else.
            let length = |(from, to): &([u8; 3], [u8; 3])| -> usize {
                (0..3).map(|c| usize::from(to[c] - from[c])).sum()
            };
            assert_eq!(lines.iter().map(length).sum::<usize>(), halves);
        }
        let count = |octants| {
            let mut count = 0;
            edges(octants, |_, _| count += 1);
            count
        };
        // Nothing, a cube, a slab, straight stairs, and both corners.
        let shapes = [
            0,
            0b1111_1111,
            0b0000_1111,
            0b0011_1111,
            0b0001_1111,
            0b0111_1111,
        ];
        assert_eq!(shapes.map(count), [0, 12, 12, 18, 21, 21]);
    }
}
