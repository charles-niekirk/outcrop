//! What the values in the tables mean.
//!
//! Every value starts with a version byte. A newer one is [`Error::SaveTooNew`], anything that
//! does not parse [`Error::CorruptSave`], and no length in the bytes is believed before it is
//! checked. The types here are the file format: they change only with their version.
//!
//! Columns are saved without light, which the server makes again from the blocks, and no further
//! than stage `Features`. What was going to happen in them and what lies on the ground is saved
//! with them.

use std::sync::Arc;

use glam::DVec3;
use outcrop_protocol::{
    ARMOUR_SLOTS, HOTBAR_SLOTS, MAIN_SLOTS, PlayerData, PlayerItems, PlayerVitals, WorldMeta,
};
use outcrop_types::{
    BiomeId, BlockPos, BlockState, COLUMN_AREA, ColumnPos, Error, GameMode, ItemStack, MAX_Y,
    MIN_Y, Result, SECTION_VOLUME, SECTIONS_PER_COLUMN, WorldTime, column_index,
};
use outcrop_world::{Column, ColumnStage, Pending, PendingFall, PendingItem, PendingTick, Section};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::names::{BiomeNames, ItemNames, Names};
use crate::store::FORMAT;

/// The version of each kind of value.
struct Versions {
    meta: u8,
    player: u8,
    column: u8,
}

/// What each [`FORMAT`] of the file writes. To give a value a new version, such as to add what a
/// column holds, add a row: that does not build without raising `FORMAT`, and a newer `FORMAT`
/// is what makes an older game refuse the world as a whole. Old versions must still be read.
const VERSIONS: [Versions; FORMAT as usize] = [
    Versions {
        meta: 1,
        player: 1,
        column: 1,
    },
    // What blocks are going to do.
    Versions {
        meta: 1,
        player: 1,
        column: 2,
    },
    // The biomes, as numbers of a table. Before, a column had 0 everywhere, which was no biome.
    Versions {
        meta: 1,
        player: 1,
        column: 3,
    },
    // Items, as numbers of a table: what players carry, and what lies on the ground.
    Versions {
        meta: 1,
        player: 2,
        column: 4,
    },
    // What keeps a player alive.
    Versions {
        meta: 1,
        player: 3,
        column: 4,
    },
];
const NOW: &Versions = &VERSIONS[VERSIONS.len() - 1];
pub(crate) const META_VERSION: u8 = NOW.meta;
pub(crate) const PLAYER_VERSION: u8 = NOW.player;
pub(crate) const COLUMN_VERSION: u8 = NOW.column;

/// The first version of a column that says which biomes it has.
const WITH_BIOMES: u8 = 3;
/// The first version of a column that says what lies in it.
const WITH_ITEMS: u8 = 4;
/// The first version of a player who carries something.
const WITH_INVENTORY: u8 = 2;
/// The first version of a player who says how they are. Those saved before were unhurt.
const WITH_VITALS: u8 = 3;

const COMPRESSION_LEVEL: i32 = 3;

/// The most that a column may take before compression. Sixteen sections of the widest kind, with
/// heights and biomes, are an eighth of this. The rest is for a column in which every single
/// block waits for something.
pub const MAX_COLUMN_BYTES: usize = 8 << 20;

#[derive(Serialize, Deserialize)]
struct ColumnV1 {
    stage: u8,
    /// With the numbers on disk instead of those in memory. `outcrop-world` says how a section is
    /// written; the test `the_first_format_still_reads` notices if that changes.
    sections: [Section; SECTIONS_PER_COLUMN],
    heights: Vec<i16>,
    /// Numbers on disk, see [`WITH_BIOMES`].
    biomes: Vec<u8>,
}

/// Places are counted from the lowest north-western block of the column, by `y`, `z` and `x`.
#[derive(Default, Serialize, Deserialize)]
struct PendingV1 {
    changed: Vec<u32>,
    /// Place, ticks to go, priority.
    ticks: Vec<(u32, u32, u8)>,
    falling: Vec<FallingV1>,
}

#[derive(Serialize, Deserialize)]
struct FallingV1 {
    /// The number on disk.
    state: BlockState,
    position: [f64; 3],
    speed: f64,
}

#[derive(Serialize, Deserialize)]
struct ColumnV2 {
    column: ColumnV1,
    pending: PendingV1,
}

