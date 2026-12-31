//! Blocks, their states and the table of properties per state.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use outcrop_types::{BlockId, BlockState, Direction, Result};
use ron::value::RawValue;
use serde::Deserialize;
use serde::de::{Deserializer, Error as _};

use crate::behaviour::{Behaviour, BehaviourDef};
use crate::load::{Definition, Source, Sources, content_error};
use crate::stairs::Corner;
use crate::tool::Digging;

/// The block of an empty voxel. It is built in, because [`BlockState::AIR`] is part of the
/// contract and no pack may change what it means.
const AIR: &str = "air";

const MAX_STATES: usize = BlockState(u16::MAX).index() + 1;
const MAX_LIGHT: u8 = 15;
const MAX_TEXTURE_NAME_BYTES: usize = 128;

/// The most textures the packs may name together. A mesh stores a [`TextureId`] in 12 bits.
pub const MAX_TEXTURES: usize = 1 << 12;

/// A layer of the texture array, below [`MAX_TEXTURES`].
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
    /// Only what an eye in the fluid sees: the texture has its own colours.
    Lava,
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

/// What a block does to a body that touches it, or is in it if it is a fluid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Hurt {
    /// Health that one touch costs. It hurts again and again as long as it goes on.
    pub damage: u8,
    /// Ticks for which the body burns after it has left. A fluid that sets nothing alight puts
    /// the fire out.
    pub burns: u16,
}

/// Something that tells the states of one block apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
pub enum Property {
    /// The axis a pillar such as a log lies along. Its textures turn with it.
    Axis,
    /// The side towards which stairs rise.
    Facing,
    /// Whether a slab or stairs fill the lower or the upper half. Upper stairs are upside down.
    Half,
    /// What a torch is fixed to: the floor, or the wall on that side of it.
    Mount,
    /// How far a fluid has come from its source, which is 0. The further, the lower it stands.
    Level,
    /// How stairs join others that meet them at a right angle. Follows from what is around them,
    /// see [`BlockRegistry::joined`].
    Corner,
    /// Whether a block such as a furnace burns. What changes by it, its textures and the light it
    /// gives, is written in the block's `lit`.
    Lit,
}

impl Property {
    /// The name in a state string such as `log[axis=x]`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Axis => "axis",
            Self::Facing => "facing",
            Self::Half => "half",
            Self::Mount => "mount",
            Self::Level => "level",
            Self::Corner => "corner",
            Self::Lit => "lit",
        }
    }

    /// The values in a state string. The first is the default.
    pub const fn values(self) -> &'static [&'static str] {
        match self {
            Self::Axis => &["y", "x", "z"],
            Self::Facing => &["north", "south", "west", "east"],
            Self::Half => &["bottom", "top"],
            Self::Mount => &["floor", "north", "south", "west", "east"],
            Self::Level => &["0", "1", "2", "3", "4", "5", "6", "7"],
            // As in `Corner::ALL`.
            Self::Corner => &[
                "straight",
                "outer_left",
                "outer_right",
                "inner_left",
                "inner_right",
            ],
            Self::Lit => &["false", "true"],
        }
    }

    /// Whether blocks of this shape can have the property.
    const fn suits(self, shape: Shape) -> bool {
        match self {
            Self::Axis => true,
            Self::Facing => matches!(shape, Shape::Cube | Shape::Stairs),
            Self::Corner => matches!(shape, Shape::Stairs),
            Self::Half => matches!(shape, Shape::Slab | Shape::Stairs),
            Self::Mount => matches!(shape, Shape::Torch),
            Self::Level => matches!(shape, Shape::Fluid),
            Self::Lit => matches!(shape, Shape::Cube),
        }
    }

    /// Makes `state` what the value at `index` of [`Self::values`] says.
    fn apply(self, index: usize, state: &mut StateProps) {
        let value = self.values()[index];
        let side = match value {
            "south" => Direction::South,
            "west" => Direction::West,
            "east" => Direction::East,
            "floor" => Direction::Down,
            _ => Direction::North,
        };
        match self {
            Self::Axis => state.textures = turn(state.textures, value),
            Self::Facing => {
                state.facing = side;
                // A cube turns its front there. The shape of stairs follows from `facing` alone.
                if state.shape == Shape::Cube {
                    state.textures = face_to(state.textures, side);
                }
            }
            Self::Mount => state.facing = side,
            Self::Half => state.upper = value == "top",
            // Fits: there are few levels.
            Self::Level => state.level = index as u8,
            Self::Corner => state.corner = Corner::ALL[index],
            // Applied before all others, see `BlockRegistry::build`.
            Self::Lit => {}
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
    /// The side towards which stairs rise, that the front of a cube looks to, or on which a torch
    /// is fixed, down for the floor. Means nothing for other shapes.
    pub facing: Direction,
    /// Whether a slab or stairs fill the upper half.
    pub upper: bool,
    /// Of a fluid: 0 at a source, up to 7 where it ends.
    pub level: u8,
    /// Of stairs.
    pub corner: Corner,
}

/// The eighths of a block on the side `direction`, see [`StateProps::octants`].
const fn eighths(direction: Direction) -> u8 {
    match direction {
        Direction::Down => 0b0000_1111,
        Direction::Up => 0b1111_0000,
        Direction::North => 0b0011_0011,
        Direction::South => 0b1100_1100,
        Direction::West => 0b0101_0101,
        Direction::East => 0b1010_1010,
    }
}

impl StateProps {
    /// Which eighths of the block a cube, slab or stairs fill, for drawing and for collision: bit
    /// `x + 2 * z + 4 * y` for the one at `x`, `y`, `z`, each 0 or 1. None for other shapes, which
    /// are not made of eighths.
    pub const fn octants(&self) -> u8 {
        let half = eighths(if self.upper {
            Direction::Up
        } else {
            Direction::Down
        });
        match self.shape {
            Shape::Cube => u8::MAX,
            Shape::Slab => half,
            Shape::Stairs => {
                let ahead = eighths(self.facing);
                let raised = match self.corner.side(self.facing) {
                    None => ahead,
                    Some(side) => match self.corner {
                        Corner::OuterLeft | Corner::OuterRight => ahead & eighths(side),
                        _ => ahead | eighths(side),
                    },
                };
                half | raised
            }
            Shape::Cross | Shape::Torch | Shape::Fluid | Shape::None => 0,
        }
    }

    /// Whether the shape covers the whole side of its block that looks to `direction`.
    pub const fn covers(&self, direction: Direction) -> bool {
        let side = eighths(direction);
        self.octants() & side == side
    }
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
    facing: Direction::North,
    upper: false,
    level: 0,
    corner: Corner::Straight,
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
    hardness: Hardness,
    material: Material,
    /// Stands in for blocks that a save names and no pack defines.
    placeholder: bool,
    behaviour: Option<BehaviourDef>,
    /// What differs where `lit` is `true`.
    lit: Option<LitDef>,
    /// Which tool it wants.
    dig: Digging,
    hurts: Option<Hurt>,
}

/// What the states of a block with [`Property::Lit`] differ in once they burn.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct LitDef {
    textures: Option<Vec<String>>,
    light_emission: Option<u8>,
}

