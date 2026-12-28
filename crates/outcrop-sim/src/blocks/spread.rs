//! Grass, and other blocks that spread and die.

use bevy_ecs::prelude::*;
use outcrop_content::{Shape, Spreads};
use outcrop_types::{
    BlockPos, BlockState, Direction, LocalPos, SECTION_VOLUME, SectionPos, WorldTime, daylight,
};
use outcrop_world::Light;

use super::{Behaviour, Surroundings, acts};
use crate::rings::Ticket;
use crate::view::View;

/// How far around players blocks act at random, in columns.
const RADIUS: i32 = 8;
/// How many places are picked in each section and tick. Any one place has its turn about every
/// three and a half minutes.
const PICKS: u32 = 8;
/// How many places a block tries to spread to when it has its turn. Then a hole in a meadow is
/// green again after some minutes.
const TRIES: u32 = 4;
/// It needs this much light to spread, from the sky or from a lamp.
const LIGHT: f32 = 9.0;

/// Random numbers that follow from where and when they are used, so that they are the same
/// whichever way the world got there (SplitMix64).
pub(super) struct Dice(u64);

impl Dice {
    fn new(seed: u64, time: WorldTime, SectionPos { x, y, z }: SectionPos) -> Self {
        let mut dice = Self(seed);
        for part in [time.0, x as u64, y as u64, z as u64] {
            dice.0 = dice.next() ^ part;
        }
        dice
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// From 0 to `count - 1`.
    fn below(&mut self, count: u32) -> u32 {
        (((self.next() >> 32) * u64::from(count)) >> 32) as u32
    }
}

/// Lets some blocks near players have their turn.
pub(super) fn at_random(world: &mut Surroundings, seed: u64, views: &Query<&View>) {
    let blocks = world.blocks;
    let acts_at_random = |state| {
        let behaviour = blocks.behaviour(state);
        behaviour.is_some_and(|behaviour| acts(behaviour).acts_at_random())
    };
    let near = |view: &View| Some(Ticket::new(view.ticket()?.center, RADIUS));
    for (i, ticket) in views.iter().filter_map(near).enumerate() {
        for pos in ticket.columns() {
            let mut before = views.iter().filter_map(near).take(i);
            if before.any(|other| other.covers(pos, 0)) || !world.chunks.updates.is_active(pos) {
                continue;
            }
            // By `is_active` it is there.
            let sections = world
                .chunks
                .get(pos)
                .map_or(0, |column| column.sections.len());
            for i in 0..sections {
                let column = world.chunks.get(pos);
                if !column.is_some_and(|c| c.sections[i].may_contain(acts_at_random)) {
                    continue;
                }
                let section = pos.section(i);
                let mut dice = Dice::new(seed, world.time, section);
                for _ in 0..PICKS {
                    let place = dice.below(SECTION_VOLUME as u32) as usize;
                    let Some(place) = LocalPos::from_index(place) else {
                        continue;
                    };
                    let place = section.block(place);
                    if let Some(state) = world.get(place)
                        && let Some(behaviour) = blocks.behaviour(state)
                    {
                        acts(behaviour).on_random(world, place, state, &mut dice);
                    }
                }
            }
        }
    }
}

/// Whether what is above leaves the block room to live.
fn is_covered(world: &Surroundings, pos: BlockPos) -> bool {
    world.get(pos.step(Direction::Up)).is_some_and(|above| {
        let props = world.blocks.props(above);
        props.light_filter == Light::MAX || props.shape == Shape::Fluid
    })
}

/// The light above a block as it looks at this time of day, or `None` if it is not known.
fn light_above(world: &Surroundings, pos: BlockPos) -> Option<f32> {
    let above = pos.step(Direction::Up);
    let column = above.column();
    let light = (world.lighting.is_exact(world.chunks, column))
        .then(|| world.chunks.get(column))??
        .light(above);
    let sky = f32::from(light.sky()) * daylight(world.time);
    Some(sky.max(f32::from(light.block())))
}

impl Behaviour for Spreads {
    fn acts_at_random(&self) -> bool {
        true
    }

    fn on_random(
        &self,
        world: &mut Surroundings,
        pos: BlockPos,
        state: BlockState,
        dice: &mut Dice,
    ) {
        if is_covered(world, pos) {
            world.repaint(pos, self.over);
            return;
        }
        if light_above(world, pos).is_none_or(|light| light < LIGHT) {
            return;
        }
        for _ in 0..TRIES {
            let place = BlockPos::new(
                pos.x + dice.below(3) as i32 - 1,
                // Rather down than up: from the edge of a hole to its ground.
                pos.y + dice.below(5) as i32 - 3,
                pos.z + dice.below(3) as i32 - 1,
            );
            if world.get(place) == Some(self.over)
                && !is_covered(world, place)
                && light_above(world, place).is_some_and(|light| light >= LIGHT)
            {
                world.repaint(place, state);
            }
        }
    }
}
