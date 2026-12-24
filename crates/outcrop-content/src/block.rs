//! Blocks, their states and the table of properties per state.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use outcrop_types::{BlockId, BlockState, Direction, Result};
use serde::Deserialize;

use crate::load::{Source, Sources, content_error};

/// The block of an empty voxel. It is built in, because [`BlockState::AIR`] is part of the
/// contract and no pack may change what it means.
const AIR: &str = "air";

const MAX_STATES: usize = BlockState(u16::MAX).index() + 1;
const MAX_LIGHT: u8 = 15;
const MAX_TEXTURE_NAME_BYTES: usize = 128;

/// A layer of the texture array.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextureId(pub u16);

impl TextureId {
    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// The geometry of a block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
pub enum Shape {
    #[default]
    Cube,
    Cross,
    Slab,
    Stairs,
    Torch,
    Fluid,
    /// Nothing is drawn.
    None,
}

/// How a block's texture is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
pub enum RenderLayer {
    #[default]
    Opaque,
    /// Pixels are either solid or missing.
    Cutout,
    /// Pixels blend with what is behind.
    Translucent,
}

/// Which colour of the surroundings a block takes on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
pub enum Tint {
    #[default]
    None,
    Grass,
    Foliage,
    Water,
}

/// What a block is made of, for its sounds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
pub enum Material {
    /// Makes no sound.
    None,
    #[default]
    Stone,
    Dirt,
    Grass,
    Sand,
    Gravel,
    Wood,
    Leaves,
    Glass,
    Snow,
    Water,
}

/// Something that tells the states of one block apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
pub enum Property {
    /// The axis a pillar such as a log lies along. Its textures turn with it.
    Axis,
}

impl Property {
    /// The name in a state string such as `log[axis=x]`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Axis => "axis",
        }
    }

    /// The values in a state string. The first is the default.
    pub const fn values(self) -> &'static [&'static str] {
        match self {
            Self::Axis => &["y", "x", "z"],
        }
    }
}

/// Everything about one block state. The mesher reads this per voxel, so it stays small.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StateProps {
    pub block: BlockId,
    pub shape: Shape,
    pub render: RenderLayer,
    /// A full opaque cube: it hides the faces of its neighbours.
    pub occludes: bool,
    /// Whether bodies collide with the shape.
    pub collision: bool,
    /// 0 to 15.
    pub light_emission: u8,
    /// How much light is lost passing through, from 0 (clear) to 15 (opaque).
    pub light_filter: u8,
    /// In [`Direction`] order. Meaningless for [`Shape::None`].
    pub textures: [TextureId; 6],
    pub tint: Tint,
    /// Placing a block here replaces this one.
    pub replaceable: bool,
    /// How hard it is to break. Infinite for a block that cannot be broken.
    pub hardness: f32,
    pub material: Material,
}

const AIR_PROPS: StateProps = StateProps {
    block: BlockId::AIR,
    shape: Shape::None,
    render: RenderLayer::Opaque,
    occludes: false,
    collision: false,
    light_emission: 0,
    light_filter: 0,
    textures: [TextureId(0); 6],
    tint: Tint::None,
    replaceable: true,
    hardness: 0.0,
    material: Material::None,
};

/// A block as written in a pack.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct BlockDef {
    properties: Vec<Property>,
    shape: Shape,
    render: RenderLayer,
    collision: Option<bool>,
    light_emission: u8,
    light_filter: Option<u8>,
    textures: Option<Vec<String>>,
    tint: Tint,
    replaceable: bool,
    hardness: f32,
    material: Material,
}

impl Default for BlockDef {
    fn default() -> Self {
        Self {
            properties: Vec::new(),
            shape: Shape::default(),
            render: RenderLayer::default(),
            collision: None,
            light_emission: 0,
            light_filter: None,
            textures: None,
            tint: Tint::default(),
            replaceable: false,
            hardness: 1.0,
            material: Material::default(),
        }
    }
}

impl BlockDef {
    fn check(&self) -> Result<(), String> {
        if self.light_emission > MAX_LIGHT {
            return Err(format!("light_emission is at most {MAX_LIGHT}"));
        }
        if self.light_filter.is_some_and(|f| f > MAX_LIGHT) {
            return Err(format!("light_filter is at most {MAX_LIGHT}"));
        }
        if self.hardness.is_nan() || self.hardness < 0.0 {
            return Err("hardness is zero or more, or `inf`".into());
        }
        for (i, property) in self.properties.iter().enumerate() {
            if self.properties[..i].contains(property) {
                return Err(format!("property `{}` is listed twice", property.name()));
            }
        }
        Ok(())
    }

