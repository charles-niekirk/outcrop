//! Items that lie on the ground.
//!
//! They fall, come to rest, join others like them, go to players who have room for them, and
//! vanish after a while. Each belongs to the column that it is in, and is put away and saved with
//! that. They never leave the loaded part of the world, as what is not loaded holds them.
//!
//! Most of them lie still most of the time, so clients only hear of those that change.

use std::sync::Arc;

use bevy_ecs::prelude::*;
use glam::DVec3;
use outcrop_content::{BlockRegistry, Content, Dice, ItemRegistry, ToolProps, harvests};
use outcrop_physics::{Aabb, Body, BodyState, MoveIntent, Voxels, move_box, step};
use outcrop_protocol::{DroppedItem, DroppedItems, ServerMsg};
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, EntityId, ItemId, ItemStack, TICK_SECONDS, TICKS_PER_SECOND,
};
use outcrop_world::PendingItem;
use rustc_hash::FxHashMap;

use super::{Carrier, more};
use crate::chunks::Chunks;
use crate::player_move::Blocks;
use crate::session::{Client, Pose};
use crate::survival::Dead;
use crate::view::View;

/// How long items lie before they vanish: 5 minutes.
const LIFETIME: u32 = 5 * 60 * TICKS_PER_SECOND;
/// Nobody gets what has just come out of a block before it was seen.
const WAIT: u32 = TICKS_PER_SECOND / 2;
/// Whoever throws something does not want it right back.
const WAIT_THROWN: u32 = 2 * TICKS_PER_SECOND;
/// Items this close to the middle of a player are drawn to them.
const PULL_REACH: f64 = 2.0;
/// How far they come in a tick.
const PULL: f64 = 0.35;
/// They are taken once they touch the player, or almost.
const GRAB: f64 = 0.2;
/// Those that lie still only look every so often whether what they lie on is still there.
const LOOK_EVERY: u32 = 4;
/// How often items look for others to join, in ticks.
const JOIN_EVERY: u32 = 10;
/// How far they look.
const JOIN_REACH: f64 = 0.7;
/// Blocks per second. The air soon slows them down, and they have to land out of [`PULL_REACH`], or
/// everything would come straight back.
const THROW_SPEED: f64 = 12.0;
/// On top of that, upwards.
const THROW_LIFT: f64 = 2.0;
/// This many lie in one column at most, so that looking for others to join stays cheap and the
/// column can be saved. Nobody can throw anything into a full one, and nothing slides into it. A
/// block that is broken there takes the place of what would have vanished first.
const MOST_IN_COLUMN: usize = 256;
/// Clients hear nothing new of items while they have this many unread messages. What they have
/// missed they are told later.
const UNREAD: usize = 64;

const BODY: Body = Body {
    width: 0.25,
    height: 0.25,
    step_height: 0.0,
    walk_speed: 0.0,
    sprint_speed: 0.0,
    sneak_speed: 0.0,
    jump_height: 0.0,
    drifts: false,
};

struct Dropped {
    id: EntityId,
    stack: ItemStack,
    body: BodyState,
    /// Ticks until it vanishes.
    left: u32,
    /// Ticks until somebody may take it.
    wait: u32,
    still: bool,
    /// Counts up with everything that a client has to hear of.
    version: u32,
}

impl Dropped {
    fn column(&self) -> ColumnPos {
        BlockPos::containing(self.body.position).column()
    }
}

/// All items on the ground of the loaded world.
#[derive(Default)]
pub(crate) struct Ground {
    /// By id, as new ones only come to the end.
    items: Vec<Dropped>,
    /// For what broken blocks leave.
    dice: Dice,
    /// The last id that was given away.
    last: u64,
    clock: u32,
    /// Where items are along x, and which. Empty between ticks.
    order: Vec<(f64, usize)>,
}

impl Ground {
    /// The drops to come follow from this.
    pub fn seed(&mut self, seed: u64) {
        self.dice = Dice::new(seed);
    }

    fn put(&mut self, item: PendingItem, wait: u32) {
        self.last += 1;
        let mut body = BodyState::new(BODY, item.position);
        body.velocity = item.velocity;
        self.items.push(Dropped {
            id: EntityId(self.last),
            stack: item.stack,
            body,
            left: item.left,
            wait,
            still: false,
            version: 0,
        });
    }

    /// How many stacks lie in a column.
    fn count_in(&self, pos: ColumnPos) -> usize {
        self.columns().filter(|column| *column == pos).count()
    }