/// A hardness, which is infinite only when the pack says `inf`.
#[derive(Debug)]
struct Hardness(f32);

impl<'de> Deserialize<'de> for Hardness {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // A number too large for `f32` parses as infinity, so the text has to be seen too.
        let raw = Box::<RawValue>::deserialize(deserializer)?;
        let text = raw.trim().get_ron();
        let value: f32 = ron::from_str(text)
            .map_err(|e| D::Error::custom(format!("hardness `{text}`: {}", e.code)))?;
        if value.is_nan() || value < 0.0 || (value.is_infinite() && text != "inf") {
            return Err(D::Error::custom(format!(
                "hardness `{text}`: expected a finite number of zero or more, or `inf`"
            )));
        }
        Ok(Self(value))
    }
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
            hardness: Hardness(1.0),
            material: Material::default(),
            placeholder: false,
            behaviour: None,
            lit: None,
            dig: Digging::default(),
            hurts: None,
        }
    }
}

impl Definition for BlockDef {
    fn check(&self) -> Result<(), String> {
        if self.light_emission > MAX_LIGHT {
            return Err(format!("light_emission is at most {MAX_LIGHT}"));
        }
        if self.light_filter.is_some_and(|f| f > MAX_LIGHT) {
            return Err(format!("light_filter is at most {MAX_LIGHT}"));
        }
        for (i, property) in self.properties.iter().enumerate() {
            if self.properties[..i].contains(property) {
                return Err(format!("property `{}` is listed twice", property.name()));
            }
            if !property.suits(self.shape) {
                return Err(format!(
                    "property `{}` means nothing for the shape `{:?}`",
                    property.name(),
                    self.shape
                ));
            }
        }
        if let Some(behaviour) = &self.behaviour {
            behaviour.check(self.shape, &self.properties)?;
        }
        self.dig.check()?;
        if self.hurts.is_some_and(|hurt| hurt.damage == 0) {
            return Err("hurts: `damage` of 0 hurts nobody".into());
        }
        let has_lit = self.properties.contains(&Property::Lit);
        if has_lit != self.lit.is_some() {
            return Err("the property `lit` and `lit: (...)` belong together".into());
        }
        if let Some(lit) = &self.lit {
            if lit.light_emission.is_some_and(|light| light > MAX_LIGHT) {
                return Err(format!("lit: light_emission is at most {MAX_LIGHT}"));
            }
            if let Some(textures) = &lit.textures {
                check_textures(textures).map_err(|message| format!("lit: {message}"))?;
            }
        }
        let Some(textures) = &self.textures else {
            return Ok(());
        };
        if self.shape == Shape::None {
            return Err("textures: a block of shape `None` has none".into());
        }
        check_textures(textures)
    }
}

