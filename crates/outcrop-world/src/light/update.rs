//! Light around blocks that change.
//!
//! The light that depended on the block goes first, followed to where something else holds it up.
//! From there, and from the block itself, light spreads again.

use std::sync::Arc;

use outcrop_content::BlockRegistry;
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, Direction, LocalPos, MIN_Y, SECTION_VOLUME,
    SECTIONS_PER_COLUMN, SectionPos, WORLD_HEIGHT,
};

use super::{loss, traits};
use crate::{Column, Light, LightSection, Section};

/// The columns that [`LightUpdater`] works on.
pub trait LightWorld {
    /// The column, if it is there and its light is valid. Light neither enters nor leaves any
    /// other: when such a column gets its light, those around it have to be lit again.
    fn column(&self, pos: ColumnPos) -> Option<&Column>;

    /// The same column, to change its light. Only called where [`Self::column`] found one.
    fn column_mut(&mut self, pos: ColumnPos) -> Option<&mut Column>;
}

/// Keeps light right while blocks change. Holds working memory: keep one and use it again.
pub struct LightUpdater {
    /// The sections of the 3×3 columns around the block, in `y`, `z`, `x` order.
    window: Box<[Slot]>,
    /// Which of them are not [`Slot::Unknown`].
    known: Vec<u8>,
    /// Voxels whose light may spread, by level.
    raise: [Vec<Key>; LEVELS],
    /// Voxels that lost their light, and how much they had.
    lower: Vec<(Key, u8)>,
    changed: Vec<SectionPos>,
    /// The voxels to repair, and what they had. Empty between calls.
    places: Vec<(Key, u8)>,
}

const LEVELS: usize = Light::MAX as usize + 1;
const WINDOW: usize = 9 * SECTIONS_PER_COLUMN;

enum Slot {
    /// Not looked at yet.
    Unknown,
    /// Not loaded or not lit.
    Missing,
    Read(Arc<Section>, Arc<LightSection>),
    /// With the light that the world still has.
    Written(Arc<Section>, LightSection, Arc<LightSection>),
}

/// A voxel in the window: `y << 14 | z << 7 | x`, counted from the window's lowest corner.
///
/// `x` and `z` never leave their 7 bits. They start in the middle column, and light goes at most
/// 15 voxels while it is taken away and 14 more while it spreads.
type Key = u32;

const Z_SHIFT: u32 = 7;
const Y_SHIFT: u32 = 14;
const MASK: u32 = (1 << Z_SHIFT) - 1;

#[inline]
const fn slot_of(key: Key) -> usize {
    let (x, y, z) = (key & MASK, key >> Y_SHIFT, key >> Z_SHIFT & MASK);
    ((y >> 5) * 9 + (z >> 5) * 3 + (x >> 5)) as usize
}

#[inline]
const fn local(key: Key) -> LocalPos {
    // Wraps each coordinate to the section.
    LocalPos::new(key, key >> Y_SHIFT, key >> Z_SHIFT)
}

/// The key of a place in the middle column.
fn key_of(middle: ColumnPos, pos: BlockPos) -> Key {
    let origin = middle.offset(-1, -1).section(0).origin();
    let at = |p: i32, o: i32| p.wrapping_sub(o) as u32;
    at(pos.y, MIN_Y) << Y_SHIFT | at(pos.z, origin.z) << Z_SHIFT | at(pos.x, origin.x)
}

/// `None` above and below the world.
#[inline]
const fn step(key: Key, to: Direction) -> Option<Key> {
    Some(match to {
        Direction::Down if key >> Y_SHIFT == 0 => return None,
        Direction::Up if key >> Y_SHIFT == WORLD_HEIGHT as u32 - 1 => return None,
        Direction::Down => key - (1 << Y_SHIFT),
        Direction::Up => key + (1 << Y_SHIFT),
        Direction::North => key - (1 << Z_SHIFT),
        Direction::South => key + (1 << Z_SHIFT),
        Direction::West => key - 1,
        Direction::East => key + 1,
    })
}

impl Default for LightUpdater {
    fn default() -> Self {
        Self {
            window: (0..WINDOW).map(|_| Slot::Unknown).collect(),
            known: Vec::with_capacity(WINDOW),
            raise: Default::default(),
            lower: Vec::new(),
            changed: Vec::new(),
            places: Vec::new(),
        }
    }
}

impl LightUpdater {
    /// Repairs the light after the block at `pos` has changed from `old` to `new`.
    ///
    /// `world` must have the new block already. If several blocks have changed, `world` may have
    /// all of them: the light is right once this was called for each, in any order. It is then
    /// what [`light_column`](super::light_column) gives, provided that all columns within 15
    /// blocks are there.
    pub fn block_changed(
        &mut self,
        world: &mut impl LightWorld,
        blocks: &BlockRegistry,
        pos: BlockPos,
        old: BlockState,
        new: BlockState,
    ) {
        if !pos.in_world() || traits(blocks.props(old)) == traits(blocks.props(new)) {
            return;
        }
        self.blocks_changed(world, blocks, &[pos]);
    }