#[derive(Serialize, Deserialize)]
struct ColumnV4 {
    column: ColumnV1,
    pending: PendingV1,
    items: Vec<ItemV1>,
}

/// The number on disk, how many, and the damage.
type StackV1 = (u16, u8, u16);

/// Items on the ground.
#[derive(Serialize, Deserialize)]
struct ItemV1 {
    stack: StackV1,
    position: [f64; 3],
    velocity: [f64; 3],
    /// Ticks until it vanishes.
    left: u32,
}

#[derive(Serialize, Deserialize)]
struct MetaV1 {
    name: String,
    seed: u64,
    time: u64,
    spawn: [f64; 3],
    game_mode: u8,
    generator_version: u32,
}

#[derive(Serialize, Deserialize)]
struct PlayerV1 {
    position: [f64; 3],
    yaw: f32,
    pitch: f32,
    flying: bool,
}

#[derive(Serialize, Deserialize)]
struct PlayerV2 {
    player: PlayerV1,
    hotbar: [Option<StackV1>; HOTBAR_SLOTS],
    main: [Option<StackV1>; MAIN_SLOTS],
    armour: [Option<StackV1>; ARMOUR_SLOTS],
    cursor: Option<StackV1>,
    held: u8,
}

#[derive(Serialize, Deserialize)]
struct PlayerV3 {
    player: PlayerV2,
    health: u8,
    food: u8,
    saturation: f32,
    exhaustion: f32,
    air: u16,
    burning: u16,
    fallen: f32,
}

/// Turns columns into their bytes and back. Reuses its buffers.
pub(crate) struct Codec {
    compressor: zstd::bulk::Compressor<'static>,
    decompressor: zstd::bulk::Decompressor<'static>,
    /// What was decompressed. Never grows beyond [`MAX_COLUMN_BYTES`].
    raw: Vec<u8>,
    blocks: Box<[BlockState; SECTION_VOLUME]>,
}

/// What the numbers in a world mean.
pub(crate) struct Tables {
    pub names: Names,
    pub biomes: BiomeNames,
    pub items: ItemNames,
}

/// A column as it is on disk, with the numbers of the disk.
pub(crate) struct Stored {
    data: ColumnV1,
    pending: PendingV1,
    items: Vec<ItemV1>,
}

impl Codec {
    pub fn new() -> Result<Self> {
        let zstd = |error: std::io::Error| Error::Storage(format!("zstd: {error}"));
        let mut compressor = zstd::bulk::Compressor::new(COMPRESSION_LEVEL).map_err(zstd)?;
        compressor
            .set_parameter(zstd::zstd_safe::CParameter::ChecksumFlag(true))
            .map_err(zstd)?;
        Ok(Self {
            compressor,
            decompressor: zstd::bulk::Decompressor::new().map_err(zstd)?,
            raw: Vec::new(),
            blocks: Box::new([BlockState::AIR; SECTION_VOLUME]),
        })
    }

    pub fn stored(&mut self, column: &Column, tables: &Tables) -> Stored {
        let Tables {
            names,
            biomes,
            items,
        } = tables;
        let sections = std::array::from_fn(|i| self.numbered(&column.sections[i], names));
        let origin = column.pos.section(0).origin();
        let area = || (0..32).flat_map(|z| (0..32).map(move |x| (x, z)));
        let data = ColumnV1 {
            // Light is not saved, so a lit column goes back to the stage before.
            stage: stage_to_disk(column.stage.min(ColumnStage::Features)),
            sections,
            heights: area()
                .map(|(x, z)| column.height(origin.x + x, origin.z + z) as i16)
                .collect(),
            biomes: area()
                .map(|(x, z)| column.biome(origin.x + x, origin.z + z))
                .map(|biome| biomes.number(biome).0)
                .collect(),
        };
        let pending = column.pending.as_deref();
        let on_ground = pending.map_or(&[][..], |pending| &pending.items);
        let on_ground = on_ground.iter().filter_map(|item| {
            Some(ItemV1 {
                stack: stack_to_disk(item.stack, items)?,
                position: item.position.to_array(),
                velocity: item.velocity.to_array(),
                left: item.left,
            })
        });
        let pending = pending.map(|pending| pending_to_disk(column.pos, pending, names));
        Stored {
            data,
            pending: pending.unwrap_or_default(),
            items: on_ground.collect(),
        }
    }