    /// Makes sure that one more can lie in a column.
    fn make_room(&mut self, pos: ColumnPos) {
        if self.count_in(pos) >= MOST_IN_COLUMN {
            let there = self.items.iter().enumerate();
            let there = there.filter(|(_, item)| item.column() == pos);
            if let Some((first, _)) = there.min_by_key(|(_, item)| item.left) {
                self.items.remove(first);
            }
        }
    }

    /// A column has come back with these.
    pub fn load(&mut self, items: &[PendingItem]) {
        for &item in items {
            self.put(item, 0);
        }
    }

    /// Puts an item that has just moved back to where it was, `before` in `column`, if it has come
    /// into another column that is full. Then it falls on this side.
    fn keep_out(&mut self, i: usize, before: DVec3, column: ColumnPos) {
        let now = self.items[i].column();
        // It counts there already.
        if now != column && self.count_in(now) > MOST_IN_COLUMN {
            let body = &mut self.items[i].body;
            body.position = before;
            (body.velocity.x, body.velocity.z) = (0.0, 0.0);
        }
    }

    /// The items of a column, to go with it.
    pub fn in_column(&self, pos: ColumnPos) -> impl Iterator<Item = PendingItem> {
        (self.items.iter())
            .filter(move |item| item.column() == pos)
            .map(|item| PendingItem {
                stack: item.stack,
                position: item.body.position,
                velocity: item.body.velocity,
                left: item.left,
            })
    }

    /// The columns that have any, some more than once.
    pub fn columns(&self) -> impl Iterator<Item = ColumnPos> {
        self.items.iter().map(Dropped::column)
    }

    /// Forgets the items of a column. [`Self::in_column`] says what goes with it.
    pub fn put_away(&mut self, pos: ColumnPos) {
        self.items.retain(|item| item.column() != pos);
    }

    pub fn stacks(&self) -> impl Iterator<Item = ItemStack> {
        self.items.iter().map(|item| item.stack)
    }

    /// How many items there are, counting each of a stack.
    pub fn count(&self, stack: impl Fn(ItemStack) -> bool) -> u64 {
        let found = self.items.iter().filter(|item| stack(item.stack));
        found.map(|item| u64::from(item.stack.count.get())).sum()
    }

    /// Joins items that lie close to each other, as far as one stack holds them. `most` says how
    /// many that are, if anything is known about the item.
    fn join(&mut self, most: impl Fn(ItemId) -> Option<u8>) {
        let Self {
            items: all, order, ..
        } = self;
        order.extend(
            all.iter()
                .enumerate()
                .map(|(i, item)| (item.body.position.x, i)),
        );
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (n, &(x, i)) in order.iter().enumerate() {
            let near = order[n + 1..].iter();
            for &(_, j) in near.take_while(|(other, _)| other - x < JOIN_REACH) {
                // The older one stays.
                let (first, second) = (i.min(j), i.max(j));
                let (start, end) = all.split_at_mut(second);
                let (first, second) = (&mut start[first], &mut end[0]);
                let way = (first.body.position - second.body.position).abs();
                let count = (first.stack.count.get()).checked_add(second.stack.count.get());
                let fits = |stack: ItemStack| {
                    count.is_some_and(|count| most(stack.item).is_some_and(|most| count <= most))
                };
                if first.left == 0
                    || second.left == 0
                    || way.y >= JOIN_REACH
                    || way.z >= JOIN_REACH
                    || (first.stack.item, first.stack.damage)
                        != (second.stack.item, second.stack.damage)
                    || !fits(first.stack)
                {
                    continue;
                }
                if let Some(stack) = more(Some(first.stack), first.stack, second.stack.count.get())
                {
                    first.stack = stack;
                    first.left = first.left.max(second.left);
                    first.wait = first.wait.max(second.wait);
                    first.version += 1;
                    second.left = 0;
                }
            }
        }
        order.clear();
        all.retain(|item| item.left > 0);
    }
}

impl Chunks {
    /// Puts what a block leaves behind that broke by itself, or that was built over, where it was,
    /// in a column that is loaded.
    pub fn drop_loot(&mut self, content: &Content, pos: BlockPos, state: BlockState) {
        self.spill(content, pos, state, None);
    }

    /// The same for a block that a player has dug with `tool`, `None` for the hand. Nothing comes
    /// of it if the tool is not good enough for the block.
    pub fn drop_mined(
        &mut self,
        content: &Content,
        pos: BlockPos,
        state: BlockState,
        tool: Option<&ToolProps>,
    ) {
        if harvests(content.blocks.digging(state), tool) {
            self.spill(content, pos, state, tool);
        }
    }

    fn spill(
        &mut self,
        content: &Content,
        pos: BlockPos,
        state: BlockState,
        tool: Option<&ToolProps>,
    ) {
        let block = content.blocks.block_of(state);
        let mut dice = self.updates.items.dice;
        (content.loot).draw(block, tool, &mut dice, |stack| self.lay(pos, stack));
        self.updates.items.dice = dice;
    }