    /// The same for many places at once, which costs far less than one after the other. Those of
    /// one column should be next to each other.
    pub fn blocks_changed(
        &mut self,
        world: &mut impl LightWorld,
        blocks: &BlockRegistry,
        places: &[BlockPos],
    ) {
        for places in places.chunk_by(|a, b| a.column() == b.column()) {
            let middle = places[0].column();
            let mut work = Work {
                updater: self,
                world,
                blocks,
                middle,
            };
            work.repair::<true>(places);
            work.repair::<false>(places);
            work.finish();
        }
    }

    /// Moves the sections whose light has changed since the last call to `out`, each once, in a
    /// fixed order.
    pub fn take_changed(&mut self, out: &mut Vec<SectionPos>) {
        self.changed
            .sort_unstable_by_key(|pos| (pos.x, pos.z, pos.y));
        self.changed.dedup();
        out.append(&mut self.changed);
    }
}

/// One call of [`LightUpdater::block_changed`]. `SKY` picks the channel.
struct Work<'a, W> {
    updater: &'a mut LightUpdater,
    world: &'a mut W,
    blocks: &'a BlockRegistry,
    middle: ColumnPos,
}

/// What a step into a block with this filter costs.
#[inline]
const fn cost<const SKY: bool>(to: Direction, filter: u8) -> u8 {
    if SKY && filter == 0 && matches!(to, Direction::Down) {
        0
    } else {
        loss(filter)
    }
}