    pub fn encode_stored(&mut self, stored: Stored) -> Result<Vec<u8>> {
        let raw = serialize(&ColumnV4 {
            column: stored.data,
            pending: stored.pending,
            items: stored.items,
        })?;
        let frame = self
            .compressor
            .compress(&raw)
            .map_err(|error| Error::Storage(format!("zstd: {error}")))?;
        let mut value = Vec::with_capacity(1 + frame.len());
        value.push(COLUMN_VERSION);
        value.extend_from_slice(&frame);
        Ok(value)
    }

    /// Reads the bytes of a column, leaving the numbers of the disk.
    pub fn read_column(&mut self, value: &[u8]) -> Result<Stored> {
        let (version, frame) = versioned(value, COLUMN_VERSION, "a column")?;
        self.raw.clear();
        self.raw.reserve(MAX_COLUMN_BYTES);
        // Writes no more than fits, however much the frame claims to hold.
        self.decompressor
            .decompress_to_buffer(frame, &mut self.raw)
            .map_err(|error| corrupt(format!("a column cannot be decompressed: {error}")))?;
        let (mut data, pending, items) = if version >= WITH_ITEMS {
            let column: ColumnV4 = deserialize(&self.raw, "a column")?;
            (column.column, column.pending, column.items)
        } else if version > 1 {
            let ColumnV2 { column, pending } = deserialize(&self.raw, "a column")?;
            (column, pending, Vec::new())
        } else {
            let column: ColumnV1 = deserialize(&self.raw, "a column")?;
            (column, PendingV1::default(), Vec::new())
        };
        if data.heights.len() != COLUMN_AREA || data.biomes.len() != COLUMN_AREA {
            return Err(corrupt("a column has heights or biomes of the wrong size"));
        }
        if version < WITH_BIOMES {
            data.biomes.fill(BiomeId::UNKNOWN.0);
        }
        Ok(Stored {
            data,
            pending,
            items,
        })
    }

    /// Biomes that nobody has said, or that the content lacks, are [`BiomeId::UNKNOWN`].
    pub fn decode_column(
        &mut self,
        pos: ColumnPos,
        value: &[u8],
        tables: &Tables,
    ) -> Result<Column> {
        let Tables {
            names,
            biomes,
            items,
        } = tables;
        let stored = self.read_column(value)?;
        let data = stored.data;
        let mut column = Column::empty(pos);
        let mut pending = pending_from_disk(pos, stored.pending, names)?;
        let on_ground = stored.items.into_iter();
        pending.items = on_ground
            .map(|item| item_from_disk(pos, &item, items))
            .collect::<Result<_>>()?;
        column.pending = (!pending.is_empty()).then(|| Arc::new(pending));
        column.stage = stage_from_disk(data.stage)?;
        for (out, section) in column.sections.iter_mut().zip(data.sections) {
            *out = Arc::new(self.named(section, names)?);
        }
        column.heights_mut().copy_from_slice(&data.heights);
        for (out, number) in column.biomes_mut().iter_mut().zip(data.biomes) {
            let biome = biomes.biome(BiomeId(number));
            let missing = || corrupt("a column has a biome that the world has no name for");
            *out = biome.ok_or_else(missing)?;
        }
        // Saved heights are those of the content that wrote them.
        if !names.is_identity() {
            column.recompute_heights(|state| names.blocks_sky(state));
        }
        Ok(column)
    }

    /// A column is saved over one that the content lacks something of: keeps what `old` holds
    /// wherever `new` still has its stand-in in that place.
    pub fn keep_inexact(
        &mut self,
        new: &mut Stored,
        old: &Stored,
        Tables { names, biomes, .. }: &Tables,
    ) {
        for (new, &old) in new.data.biomes.iter_mut().zip(&old.data.biomes) {
            // Nothing in the game changes biomes: what is there now is what the generator said
            // instead.
            if biomes.is_missing(BiomeId(old)) {
                *new = old;
            }
        }
        let mut before = Box::new([BlockState::AIR; SECTION_VOLUME]);
        for (new, old) in new.data.sections.iter_mut().zip(&old.data.sections) {
            old.copy_to(&mut before);
            if !before
                .iter()
                .any(|&number| names.stand_in(number).is_some())
            {
                continue;
            }
            new.copy_to(&mut self.blocks);
            let mut kept = false;
            for (block, &old) in self.blocks.iter_mut().zip(before.iter()) {
                if names.stand_in(old) == Some(*block) {
                    *block = old;
                    kept = true;
                }
            }
            if kept {
                *new = Section::from_blocks(&self.blocks);
            }
        }
    }

