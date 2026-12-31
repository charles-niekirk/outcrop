//! What items look like: blocks as they are, and everything else cut out of its picture.

use std::f32::consts::FRAC_1_SQRT_2;
use std::ops::Range;
use std::path::PathBuf;

use glam::{Vec2, Vec3};
use outcrop_content::{Content, Property, RenderLayer, Shape, StateProps, TextureId};
use outcrop_mesh::{ModelFields, ModelQuad, mesh_block, mesh_picture};
use outcrop_types::{BlockState, Direction, ItemId, Result};

use crate::Gpu;
use crate::terrain::{Strip, load_sprites, outline_of};

/// How to draw an item.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Look {
    /// Its part of all quads.
    pub quads: Range<u32>,
    /// Whether its textures are among those of items, and not of blocks.
    pub own_texture: bool,
    pub blended: bool,
    /// Cut out of a picture.
    pub flat: bool,
    pub fit: Fit,
}

/// How to draw a shape that does not fill its block, such as a torch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fit {
    /// How many times as large as it is, 1 for a whole block.
    pub zoom: f32,
    /// In an icon, how far above the middle of the block its own middle is, in blocks before the
    /// zoom.
    pub rise: f32,
}

impl Fit {
    const WHOLE: Self = Self {
        zoom: 1.0,
        rise: 0.0,
    };
    /// Nothing is so small that it would have to be drawn larger still.
    const MOST: f32 = 4.0;

    /// Goes by how high and wide it is as an icon. As `vs_icon` in `shaders/item.wgsl` has it.
    fn of(quads: &[ModelQuad]) -> Self {
        let seen = |quad: &ModelQuad| {
            quad.fields().corners.map(|corner| {
                let at = Vec3::from_array(corner.at.map(|c| f32::from(c) / 16.0 - 0.5));
                let right = (at.x - at.z) * FRAC_1_SQRT_2;
                let up = at.y * 0.866_025_4 - (at.x + at.z) * 0.353_553_4;
                Vec2::new(right, up)
            })
        };
        let bounds =
            (quads.iter().flat_map(seen)).fold(None, |bounds: Option<(Vec2, Vec2)>, at| {
                Some(bounds.map_or((at, at), |(min, max)| (min.min(at), max.max(at))))
            });
        let Some((min, max)) = bounds else {
            return Self::WHOLE;
        };
        // A whole block is as wide as this, and higher.
        let (width, height) = (std::f32::consts::SQRT_2, 1.573_132);
        let size = max - min;
        let zoom = (width / size.x.max(0.01)).min(height / size.y.max(0.01));
        Self {
            zoom: zoom.clamp(1.0, Self::MOST),
            rise: (min.y + max.y) / 2.0,
        }
    }
}

/// All items, by id.
#[derive(Debug)]
pub(super) struct Looks {
    pub looks: Vec<Look>,
    pub quads: Vec<ModelQuad>,
    /// The pictures of items, laid out like those of blocks.
    pub textures: wgpu::TextureView,
    pub strips: Vec<Strip>,
}

impl Looks {
    /// # Errors
    /// If a picture is missing or damaged.
    pub fn new(gpu: &Gpu, content: &Content, packs: &[PathBuf]) -> Result<Self> {
        let items = || (0..content.items.len()).map(|i| ItemId(i as u16));
        let mut names: Vec<&str> = items().filter_map(|i| content.items.texture(i)).collect();
        names.sort_unstable();
        names.dedup();
        let (textures, strips, outlines) = load_sprites(gpu, &names, packs)?;

        let (mut looks, mut quads) = (Vec::new(), Vec::new());
        for item in items() {
            let first = quads.len() as u32;
            let mut look = Look {
                quads: 0..0,
                own_texture: false,
                blended: false,
                flat: true,
                fit: Fit::WHOLE,
            };
            let props = content.items.get(item);
            if let Some(name) = content.items.texture(item) {
                // Among them: that is where the names are from.
                let i = names.binary_search(&name).unwrap_or(0);
                quads.extend(mesh_picture(&outlines[i], TextureId(i as u16), 0));
                look.own_texture = true;
            } else if let Some(state) = props.and_then(|props| props.places) {
                let state = shown_state(content, state);
                let props = content.blocks.props(state);
                if props.shape == Shape::Cross {
                    // Two crossed pictures would look like one that is broken.
                    let texture = props.textures[Direction::North.index()];
                    let outline = outline_of(content, texture, packs)?;
                    quads.extend(mesh_picture(&outline, texture, props.tint as u8));
                } else {
                    look.flat = false;
                    look.blended = props.render == RenderLayer::Translucent;
                    let block = mesh_block(&content.blocks, state);
                    quads.extend(block.into_iter().map(|quad| {
                        ModelQuad::new(&ModelFields {
                            // Which says something else here, see `shaders/item.wgsl`.
                            fluid: look.blended,
                            ..quad.fields()
                        })
                    }));
                }
            }
            look.quads = first..quads.len() as u32;
            if !look.flat {
                look.fit = Fit::of(&quads[first as usize..]);
            }
            looks.push(look);
        }
        Ok(Self {
            looks,
            quads,
            textures,
            strips,
        })
    }
}

/// The state that shows most of a block to somebody who looks at it from the south-east: a cube
/// with a front turns that to the south, and stairs come down to there.
fn shown_state(content: &Content, state: BlockState) -> BlockState {
    let blocks = &content.blocks;
    let StateProps { shape, .. } = blocks.props(state);
    let facing = if *shape == Shape::Cube {
        "south"
    } else {
        "north"
    };
    (blocks.with(state, Property::Facing, facing)).unwrap_or(state)
}