    /// Lets an item come out of the block that was at `pos`.
    fn lay(&mut self, pos: BlockPos, stack: ItemStack) {
        // A little hop to some side. Which one follows from the number, so that a run is like
        // the one before.
        let dice = (self.updates.items.last + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let part = |shift: u32| f64::from((dice >> shift) as u8) / 255.0 * 2.0 - 1.0;
        let item = PendingItem {
            stack,
            position: pos.min_corner() + DVec3::new(0.5, 0.3, 0.5),
            velocity: DVec3::new(part(40), 2.5, part(52)),
            left: LIFETIME,
        };
        self.updates.items.make_room(pos.column());
        self.updates.items.put(item, WAIT);
    }

    /// Whether anything can be thrown there.
    pub fn has_ground(&self, pose: &Pose) -> bool {
        let column = BlockPos::containing(pose.position).column();
        self.get(column).is_some() && self.updates.items.count_in(column) < MOST_IN_COLUMN
    }

    /// Has a player throw something the way they look. Returns it if there is nowhere to go.
    pub fn throw(&mut self, stack: ItemStack, pose: &Pose) -> Option<ItemStack> {
        if !self.has_ground(pose) {
            return Some(stack);
        }
        let (sin, cos) = f64::from(pose.yaw).sin_cos();
        let (up, level) = f64::from(pose.pitch).sin_cos();
        let item = PendingItem {
            stack,
            position: pose.position + DVec3::Y * (outcrop_physics::EYE_HEIGHT - 0.3),
            velocity: (DVec3::new(sin * level, up, -cos * level) * THROW_SPEED)
                + DVec3::Y * THROW_LIFT,
            left: LIFETIME,
        };
        self.updates.items.put(item, WAIT_THROWN);
        None
    }
}

/// Moves items on and gives them to players.
pub(crate) fn update(
    mut chunks: ResMut<Chunks>,
    content: Res<Blocks>,
    mut players: Query<(&Pose, &mut Carrier), Without<Dead>>,
) {
    if chunks.updates.items.items.is_empty() {
        return;
    }
    let (blocks, items) = (&content.0.blocks, &content.0.items);
    // Taken out, as they look at the world.
    let mut ground = std::mem::take(&mut chunks.updates.items);
    ground.clock = ground.clock.wrapping_add(1);
    for i in 0..ground.items.len() {
        let item = &mut ground.items[i];
        // Nobody can see or have what the packs do not know. It waits for them to know it again.
        if items.get(item.stack.item).is_none() {
            continue;
        }
        item.left = item.left.saturating_sub(1);
        item.wait = item.wait.saturating_sub(1);
        if item.left == 0 {
            continue;
        }
        let (before, column) = (item.body.position, item.column());
        if item.wait == 0 && be_drawn(item, &chunks, blocks, items, &mut players) {
            ground.keep_out(i, before, column);
            continue;
        }
        let looks = ground
            .clock
            .wrapping_add(item.id.0 as u32)
            .is_multiple_of(LOOK_EVERY);
        if item.still && !looks {
            continue;
        }
        let voxels = Voxels::new(blocks, |pos| Some(chunks.get(pos.column())?.get(pos)));
        step(
            &mut item.body,
            &MoveIntent::default(),
            &voxels,
            TICK_SECONDS,
        );
        item.still = item.body.on_ground && item.body.velocity == DVec3::ZERO;
        if item.body.position != before {
            item.version += 1;
        }
        ground.keep_out(i, before, column);
    }
    ground.items.retain(|item| item.left > 0);
    if ground.clock.is_multiple_of(JOIN_EVERY) {
        ground.join(|item| Some(items.get(item)?.max_stack.get()));
    }
    chunks.updates.items = ground;
}

/// Lets the nearest player with room have the item, or draws it towards them. Returns false if
/// there is no such player.
fn be_drawn(
    item: &mut Dropped,
    chunks: &Chunks,
    blocks: &BlockRegistry,
    items: &ItemRegistry,
    players: &mut Query<(&Pose, &mut Carrier), Without<Dead>>,
) -> bool {
    let middle = |pose: &Pose| pose.position + DVec3::Y * (Body::PLAYER.height / 2.0);
    let here = item.body.position;
    let nearest = players
        .iter_mut()
        .map(|(pose, carrier)| (middle(pose), pose.position, carrier))
        .filter(|(middle, _, carrier)| {
            middle.distance_squared(here) <= PULL_REACH * PULL_REACH
                && carrier.inventory.has_room_for(item.stack, items)
        })
        .min_by(|(a, ..), (b, ..)| (a.distance_squared(here)).total_cmp(&b.distance_squared(here)));
    let Some((middle, feet, mut carrier)) = nearest else {
        return false;
    };
    item.version += 1;
    item.still = false;
    let near = Body::PLAYER.bounds(feet);
    let near = Aabb::new(near.min - GRAB, near.max + GRAB);
    let area = item.body.bounds();
    if area.min.cmple(near.max).all() && area.max.cmpge(near.min).all() {
        match carrier.inventory.add(item.stack, items) {
            Some(left) => item.stack = left,
            None => item.left = 0,
        }
        return true;
    }
    let way = (middle - here).normalize_or_zero() * PULL;
    let voxels = Voxels::new(blocks, |pos| Some(chunks.get(pos.column())?.get(pos)));
    item.body.position += move_box(&voxels, area, way).delta;
    item.body.velocity = DVec3::ZERO;
    item.body.on_ground = false;
    true
}

/// The items that a client knows of.
#[derive(Component, Default)]
pub(crate) struct SeenItems {
    /// With the version that it was told.
    known: FxHashMap<EntityId, u32>,
    /// The last two messages. The client has the newer one until it gets the next.
    lists: [Option<Arc<DroppedItems>>; 2],
}

/// Tells everyone what has changed about the items where they can see them.
pub(crate) fn send(chunks: Res<Chunks>, mut players: Query<(&mut Client, &View, &mut SeenItems)>) {
    let all = &chunks.updates.items.items;
    for (mut client, view, mut seen) in &mut players {
        // Most of the time there is nothing to say.
        if (all.is_empty() && seen.known.is_empty()) || client.unread() >= UNREAD {
            continue;
        }
        let SeenItems { known, lists } = &mut *seen;
        // The older of the two, unless the client still has that too.
        lists.swap(0, 1);
        let mut list = lists[0].take().unwrap_or_default();
        if Arc::get_mut(&mut list).is_none() {
            list = Arc::default();
        }
        let news = Arc::make_mut(&mut list);
        news.seen.clear();
        news.gone.clear();
        for item in all {
            let id = item.id;
            if view.has(item.column()) && known.get(&id) != Some(&item.version) {
                news.seen.push(DroppedItem {
                    id,
                    stack: item.stack,
                    position: item.body.position,
                });
            }
        }
        news.gone.extend(known.keys().copied().filter(|id| {
            let there = all.binary_search_by_key(id, |item| item.id);
            !there.is_ok_and(|i| view.has(all[i].column()))
        }));
        let any = !news.seen.is_empty() || !news.gone.is_empty();
        if any
            && client
                .send(ServerMsg::DroppedItems(Arc::clone(&list)))
                .is_ok()
        {
            for id in &list.gone {
                known.remove(id);
            }
            for item in &list.seen {
                if let Ok(i) = all.binary_search_by_key(&item.id, |item| item.id) {
                    known.insert(item.id, all[i].version);
                }
            }
        }
        lists[0] = Some(list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lying(stacks: &[(u16, u8, u16)]) -> Ground {
        let mut ground = Ground::default();
        for &(item, count, damage) in stacks {
            let mut stack = ItemStack::new(ItemId(item), count).unwrap();
            stack.damage = damage;
            let item = PendingItem {
                stack,
                position: DVec3::new(0.5, 64.0, 0.5),
                velocity: DVec3::ZERO,
                left: LIFETIME,
            };
            ground.put(item, 0);
        }
        ground
    }

    fn left(ground: &Ground) -> Vec<(u16, u8, u16)> {
        let stacks = ground.stacks();
        let stacks = stacks.map(|stack| (stack.item.0, stack.count.get(), stack.damage));
        stacks.collect()
    }

    #[test]
    fn stacks_join_up_to_the_most_that_a_count_can_be() {
        let mut ground = lying(&[(1, 200, 0), (1, 100, 0), (1, 55, 0)]);
        ground.join(|_| Some(255));
        assert_eq!(left(&ground), [(1, 255, 0), (1, 100, 0)]);
    }

    #[test]
    fn only_what_is_alike_and_known_joins() {
        let stacks = [
            (1, 2, 0),
            (1, 3, 5),
            (2, 4, 0),
            (3, 1, 0),
            (1, 6, 5),
            (3, 1, 0),
        ];
        let mut ground = lying(&stacks);
        ground.join(|item| (item != ItemId(3)).then_some(64));
        let expected = [(1, 2, 0), (1, 9, 5), (2, 4, 0), (3, 1, 0), (3, 1, 0)];
        assert_eq!(left(&ground), expected);
    }
}
