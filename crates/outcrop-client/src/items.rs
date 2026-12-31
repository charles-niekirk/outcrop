//! Items on the ground, as they are drawn between the server's ticks.

use glam::DVec3;
use outcrop_protocol::DroppedItems;
use outcrop_render::LyingItem;
use outcrop_types::{EntityId, ItemStack, TICK_SECONDS};
use rustc_hash::FxHashMap;

use crate::ClientWorld;
use crate::falling::light;

/// How fast they turn, in radians a second.
const TURN: f64 = 1.2;
/// How far they go up and down above the ground, in blocks, and how often in a second.
const HOVER: f64 = 0.05;
const HOVER_RATE: f64 = 0.4;

/// What the server said last of those in sight.
#[derive(Debug, Default)]
pub(crate) struct Lying {
    items: FxHashMap<EntityId, Item>,
    /// Seconds since the beginning, for how they turn.
    time: f64,
}

#[derive(Clone, Copy, Debug)]
struct Item {
    stack: ItemStack,
    from: DVec3,
    to: DVec3,
    /// When the server said `to`, on the clock of [`Lying`].
    since: f64,
}

impl Item {
    /// A tick late, as falling blocks are: on the way between two places that are both known.
    fn position(&self, time: f64) -> DVec3 {
        let share = ((time - self.since) / TICK_SECONDS).clamp(0.0, 1.0);
        self.from.lerp(self.to, share)
    }
}

impl Lying {
    /// Takes in what has changed.
    pub fn hear(&mut self, news: &DroppedItems) {
        for id in &news.gone {
            self.items.remove(id);
        }
        for seen in &news.seen {
            let before = self.items.get(&seen.id);
            self.items.insert(
                seen.id,
                Item {
                    stack: seen.stack,
                    from: before.map_or(seen.position, |item| item.position(self.time)),
                    to: seen.position,
                    since: self.time,
                },
            );
        }
    }

    pub fn advance(&mut self, dt: f64) {
        self.time += dt;
    }

    pub fn shown<'a>(
        &'a self,
        world: &'a ClientWorld,
    ) -> impl Iterator<Item = LyingItem> + use<'a> {
        self.items.iter().map(move |(id, item)| {
            let position = item.position(self.time);
            // Each begins somewhere else, or a heap of them would turn like one.
            let own = (id.0 % 64) as f64 / 64.0;
            let turn = (self.time * TURN / std::f64::consts::TAU + own).fract();
            let rise = ((self.time * HOVER_RATE + own) * std::f64::consts::TAU).sin();
            LyingItem {
                item: item.stack.item,
                count: item.stack.count.get(),
                position: position + DVec3::Y * (HOVER * (1.0 + rise)),
                turn: (turn * std::f64::consts::TAU) as f32,
                light: light(world, position),
            }
        })
    }
}