impl<W: LightWorld> Work<'_, W> {
    fn section_pos(&self, slot: usize) -> SectionPos {
        let (x, z) = (slot % 3, slot / 3 % 3);
        self.middle
            .offset(x as i32 - 1, z as i32 - 1)
            .section(slot / 9)
    }

    #[cold]
    fn look(&mut self, slot: usize) {
        let pos = self.section_pos(slot);
        self.updater.window[slot] = match self.world.column(pos.column()) {
            Some(column) => {
                let i = slot / 9;
                Slot::Read(
                    Arc::clone(&column.sections[i]),
                    Arc::clone(&column.light[i]),
                )
            }
            None => Slot::Missing,
        };
        self.updater.known.push(slot as u8);
    }

    #[inline]
    fn slot(&mut self, key: Key) -> &mut Slot {
        let slot = slot_of(key);
        if matches!(self.updater.window[slot], Slot::Unknown) {
            self.look(slot);
        }
        &mut self.updater.window[slot]
    }

    /// `None` where there is no light to work with.
    #[inline]
    fn level<const SKY: bool>(&mut self, key: Key) -> Option<u8> {
        let light = match self.slot(key) {
            Slot::Read(_, light) => light.get(local(key)),
            Slot::Written(_, light, _) => light.get(local(key)),
            Slot::Unknown | Slot::Missing => return None,
        };
        Some(if SKY { light.sky() } else { light.block() })
    }

    /// The level of each neighbour in [`Direction`] order.
    #[inline]
    fn around<const SKY: bool>(&mut self, key: Key) -> [Option<u8>; 6] {
        // Adding one sets a bit above the five of a coordinate in its section if they are all
        // ones, taking one away if they are all zeros: then a neighbour is in another section.
        const ONES: Key = 1 << Y_SHIFT | 1 << Z_SHIFT | 1;
        let inner = key & (31 * ONES);
        let inside = ((inner + ONES) | inner.wrapping_sub(ONES)) & (32 * ONES) == 0;
        if inside {
            let light = match &self.updater.window[slot_of(key)] {
                Slot::Read(_, light) => light.as_dense(),
                Slot::Written(_, light, _) => light.as_dense(),
                Slot::Unknown | Slot::Missing => None,
            };
            if let Some(light) = light {
                let at = local(key).index();
                return [at - 1024, at + 1024, at - 32, at + 32, at - 1, at + 1].map(|i| {
                    let light = Light(light[i & (SECTION_VOLUME - 1)]);
                    Some(if SKY { light.sky() } else { light.block() })
                });
            }
        }
        Direction::ALL.map(|to| self.level::<SKY>(step(key, to)?))
    }

    /// Filter and emission. Only for voxels that have a [`level`](Self::level).
    #[inline]
    fn block(&mut self, key: Key) -> (u8, u8) {
        let state = match self.slot(key) {
            Slot::Read(section, _) | Slot::Written(section, ..) => section.get(local(key)),
            Slot::Unknown | Slot::Missing => BlockState::AIR,
        };
        let props = self.blocks.props(state);
        (props.light_filter, props.light_emission)
    }

    #[inline]
    fn set<const SKY: bool>(&mut self, key: Key, level: u8) {
        let index = slot_of(key);
        if matches!(self.updater.window[index], Slot::Read(..)) {
            self.start_writing(index);
        }
        if let Slot::Written(_, light, _) = &mut self.updater.window[index] {
            let at = local(key);
            let old = light.get(at);
            let new = if SKY {
                Light::new(level, old.block())
            } else {
                Light::new(old.sky(), level)
            };
            light.set(at, new);
        }
    }

    #[cold]
    fn start_writing(&mut self, index: usize) {
        let slot = std::mem::replace(&mut self.updater.window[index], Slot::Missing);
        if let Slot::Read(section, light) = slot {
            self.updater.window[index] = Slot::Written(section, (*light).clone(), light);
        }
    }

    /// Gives the world its new light. Often some was taken away and came back from elsewhere just
    /// as it was. That costs clients nothing.
    fn finish(self) {
        while let Some(index) = self.updater.known.pop() {
            let index = usize::from(index);
            let pos = self.section_pos(index);
            let slot = std::mem::replace(&mut self.updater.window[index], Slot::Unknown);
            let Slot::Written(_, mut light, old) = slot else {
                continue;
            };
            light.compact();
            if light != *old
                && let Some(column) = self.world.column_mut(pos.column())
            {
                column.light[index / 9] = Arc::new(light);
                self.updater.changed.push(pos);
            }
        }
    }

    /// What a voxel has without its neighbours: its own light, or the sky above the world.
    #[inline]
    fn source<const SKY: bool>(key: Key, (filter, emission): (u8, u8)) -> u8 {
        if !SKY {
            emission
        } else if key >> Y_SHIFT == WORLD_HEIGHT as u32 - 1 {
            Light::MAX.saturating_sub(cost::<SKY>(Direction::Down, filter))
        } else {
            0
        }
    }

    /// What the voxel should have, going by its neighbours.
    fn pull<const SKY: bool>(&mut self, key: Key) -> u8 {
        let block = self.block(key);
        let mut best = Self::source::<SKY>(key, block);
        for (from, level) in Direction::ALL.into_iter().zip(self.around::<SKY>(key)) {
            if let Some(level) = level {
                best = best.max(level.saturating_sub(cost::<SKY>(from.opposite(), block.0)));
            }
        }
        best
    }

    /// Light gets weaker with every step, but for sky light that falls. So there is only one way
    /// to light the same blocks in which every voxel has what its neighbours give it, and if no
    /// voxel has more than that, nothing has to be taken away.
    fn repair<const SKY: bool>(&mut self, places: &[BlockPos]) {
        let mut list = std::mem::take(&mut self.updater.places);
        let (mut darker, mut brighter) = (false, false);
        for pos in places.iter().filter(|pos| pos.in_world()) {
            let key = key_of(self.middle, *pos);
            let Some(before) = self.level::<SKY>(key) else {
                continue;
            };
            let level = self.pull::<SKY>(key);
            darker |= level < before;
            brighter |= level > before;
            list.push((key, before));
        }
        if darker {
            // All of them, as what one has may have come from another. Then every light that is
            // left has come through blocks that are as they were.
            for &(key, before) in &list {
                if before > 0 {
                    self.set::<SKY>(key, 0);
                    self.updater.lower.push((key, before));
                }
            }
            self.lower::<SKY>();
        }
        if darker || brighter {
            for &(key, _) in &list {
                let level = self.pull::<SKY>(key);
                self.set::<SKY>(key, level);
                self.updater.raise[usize::from(level)].push(key);
            }
            self.raise::<SKY>();
        }
        list.clear();
        self.updater.places = list;
    }

    /// Takes away all light that came through the voxels in the list, and finds the voxels at the
    /// edge from which light comes back.
    fn lower<const SKY: bool>(&mut self) {
        while let Some((key, had)) = self.updater.lower.pop() {
            for (to, level) in Direction::ALL.into_iter().zip(self.around::<SKY>(key)) {
                let Some(level) = level.filter(|&level| level > 0) else {
                    continue;
                };
                let Some(next) = step(key, to) else { continue };
                let falls = SKY && matches!(to, Direction::Down);
                // Otherwise it is too bright to come from here, and needs no look at the block.
                if level < had || level == had && falls {
                    let block = self.block(next);
                    let source = Self::source::<SKY>(next, block);
                    if level + cost::<SKY>(to, block.0) == had && level > source {
                        self.set::<SKY>(next, source);
                        self.updater.lower.push((next, level));
                        if source > 0 {
                            self.updater.raise[usize::from(source)].push(next);
                        }
                        continue;
                    }
                }
                self.updater.raise[usize::from(level)].push(next);
            }
        }
    }

    /// Spreads light, the brightest first, so that hardly any voxel is set twice.
    fn raise<const SKY: bool>(&mut self) {
        for level in (1..=Light::MAX).rev() {
            while let Some(key) = self.updater.raise[usize::from(level)].pop() {
                // It may have been taken away or raised since.
                if self.level::<SKY>(key) != Some(level) {
                    continue;
                }
                for (to, has) in Direction::ALL.into_iter().zip(self.around::<SKY>(key)) {
                    let Some(has) = has else { continue };
                    let falls = SKY && matches!(to, Direction::Down);
                    // The most that can get there.
                    if has >= level - u8::from(!falls) {
                        continue;
                    }
                    let Some(next) = step(key, to) else { continue };
                    let (filter, _) = self.block(next);
                    let left = level.saturating_sub(cost::<SKY>(to, filter));
                    if left > has {
                        self.set::<SKY>(next, left);
                        self.updater.raise[usize::from(left)].push(next);
                    }
                }
            }
        }
        // Of voxels that ended up dark.
        self.updater.raise[0].clear();
    }
}