    /// The texture of each face in [`Direction`] order, `None` when nothing is drawn.
    fn face_textures(&self, name: &str) -> Result<Option<[String; 6]>, String> {
        if self.shape == Shape::None {
            return match self.textures {
                Some(_) => Err("textures: a block of shape `None` has none".into()),
                None => Ok(None),
            };
        }
        let faces = match self.textures.as_deref() {
            None => std::array::from_fn(|_| format!("block/{name}")),
            Some([all]) => std::array::from_fn(|_| all.clone()),
            Some([top, bottom, side]) => std::array::from_fn(|face| {
                match Direction::ALL[face] {
                    Direction::Up => top,
                    Direction::Down => bottom,
                    _ => side,
                }
                .clone()
            }),
            Some(six @ [_, _, _, _, _, _]) => std::array::from_fn(|face| six[face].clone()),
            Some(other) => {
                return Err(format!(
                    "textures: {} names given, expected 1 (all faces), 3 (top, bottom, side) \
                     or 6 (down, up, north, south, west, east)",
                    other.len()
                ));
            }
        };
        match faces.iter().find(|texture| !is_texture_name(texture)) {
            Some(bad) => Err(format!(
                "textures: `{bad}` is not a name like `block/stone` \
                 (`a`-`z`, `0`-`9`, `_` and `/`)"
            )),
            None => Ok(Some(faces)),
        }
    }
}

/// Names become paths under `textures/`, so nothing that could leave that folder is allowed.
fn is_texture_name(name: &str) -> bool {
    name.len() <= MAX_TEXTURE_NAME_BYTES && name.split('/').all(crate::load::is_name)
}

/// Turns the faces of a block standing along Y so that it lies along the axis.
fn turn(mut faces: [TextureId; 6], axis: &str) -> [TextureId; 6] {
    let (low, high) = match axis {
        "x" => (Direction::West, Direction::East),
        "z" => (Direction::North, Direction::South),
        _ => return faces,
    };
    faces.swap(Direction::Down.index(), low.index());
    faces.swap(Direction::Up.index(), high.index());
    faces
}

#[derive(Debug)]
struct Block {
    name: String,
    first_state: u16,
    /// In the order they are written. The last one varies fastest between neighbouring states.
    properties: Vec<Property>,
}

impl Block {
    fn state_count(&self) -> usize {
        self.properties.iter().map(|p| p.values().len()).product()
    }

    /// The value index of each property in the state `offset` past the first one.
    fn values(&self, mut offset: usize) -> Vec<usize> {
        let mut values = vec![0; self.properties.len()];
        for (value, property) in values.iter_mut().zip(&self.properties).rev() {
            *value = offset % property.values().len();
            offset /= property.values().len();
        }
        values
    }
}

/// All blocks and their states.
///
/// Air is [`BlockState::AIR`] and [`BlockId::AIR`]; the other blocks are numbered by name, and
/// the states of one block are consecutive. An id or state that is not from this registry, as
/// damaged data might hold, reads as air.
#[derive(Debug)]
pub struct BlockRegistry {
    props: Vec<StateProps>,
    blocks: Vec<Block>,
    by_name: HashMap<String, BlockId>,
}