    fn numbered(&mut self, section: &Section, names: &Names) -> Section {
        if let Some(state) = section.as_uniform() {
            return Section::uniform(names.number(state));
        }
        if names.is_identity() {
            // Drops states that edits have left behind in the palette.
            let mut section = section.clone();
            section.compact();
            return section;
        }
        section.copy_to(&mut self.blocks);
        self.blocks
            .iter_mut()
            .for_each(|block| *block = names.number(*block));
        Section::from_blocks(&self.blocks)
    }

    fn named(&mut self, section: Section, names: &Names) -> Result<Section> {
        let missing = || corrupt("a column has a block number that the world has no name for");
        if let Some(number) = section.as_uniform() {
            return names
                .state(number)
                .map(Section::uniform)
                .ok_or_else(missing);
        }
        section.copy_to(&mut self.blocks);
        for block in self.blocks.iter_mut() {
            *block = names.state(*block).ok_or_else(missing)?;
        }
        Ok(if names.is_identity() {
            section
        } else {
            Section::from_blocks(&self.blocks)
        })
    }
}

pub(crate) fn encode_meta(meta: &WorldMeta) -> Result<Vec<u8>> {
    let WorldMeta {
        name,
        seed,
        time,
        spawn,
        game_mode,
        generator_version,
    } = meta;
    let game_mode = match game_mode {
        GameMode::Survival => 0,
        GameMode::Creative => 1,
        other => {
            return Err(Error::Storage(format!(
                "cannot save the game mode {other:?}"
            )));
        }
    };
    versioned_value(
        META_VERSION,
        &MetaV1 {
            name: name.clone(),
            seed: *seed,
            time: time.0,
            spawn: spawn.to_array(),
            game_mode,
            generator_version: *generator_version,
        },
    )
}

pub(crate) fn decode_meta(value: &[u8]) -> Result<WorldMeta> {
    let data: MetaV1 = deserialize(
        versioned(value, META_VERSION, "the world's metadata")?.1,
        "the world's metadata",
    )?;
    let game_mode = match data.game_mode {
        0 => GameMode::Survival,
        1 => GameMode::Creative,
        other => return Err(corrupt(format!("there is no game mode {other}"))),
    };
    let spawn = DVec3::from_array(data.spawn);
    if !spawn.is_finite() {
        return Err(corrupt("the place to start is no number"));
    }
    Ok(WorldMeta {
        name: data.name,
        seed: data.seed,
        time: WorldTime(data.time),
        spawn,
        game_mode,
        generator_version: data.generator_version,
    })
}

pub(crate) fn encode_player(player: &PlayerData, items: &ItemNames) -> Result<Vec<u8>> {
    let on_disk = |stack: Option<ItemStack>| stack_to_disk(stack?, items);
    let carrying = PlayerV2 {
        player: PlayerV1 {
            position: player.position.to_array(),
            yaw: player.yaw,
            pitch: player.pitch,
            flying: player.flying,
        },
        hotbar: player.items.hotbar.map(on_disk),
        main: player.items.main.map(on_disk),
        armour: player.items.armour.map(on_disk),
        cursor: on_disk(player.items.cursor),
        held: player.held,
    };
    let vitals = player.vitals;
    versioned_value(
        PLAYER_VERSION,
        &PlayerV3 {
            player: carrying,
            health: vitals.health,
            food: vitals.food,
            saturation: vitals.saturation,
            exhaustion: vitals.exhaustion,
            air: vitals.air,
            burning: vitals.burning,
            fallen: vitals.fallen,
        },
    )
}

/// An item that is neither of the content nor of this world cannot be in the game.
fn stack_to_disk(stack: ItemStack, items: &ItemNames) -> Option<StackV1> {
    Some((items.number(stack.item)?, stack.count.get(), stack.damage))
}

