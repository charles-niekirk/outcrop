//! The shapes of trees and boulders, as blocks around the place where they stand.
//!
//! Every random number is drawn in a fixed order and none depends on the world, so a shape is the
//! same for each column that takes a part of it.

use outcrop_content::{BlockRegistry, Crown, FeatureShape, Property};
use outcrop_types::BlockState;

use super::{Dice, How};

/// Takes a block, counted from the lowest one of the trunk.
pub type Put<'a> = dyn FnMut([i32; 3], How, BlockState) + 'a;

/// Trees from this height on have boughs, and crowns that are not quite over the trunk.
const GROWN: i32 = 6;

/// Draws nothing for shapes that are not free to reach into other columns.
pub fn draw(shape: &FeatureShape, blocks: &BlockRegistry, dice: &mut Dice, put: &mut Put) {
    match *shape {
        FeatureShape::Tree {
            crown,
            trunk,
            leaves,
            height,
            width,
        } => {
            let (height, width) = (dice.within(height), dice.within(width));
            for y in 0..height {
                put([0, y, 0], How::Firm, trunk);
            }
            match crown {
                Crown::Clouds => {
                    // Along x and z.
                    let bough = ["x", "z"]
                        .map(|axis| blocks.with(trunk, Property::Axis, axis).unwrap_or(trunk));
                    clouds(height, width, bough, leaves, dice, put);
                }
                Crown::Tiers => tiers(height, width, leaves, dice, put),
            }
        }
        FeatureShape::Boulder { ref blocks, radius } => {
            let first = dice.within(radius);
            lump([0, 0, 0], first, blocks, dice, put);
            if dice.below(2) == 0 {
                let second = (first - dice.below(2)).max(1);
                let aside = [dice.below(2 * first + 1), dice.below(2 * first + 1)];
                let [x, z] = aside.map(|v| v - first);
                lump([x, 0, z], second, blocks, dice, put);
            }
        }
        FeatureShape::Ruin { .. } | FeatureShape::Stack { .. } | FeatureShape::Plant { .. } => {}
    }
}

fn clouds(
    height: i32,
    width: i32,
    bough: [BlockState; 2],
    leaves: BlockState,
    dice: &mut Dice,
    put: &mut Put,
) {
    let grown = height >= GROWN;
    let lean = if grown {
        [dice.below(3) - 1, dice.below(3) - 1]
    } else {
        [0; 2]
    };
    cloud([lean[0], height - 1, lean[1]], width, leaves, dice, put);
    let boughs = if grown { dice.below(3) } else { 0 };
    // The second one points away from the first.
    let first = dice.below(4);
    for i in 0..boughs {
        let side = (first + 2 * i + dice.below(2)) % 4;
        let along = side % 2;
        let sign = if side < 2 { 1 } else { -1 };
        let length = 1 + dice.below(width);
        let y = height / 2 + dice.below(height / 4 + 1);
        let at = |length: i32| match along {
            0 => [sign * length, y, 0],
            _ => [0, y, sign * length],
        };
        for step in 1..=length {
            put(at(step), How::Firm, bough[along as usize]);
        }
        let [x, y, z] = at(length);
        cloud([x, y + 1, z], (width - 1).max(1), leaves, dice, put);
    }
}

/// A flattened ball with a ragged edge.
fn cloud([cx, cy, cz]: [i32; 3], radius: i32, leaves: BlockState, dice: &mut Dice, put: &mut Put) {
    let wide = radius as f32 + 0.4;
    let high = radius as f32 * 0.7 + 0.5;
    let half = high as i32;
    for y in -half..=half {
        for z in -radius..=radius {
            for x in -radius..=radius {
                let [fx, fy, fz] = [x, y, z].map(|v| v as f32);
                let out = (fx * fx + fz * fz) / (wide * wide) + fy * fy / (high * high);
                if out > 1.0 || (out > 0.72 && dice.below(4) == 0) {
                    continue;
                }
                put([cx + x, cy + y, cz + z], How::Loose, leaves);
            }
        }
    }
}

fn tiers(height: i32, width: i32, leaves: BlockState, dice: &mut Dice, put: &mut Put) {
    let bare = 1 + dice.below(2) + height / 6;
    // Two or three layers to a tier, each with the widest at the bottom.
    let layers = 2 + dice.below(2);
    let phase = dice.below(layers);
    for y in bare..height {
        let up = (height - y) as f32 / (height - bare) as f32;
        let step = (y - bare + phase) % layers;
        let radius = match (width as f32 * up + 0.6) as i32 - step {
            // Nothing but the trunk every other layer, and leaves around its top.
            ..1 => (height - y) % 2,
            wide => wide,
        };
        for z in -radius..=radius {
            for x in -radius..=radius {
                let out = x * x + z * z;
                let edge = radius * radius + radius - 1;
                // Only wide layers are ragged: a narrow one would fall apart.
                let ragged = radius > 1 && out >= radius * radius && dice.below(4) == 0;
                if out <= edge && !ragged {
                    put([x, y, z], How::Loose, leaves);
                }
            }
        }
    }
    for y in height..=height + dice.below(2) {
        put([0, y, 0], How::Loose, leaves);
    }
}

/// Part of a boulder. What hangs over sloping ground goes on down to it, and over a cliff it ends.
fn lump(
    [cx, cy, cz]: [i32; 3],
    radius: i32,
    blocks: &[BlockState],
    dice: &mut Dice,
    put: &mut Put,
) {
    let size = radius as f32 + 0.35;
    let sunk = dice.below(2);
    for y in 0..=radius {
        for z in -radius..=radius {
            for x in -radius..=radius {
                let [fx, fy, fz] = [x, y + sunk, z].map(|v| v as f32);
                if fx * fx + fz * fz + fy * fy * 1.2 > size * size {
                    continue;
                }
                // All of them, so that nothing is left over a root that has found no ground.
                put([cx + x, cy + y, cz + z], How::Rooted, dice.one_of(blocks));
            }
        }
    }
}