impl BlockRegistry {
    /// Builds the registry and the sorted list of the textures it refers to.
    pub(crate) fn build(sources: Sources<BlockDef>) -> Result<(Self, Vec<String>)> {
        // Textures are numbered by name, so all of them are needed before the first state.
        let mut defs = Vec::with_capacity(sources.len());
        let mut names = BTreeSet::new();
        for (name, Source { def, file }) in sources {
            let fail = |message: String| entry_error(&file, &name, &message);
            if name == AIR {
                return Err(fail("is built in and cannot be defined".into()));
            }
            def.check().map_err(fail)?;
            let faces = def.face_textures(&name).map_err(fail)?;
            names.extend(faces.iter().flatten().cloned());
            defs.push((name, file, def, faces));
        }
        let textures: Vec<String> = names.into_iter().collect();

        let mut registry = Self {
            props: vec![AIR_PROPS],
            blocks: vec![Block {
                name: AIR.into(),
                first_state: 0,
                properties: Vec::new(),
            }],
            by_name: HashMap::from([(AIR.into(), BlockId::AIR)]),
        };
        for (name, file, def, faces) in defs {
            let block = Block {
                name: name.clone(),
                first_state: 0,
                properties: def.properties.clone(),
            };
            let count = block.state_count();
            let first = registry.props.len();
            if first + count > MAX_STATES {
                return Err(entry_error(&file, &name, "too many block states"));
            }
            let mut faces_by_id = [TextureId(0); 6];
            if let Some(faces) = &faces {
                for (id, face) in faces_by_id.iter_mut().zip(faces) {
                    let index = textures
                        .binary_search(face)
                        .ok()
                        .and_then(|i| u16::try_from(i).ok())
                        .ok_or_else(|| entry_error(&file, &name, "too many textures"))?;
                    *id = TextureId(index);
                }
            }

            // Both fit: there is at least one state per block, and the states were checked.
            let id = BlockId(registry.blocks.len() as u16);
            let occludes = def.shape == Shape::Cube && def.render == RenderLayer::Opaque;
            let props = StateProps {
                block: id,
                shape: def.shape,
                render: def.render,
                occludes,
                collision: def.collision.unwrap_or(!matches!(
                    def.shape,
                    Shape::None | Shape::Cross | Shape::Torch | Shape::Fluid
                )),
                light_emission: def.light_emission,
                light_filter: def
                    .light_filter
                    .unwrap_or(if occludes { MAX_LIGHT } else { 0 }),
                textures: faces_by_id,
                tint: def.tint,
                replaceable: def.replaceable,
                hardness: def.hardness,
                material: def.material,
            };
            for offset in 0..count {
                let mut state = props;
                for (property, value) in block.properties.iter().zip(block.values(offset)) {
                    match property {
                        Property::Axis => {
                            state.textures = turn(state.textures, property.values()[value]);
                        }
                    }
                }
                registry.props.push(state);
            }
            registry.blocks.push(Block {
                first_state: first as u16,
                ..block
            });
            registry.by_name.insert(name, id);
        }
        Ok((registry, textures))
    }

    /// The properties of a state.
    #[inline]
    pub fn props(&self, state: BlockState) -> &StateProps {
        self.props.get(state.index()).unwrap_or(&AIR_PROPS)
    }

    /// The state written as `stone` or `log[axis=x]`. Properties may come in any order, and
    /// those left out take their default.
    pub fn state(&self, text: &str) -> Option<BlockState> {
        let (name, list) = match text.split_once('[') {
            Some((name, rest)) => (name, Some(rest.strip_suffix(']')?)),
            None => (text, None),
        };
        let block = &self.blocks[self.by_name.get(name)?.index()];
        let mut values = vec![None; block.properties.len()];
        for pair in list.into_iter().flat_map(|list| list.split(',')) {
            let (key, value) = pair.split_once('=')?;
            let i = block.properties.iter().position(|p| p.name() == key)?;
            let value = block.properties[i]
                .values()
                .iter()
                .position(|&v| v == value)?;
            if values[i].replace(value).is_some() {
                return None;
            }
        }
        let offset = block
            .properties
            .iter()
            .zip(values)
            .fold(0, |offset, (property, value)| {
                offset * property.values().len() + value.unwrap_or(0)
            });
        // In range: every state of the block was numbered within `u16`.
        Some(BlockState(block.first_state + offset as u16))
    }

    /// The full written form of a state, which [`Self::state`] reads back.
    pub fn name(&self, state: BlockState) -> String {
        let state = if state.index() < self.props.len() {
            state
        } else {
            BlockState::AIR
        };
        let block = &self.blocks[self.props(state).block.index()];
        let mut name = block.name.clone();
        if block.properties.is_empty() {
            return name;
        }
        let values = block.values(state.index() - usize::from(block.first_state));
        for (i, (property, value)) in block.properties.iter().zip(values).enumerate() {
            name.push(if i == 0 { '[' } else { ',' });
            name.push_str(property.name());
            name.push('=');
            name.push_str(property.values()[value]);
        }
        name.push(']');
        name
    }

    /// The state a block has when nothing says otherwise.
    pub fn default_state(&self, block: BlockId) -> BlockState {
        self.blocks
            .get(block.index())
            .map_or(BlockState::AIR, |b| BlockState(b.first_state))
    }

    /// The block a state belongs to.
    #[inline]
    pub fn block_of(&self, state: BlockState) -> BlockId {
        self.props(state).block
    }

    /// The number of states. Every [`BlockState`] below it is valid.
    pub fn len(&self) -> usize {
        self.props.len()
    }

    /// Never true: air is always there.
    pub fn is_empty(&self) -> bool {
        self.props.is_empty()
    }
}

fn entry_error(file: &Path, name: &str, message: &str) -> outcrop_types::Error {
    content_error(file, format!("block `{name}`: {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_props_stay_small() {
        assert!(size_of::<StateProps>() <= 32, "{}", size_of::<StateProps>());
    }
}