/// An empty stack is none.
fn stack_from_disk((item, count, damage): StackV1, items: &ItemNames) -> Result<Option<ItemStack>> {
    let item = items.item(item);
    let item =
        item.ok_or_else(|| corrupt("an item has a number that the world has no name for"))?;
    Ok(ItemStack::new(item, count).map(|stack| ItemStack { damage, ..stack }))
}

fn slots_from_disk<const N: usize>(
    slots: [Option<StackV1>; N],
    items: &ItemNames,
) -> Result<[Option<ItemStack>; N]> {
    let mut stacks = [None; N];
    for (stack, slot) in stacks.iter_mut().zip(slots) {
        if let Some(slot) = slot {
            *stack = stack_from_disk(slot, items)?;
        }
    }
    Ok(stacks)
}

fn item_from_disk(column: ColumnPos, item: &ItemV1, items: &ItemNames) -> Result<PendingItem> {
    let position = DVec3::from_array(item.position);
    let velocity = DVec3::from_array(item.velocity);
    // At any height, as those who fly throw things from above the world.
    let is_somewhere = position.is_finite()
        && velocity.is_finite()
        && BlockPos::containing(position).column() == column;
    if !is_somewhere {
        return Err(corrupt("an item lies outside of its column"));
    }
    let stack = stack_from_disk(item.stack, items)?;
    Ok(PendingItem {
        stack: stack.ok_or_else(|| corrupt("nothing lies somewhere"))?,
        position,
        velocity,
        left: item.left,
    })
}

pub(crate) fn decode_player(value: &[u8], names: &ItemNames) -> Result<PlayerData> {
    let (version, bytes) = versioned(value, PLAYER_VERSION, "a player")?;
    let (data, vitals) = if version < WITH_VITALS {
        (None, PlayerVitals::default())
    } else {
        let data: PlayerV3 = deserialize(bytes, "a player")?;
        // The server puts right what is out of range.
        let vitals = PlayerVitals {
            health: data.health,
            food: data.food,
            saturation: data.saturation,
            exhaustion: data.exhaustion,
            air: data.air,
            burning: data.burning,
            fallen: data.fallen,
        };
        (Some(data.player), vitals)
    };
    let (data, items, held) = if version < WITH_INVENTORY {
        let data: PlayerV1 = deserialize(bytes, "a player")?;
        (data, PlayerItems::default(), 0)
    } else {
        let data: PlayerV2 = match data {
            Some(data) => data,
            None => deserialize(bytes, "a player")?,
        };
        let cursor = data.cursor.map(|stack| stack_from_disk(stack, names));
        let items = PlayerItems {
            hotbar: slots_from_disk(data.hotbar, names)?,
            main: slots_from_disk(data.main, names)?,
            armour: slots_from_disk(data.armour, names)?,
            cursor: cursor.transpose()?.flatten(),
        };
        (data.player, items, data.held)
    };
    let position = DVec3::from_array(data.position);
    if !(position.is_finite() && data.yaw.is_finite() && data.pitch.is_finite()) {
        return Err(corrupt("a player is nowhere"));
    }
    let mut player = PlayerData::new(position, data.yaw, data.pitch);
    player.flying = data.flying;
    player.items = items;
    player.held = held;
    player.vitals = vitals;
    Ok(player)
}

/// How many blocks a column has.
const COLUMN_VOLUME: usize = SECTIONS_PER_COLUMN * SECTION_VOLUME;

fn place_to_disk(pos: BlockPos) -> u32 {
    ((pos.y - MIN_Y) as usize * COLUMN_AREA + column_index(pos.x, pos.z)) as u32
}

fn place_from_disk(column: ColumnPos, place: u32) -> Result<BlockPos> {
    let place = place as usize;
    if place >= COLUMN_VOLUME {
        return Err(corrupt("a column has something pending outside of it"));
    }
    let origin = column.section(0).origin();
    let (y, z, x) = (place / COLUMN_AREA, place / 32 % 32, place % 32);
    Ok(BlockPos::new(
        origin.x + x as i32,
        MIN_Y + y as i32,
        origin.z + z as i32,
    ))
}