/// Whether a list of texture names has a length that says which face each goes on, and names that
/// stay within the pack.
fn check_textures(textures: &[String]) -> Result<(), String> {
    if !matches!(textures.len(), 1 | 3 | 6) {
        return Err(format!(
            "textures: {} names given, expected 1 (all faces), 3 (top, bottom, side) \
             or 6 (down, up, north, south, west, east)",
            textures.len()
        ));
    }
    match textures.iter().find(|texture| !is_texture_name(texture)) {
        Some(bad) => Err(format!(
            "textures: `{bad}` is not a name like `block/stone` (`a`-`z`, `0`-`9`, `_` and `/`)"
        )),
        None => Ok(()),
    }
}

impl BlockDef {
    /// The texture of each face in [`Direction`] order, `None` when nothing is drawn.
    fn face_textures(&self, name: &str) -> Option<[String; 6]> {
        if self.shape == Shape::None {
            return None;
        }
        Some(match self.textures.as_deref() {
            None => std::array::from_fn(|_| format!("block/{name}")),
            Some(list) => by_face(list),
        })
    }

    /// Like [`Self::face_textures`] for the states that burn, if their textures differ.
    fn lit_textures(&self) -> Option<[String; 6]> {
        Some(by_face(self.lit.as_ref()?.textures.as_deref()?))
    }
}

/// The texture of each face from a list that [`check_textures`] let through.
fn by_face(list: &[String]) -> [String; 6] {
    match list {
        [all] => std::array::from_fn(|_| all.clone()),
        [top, bottom, side] => std::array::from_fn(|face| {
            match Direction::ALL[face] {
                Direction::Up => top,
                Direction::Down => bottom,
                _ => side,
            }
            .clone()
        }),
        // `check_textures` lets no other length than six get here.
        six => std::array::from_fn(|face| six[face].clone()),
    }
}

/// Names become paths under `textures/`, so nothing that could leave that folder is allowed.
pub(crate) fn is_texture_name(name: &str) -> bool {
    name.len() <= MAX_TEXTURE_NAME_BYTES && name.split('/').all(crate::load::is_name)
}

/// Turns a cube about its upright axis, so that what faced north faces `front`. Top and bottom
/// stay as they are.
fn face_to(faces: [TextureId; 6], front: Direction) -> [TextureId; 6] {
    // Clockwise, seen from above.
    const ROUND: [Direction; 4] = [
        Direction::North,
        Direction::East,
        Direction::South,
        Direction::West,
    ];
    let turns = ROUND.iter().position(|&side| side == front).unwrap_or(0);
    let mut turned = faces;
    for (at, from) in ROUND.into_iter().enumerate() {
        turned[ROUND[(at + turns) % 4].index()] = faces[from.index()];
    }
    turned
}

