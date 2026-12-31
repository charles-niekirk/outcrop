//! Whole blocks that are not in the grid, such as sand that falls.

use bytemuck::{Pod, Zeroable};
use glam::DVec3;
use outcrop_content::TextureId;
use outcrop_types::BlockPos;

use crate::{Pass, Prepare, Stage};

/// How large they are drawn. A little less than a block, so that a side of one that falls past a
/// wall does not lie in the plane of that, and one that has just become a block again is hidden
/// inside it.
const SIZE: f32 = 0.98;
/// Blocks there is room for at first.
const ROOM: usize = 64;

/// A block, wherever it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovingBlock {
    /// The middle of its underside.
    pub position: DVec3,
    /// By direction.
    pub textures: [TextureId; 6],
    /// As in a [`Quad`](outcrop_mesh::Quad): a number in the palette of the content's biomes.
    pub tint: u8,
    /// Sky light and block light around it, 0 to 15.
    pub light: (u8, u8),
}

/// Draws [`MovingBlock`]s with the textures and the light of the terrain. Made by
/// [`Terrain::moving`](crate::Terrain::moving).
///
/// They are cubes and opaque, whatever shape the block has in the grid.
#[derive(Debug)]
pub struct MovingBlocks {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    resources: Resources,
    shown: Vec<Moving>,
    origins: Vec<[i32; 4]>,
    /// None until there is something to draw.
    buffers: Option<Buffers>,
}

/// What the terrain has for its own faces.
#[derive(Debug)]
pub(crate) struct Resources {
    pub textures: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    pub tints: wgpu::Buffer,
    pub strips: wgpu::Buffer,
}

impl Resources {
    /// Binds them with these in place of the quads and the origins of the terrain.
    pub fn group(
        &self,
        device: &wgpu::Device,
        label: &str,
        layout: &wgpu::BindGroupLayout,
        quads: &wgpu::Buffer,
        origins: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let resources = [
            quads.as_entire_binding(),
            origins.as_entire_binding(),
            wgpu::BindingResource::TextureView(&self.textures),
            wgpu::BindingResource::Sampler(&self.sampler),
            self.tints.as_entire_binding(),
            self.strips.as_entire_binding(),
        ];
        let entries: Vec<_> = (0..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &entries,
        })
    }
}

#[derive(Debug)]
struct Buffers {
    blocks: wgpu::Buffer,
    origins: wgpu::Buffer,
    group: wgpu::BindGroup,
}

/// What `shaders/moving.wgsl` reads from `quads`, word by word.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
struct Moving {
    /// The lowest corner of the whole block, counted from its origin.
    offset: [f32; 3],
    size: f32,
    textures: [[u16; 2]; 3],
    _pad: u32,
}

impl MovingBlocks {
    pub(crate) fn new(
        pipeline: wgpu::RenderPipeline,
        layout: wgpu::BindGroupLayout,
        resources: Resources,
    ) -> Self {
        Self {
            pipeline,
            layout,
            resources,
            shown: Vec::new(),
            origins: Vec::new(),
            buffers: None,
        }
    }

    /// Shows these from the next frame on, and no others.
    pub fn show(&mut self, blocks: impl IntoIterator<Item = MovingBlock>) {
        self.shown.clear();
        self.origins.clear();
        for block in blocks {
            let corner = block.position - DVec3::new(0.5, 0.0, 0.5);
            let origin = BlockPos::containing(corner);
            let [a, b, c, d, e, f] = block.textures.map(|texture| texture.0);
            self.shown.push(Moving {
                offset: (corner - origin.min_corner()).as_vec3().to_array(),
                size: SIZE,
                textures: [[a, b], [c, d], [e, f]],
                _pad: 0,
            });
            let (sky, lamp) = block.light;
            let light = i32::from(sky.min(15)) | i32::from(lamp.min(15)) << 4;
            let light = light | i32::from(block.tint) << 8;
            self.origins.push([origin.x, origin.y, origin.z, light]);
        }
    }

    fn buffers(&self, device: &wgpu::Device, room: usize) -> Buffers {
        let buffer = |label, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: (room * size) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let blocks = buffer("moving blocks", size_of::<Moving>());
        let origins = buffer("moving block origins", size_of::<[i32; 4]>());
        let group =
            (self.resources).group(device, "moving blocks", &self.layout, &blocks, &origins);
        Buffers {
            blocks,
            origins,
            group,
        }
    }
}

impl Pass for MovingBlocks {
    fn name(&self) -> &'static str {
        "moving blocks"
    }

    fn stage(&self) -> Stage {
        Stage::Opaque
    }

    fn prepare(&mut self, ctx: &mut Prepare<'_>) {
        if self.shown.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&self.shown);
        let fits = |buffers: &&Buffers| buffers.blocks.size() >= bytes.len() as u64;
        let buffers = match self.buffers.take().filter(|buffers| fits(&buffers)) {
            Some(buffers) => buffers,
            None => {
                let room = self.shown.len().next_power_of_two().max(ROOM);
                self.buffers(&ctx.gpu.device, room)
            }
        };
        let queue = &ctx.gpu.queue;
        queue.write_buffer(&buffers.blocks, 0, bytes);
        queue.write_buffer(&buffers.origins, 0, bytemuck::cast_slice(&self.origins));
        self.buffers = Some(buffers);
    }

    fn visible(&self) -> bool {
        !self.shown.is_empty()
    }

    fn draw(&self, render_pass: &mut wgpu::RenderPass<'static>) {
        if let Some(buffers) = &self.buffers {
            render_pass.set_pipeline(&self.pipeline);
            render_pass.set_bind_group(1, &buffers.group, &[]);
            // Fits: there are never as many as 2^32.
            render_pass.draw(0..36, 0..self.shown.len() as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_has_the_size_that_the_shader_counts_with() {
        let source = include_str!("shaders/moving.wgsl");
        let words = size_of::<Moving>() / 4;
        assert!(source.contains(&format!("const MOVING_WORDS: u32 = {words}u;")));
    }
}