fn pending_to_disk(column: ColumnPos, pending: &Pending, names: &Names) -> PendingV1 {
    let belongs = |pos: &BlockPos| pos.in_world() && pos.column() == column;
    let places = pending.changed.iter().filter(|pos| belongs(pos));
    let ticks = pending.ticks.iter().filter(|tick| belongs(&tick.pos));
    PendingV1 {
        changed: places.map(|&pos| place_to_disk(pos)).collect(),
        ticks: ticks
            .map(|tick| (place_to_disk(tick.pos), tick.delay, tick.priority))
            .collect(),
        falling: (pending.falling.iter())
            .map(|fall| FallingV1 {
                state: names.number(fall.state),
                position: fall.position.to_array(),
                speed: fall.speed,
            })
            .collect(),
    }
}

fn pending_from_disk(column: ColumnPos, pending: PendingV1, names: &Names) -> Result<Pending> {
    let place = |place| place_from_disk(column, place);
    let fall = |fall: FallingV1| {
        let position = DVec3::from_array(fall.position);
        // Physics may leave a body a hair below the floor of the world, and landing forgives this.
        let heights = f64::from(MIN_Y) - 0.25..f64::from(MAX_Y);
        let is_somewhere = position.is_finite()
            && fall.speed.is_finite()
            && heights.contains(&position.y)
            && BlockPos::containing(position).column() == column;
        if !is_somewhere {
            return Err(corrupt("a block falls outside of its column"));
        }
        let state = names.state(fall.state);
        Ok(PendingFall {
            state: state.ok_or_else(|| corrupt("a falling block has no name"))?,
            position,
            // Nothing that falls rises.
            speed: fall.speed.min(0.0),
        })
    };
    let tick = |(at, delay, priority)| {
        Ok(PendingTick {
            pos: place(at)?,
            delay,
            priority,
        })
    };
    Ok(Pending {
        changed: pending
            .changed
            .into_iter()
            .map(place)
            .collect::<Result<_>>()?,
        ticks: pending.ticks.into_iter().map(tick).collect::<Result<_>>()?,
        falling: pending
            .falling
            .into_iter()
            .map(fall)
            .collect::<Result<_>>()?,
        items: Vec::new(),
    })
}

fn stage_to_disk(stage: ColumnStage) -> u8 {
    match stage {
        ColumnStage::Empty => 0,
        ColumnStage::Terrain => 1,
        ColumnStage::Features | ColumnStage::Lit => 2,
    }
}

fn stage_from_disk(stage: u8) -> Result<ColumnStage> {
    match stage {
        0 => Ok(ColumnStage::Empty),
        1 => Ok(ColumnStage::Terrain),
        2 => Ok(ColumnStage::Features),
        other => Err(corrupt(format!("there is no column stage {other}"))),
    }
}

fn versioned_value(version: u8, data: &impl Serialize) -> Result<Vec<u8>> {
    let mut value = vec![version];
    value.extend(serialize(data)?);
    Ok(value)
}

/// The version, from 1 to `supported`, and the bytes after it.
fn versioned<'a>(value: &'a [u8], supported: u8, what: &str) -> Result<(u8, &'a [u8])> {
    match value.split_first() {
        Some((&version, rest)) if (1..=supported).contains(&version) => Ok((version, rest)),
        Some((&version, _)) if version > supported => Err(Error::SaveTooNew {
            found: version.into(),
            supported: supported.into(),
        }),
        _ => Err(corrupt(format!("{what} has no version"))),
    }
}

fn serialize(data: &impl Serialize) -> Result<Vec<u8>> {
    postcard::to_stdvec(data).map_err(|error| Error::Storage(format!("cannot encode: {error}")))
}

/// All of `bytes` has to be used.
fn deserialize<T: DeserializeOwned>(bytes: &[u8], what: &str) -> Result<T> {
    match postcard::take_from_bytes(bytes) {
        Ok((value, [])) => Ok(value),
        Ok(_) => Err(corrupt(format!("{what} is followed by more bytes"))),
        Err(error) => Err(corrupt(format!("{what} does not parse: {error}"))),
    }
}

pub(crate) fn corrupt(message: impl Into<String>) -> Error {
    Error::CorruptSave(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Worlds of these formats are out there. To change what is written, add a row.
    #[test]
    fn a_published_format_does_not_change() {
        let rows = VERSIONS.map(|v| (v.meta, v.player, v.column));
        let published = [(1, 1, 1), (1, 1, 2), (1, 1, 3), (1, 2, 4), (1, 3, 4)];
        assert_eq!(rows, published);
    }
}