/// Turns a block standing along Y by a quarter turn, so that its top faces east for `x` and
/// south for `z`. Every face takes its texture along.
fn turn(faces: [TextureId; 6], axis: &str) -> [TextureId; 6] {
    let top = match axis {
        "x" => Direction::East,
        "z" => Direction::South,
        _ => return faces,
    };
    // Each face in the cycle moves to the next one.
    let cycle = [Direction::Up, top, Direction::Down, top.opposite()];
    let mut turned = faces;
    for (from, to) in cycle.into_iter().zip(cycle.into_iter().cycle().skip(1)) {
        turned[to.index()] = faces[from.index()];
    }
    turned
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
    placeholder: BlockState,
    /// By block.
    behaviours: Vec<Option<Behaviour>>,
    /// By block.
    pub(crate) digging: Vec<Digging>,
    /// By block, apart from the states, which have to stay small.
    hurts: Vec<Option<Hurt>>,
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
            let faces = def.face_textures(&name);
            let lit = def.lit_textures();
            names.extend(faces.iter().chain(&lit).flatten().cloned());
            if names.len() > MAX_TEXTURES {
                return Err(fail(format!("too many textures, at most {MAX_TEXTURES}")));
            }
            defs.push((name, file, def, faces, lit));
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
            placeholder: BlockState::AIR,
            behaviours: vec![None],
            digging: vec![Digging::default()],
            hurts: vec![None],
        };
        let mut unresolved = Vec::new();
        for (name, file, def, faces, lit_faces) in defs {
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
            let ids = |faces: &[String; 6]| {
                faces.each_ref().map(|face| {
                    let index = textures
                        .binary_search(face)
                        .expect("every face name was collected");
                    // Fits: there are at most `MAX_TEXTURES`.
                    TextureId(index as u16)
                })
            };
            let faces_by_id = faces.as_ref().map_or([TextureId(0); 6], ids);
            let lit_by_id = lit_faces.as_ref().map(ids);

            // Both fit: there is at least one state per block, and the states were checked.
            let id = BlockId(registry.blocks.len() as u16);
            let opaque = def.render == RenderLayer::Opaque;
            let occludes = def.shape == Shape::Cube && opaque;
            // A roof of slabs keeps the light out, though they hide no faces.
            let dark = occludes || opaque && matches!(def.shape, Shape::Slab | Shape::Stairs);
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
                light_filter: def.light_filter.unwrap_or(if dark { MAX_LIGHT } else { 0 }),
                textures: faces_by_id,
                tint: def.tint,
                replaceable: def.replaceable,
                hardness: def.hardness.0,
                material: def.material,
                facing: if def.shape == Shape::Torch {
                    Direction::Down
                } else {
                    Direction::North
                },
                upper: false,
                level: 0,
                corner: Corner::Straight,
            };
            if def.placeholder {
                if !registry.placeholder.is_air() {
                    return Err(entry_error(&file, &name, "there is a placeholder already"));
                }
                // Fits: the states were checked above.
                registry.placeholder = BlockState(first as u16);
            }
            let lit_emission = def.lit.as_ref().and_then(|lit| lit.light_emission);
            for offset in 0..count {
                let mut state = props;
                let values = block.values(offset);
                let mut list = block.properties.iter().zip(&values);
                // Before the others, which turn whatever textures the state has.
                if list.any(|(&property, &value)| property == Property::Lit && value == 1) {
                    state.textures = lit_by_id.unwrap_or(state.textures);
                    state.light_emission = lit_emission.unwrap_or(state.light_emission);
                }
                for (&property, &value) in block.properties.iter().zip(&values) {
                    property.apply(value, &mut state);
                }
                registry.props.push(state);
            }
            registry.blocks.push(Block {
                first_state: first as u16,
                ..block
            });
            registry.behaviours.push(None);
            registry.digging.push(def.dig);
            registry.hurts.push(def.hurts);
            if let Some(behaviour) = def.behaviour {
                unresolved.push((id, file, name.clone(), behaviour));
            }
            registry.by_name.insert(name, id);
        }
        // They name other blocks, so all of those have to be there.
        for (id, file, name, behaviour) in unresolved {
            let find = |text: &str| {
                let state = registry.state(text)?;
                Some((registry.block_of(state), state))
            };
            let behaviour = behaviour.resolve(&name, find);
            registry.behaviours[id.index()] =
                Some(behaviour.map_err(|message| entry_error(&file, &name, &message))?);
        }
        Ok((registry, textures))
    }

    /// The state that stands in for a block that a save names and no pack defines. Air if no
    /// pack marks a placeholder.
    pub fn placeholder(&self) -> BlockState {
        self.placeholder
    }

    /// The properties of a state.
    #[inline]
    pub fn props(&self, state: BlockState) -> &StateProps {
        self.props.get(state.index()).unwrap_or(&AIR_PROPS)
    }

    /// What a block does by itself, if anything.
    #[inline]
    pub fn behaviour(&self, state: BlockState) -> Option<&Behaviour> {
        self.behaviours.get(self.block_of(state).index())?.as_ref()
    }

    /// What a block does to a body, if it hurts.
    #[inline]
    pub fn hurts(&self, state: BlockState) -> Option<Hurt> {
        *self.hurts.get(self.block_of(state).index())?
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

    /// The same block with another value of one property, for example the way stairs face when
    /// they are placed. `None` if the block has no such property, or the property no such value.
    pub fn with(&self, state: BlockState, property: Property, value: &str) -> Option<BlockState> {
        let new = property.values().iter().position(|&v| v == value)?;
        let block = self.blocks.get(self.props(state).block.index())?;
        let at = block.properties.iter().position(|&p| p == property)?;
        // How far apart two states lie that differ by one in this property.
        let step: usize = (block.properties[at + 1..].iter())
            .map(|p| p.values().len())
            .product();
        let old = (state.index() - usize::from(block.first_state)) / step % property.values().len();
        // In range: both are states of this block.
        Some(BlockState((state.index() + new * step - old * step) as u16))
    }

    /// What tells the states of a block apart, in the order in which the pack lists it.
    pub fn properties(&self, state: BlockState) -> &[Property] {
        &self.blocks[self.props(state).block.index()].properties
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
