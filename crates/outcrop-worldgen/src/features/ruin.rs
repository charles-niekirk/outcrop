//! Ruins: what is left of a small house of stone. One to a region of many columns.
//!
//! A ruin lies wholly in one column, so it can look at the ground under all of itself.

use outcrop_content::{FeatureProps, FeatureShape};
use outcrop_types::{BlockPos, BlockState, ColumnPos, MAX_Y, SEA_LEVEL, SECTION_SIZE};
use outcrop_world::Column;

use super::canvas::Room;
use super::{Canvas, Dice, Features, Group, How, TALLEST};
use crate::biome::Land;

/// How many columns of a region are looked at for one that is probably dry and level.
const COLUMN_TRIES: i32 = 12;
/// How many places are looked at in it.
const PLACE_TRIES: i32 = 16;
/// The most blocks that the ground under it may rise or fall.
const SLOPE: i32 = 4;

/// Which column of a region has the ruin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    salt: u64,
    number: [i32; 2],
    chosen: Option<ColumnPos>,
}

/// The region of a column. `known` holds those that were worked out before.
pub fn region(
    features: &Features,
    group: &Group,
    land: &Land,
    known: &mut Vec<Region>,
    pos: ColumnPos,
) -> Region {
    let columns = group.every / SECTION_SIZE;
    let number = [pos.x, pos.z].map(|v| v.div_euclid(columns));
    let found = known
        .iter()
        .find(|r| (r.salt, r.number) == (group.salt, number));
    if let Some(&region) = found {
        return region;
    }
    let mut dice = Dice::new(features.seed, group.salt, number[0], number[1]);
    let chosen = (0..COLUMN_TRIES).find_map(|_| {
        let [x, z] = number.map(|n| n * columns + dice.below(columns));
        let middle = |v: i32| f64::from(v) * f64::from(SECTION_SIZE) + f64::from(SECTION_SIZE / 2);
        // The lie of the land alone, which costs far less than the column.
        let shape = land.rough_shape(middle(x), middle(z));
        let fits = shape.base > SEA_LEVEL as f32 + 3.0 && shape.roughness < 8.0;
        fits.then(|| ColumnPos::new(x, z))
    });
    let region = Region {
        salt: group.salt,
        number,
        chosen,
    };
    known.push(region);
    region
}

#[cfg(test)]
impl Region {
    pub fn is_in(&self, pos: ColumnPos) -> bool {
        self.chosen == Some(pos)
    }
}

pub struct Ruin<'a> {
    pub props: &'a FeatureProps,
    /// The corner with the least x and z, counted from the column.
    corner: [i32; 2],
    /// Blocks along x and z.
    size: [i32; 2],
    /// World y of the floor.
    floor: i32,
    /// World y of the ground, by place in the ruin.
    ground: Vec<i32>,
    seed: [i32; 3],
    world: u64,
}

impl<'a> Ruin<'a> {
    /// The ruin of a group in a column, if its region has it there and there is room.
    pub fn find(
        features: &Features,
        group: &Group<'a>,
        region: Region,
        terrain: &Column,
    ) -> Option<Self> {
        let pos = terrain.pos;
        if region.chosen != Some(pos) {
            return None;
        }
        let origin = pos.section(0).origin();
        let height = |x: i32, z: i32| terrain.height(origin.x + x, origin.z + z);
        let salt = group.salt << 16;
        let mut dice = Dice::new(features.seed, salt, pos.x, pos.z);
        let middle = SECTION_SIZE / 2;
        let biome = terrain.biome(origin.x + middle, origin.z + middle);
        let share = dice.share();
        let props = group.choose(biome, 0.0, height(middle, middle), share)?;
        let FeatureShape::Ruin { side, .. } = props.shape else {
            return None;
        };
        let size = [dice.within(side), dice.within(side)];
        let mut best: Option<(i32, i32, [i32; 2])> = None;
        for _ in 0..PLACE_TRIES {
            let corner = size.map(|size| dice.below(SECTION_SIZE - size + 1));
            let (mut low, mut high) = (i32::MAX, i32::MIN);
            for (x, z) in cells(size) {
                let ground = height(corner[0] + x, corner[1] + z) - 1;
                (low, high) = (low.min(ground), high.max(ground));
            }
            // Of places that are equally level the first.
            let better = best.is_none_or(|(l, h, _)| high - low < h - l);
            let at = |x: i32, z: i32| {
                let (x, z) = (corner[0] + x, corner[1] + z);
                terrain.get(BlockPos::new(origin.x + x, height(x, z) - 1, origin.z + z))
            };
            if better
                && high - low <= SLOPE
                && low > SEA_LEVEL
                && high + TALLEST < MAX_Y
                && cells(size).all(|(x, z)| props.on.contains(&at(x, z)))
            {
                best = Some((low, high, corner));
            }
        }
        let (low, high, corner) = best?;
        Some(Self {
            props,
            corner,
            size,
            floor: low + (high - low + 1) / 2,
            ground: (cells(size))
                .map(|(x, z)| height(corner[0] + x, corner[1] + z) - 1)
                .collect(),
            seed: [dice.below(i32::MAX), pos.x, pos.z],
            world: features.seed,
        })
    }

    /// Whether a block column lies in the ruin or right beside it.
    pub fn covers(&self, x: i32, z: i32) -> bool {
        let near = |v: i32, axis: usize| {
            (self.corner[axis] - 1..=self.corner[axis] + self.size[axis]).contains(&v)
        };
        near(x, 0) && near(z, 1)
    }

    /// Where nothing else may be, but for what grows on the ground that is left. Crowns may hang
    /// over it.
    pub fn room(&self) -> Room {
        let FeatureShape::Ruin { height, .. } = self.props.shape else {
            unreachable!("only ruins are made into one");
        };
        let along = |axis: usize| self.corner[axis]..self.corner[axis] + self.size[axis];
        Room {
            x: along(0),
            z: along(1),
            // Walls are ragged, by one block at most.
            top: self.floor + i32::from(height.max) + 1,
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        let FeatureShape::Ruin {
            walls,
            floor,
            height,
            ..
        } = &self.props.shape
        else {
            return;
        };
        let [salt, x, z] = self.seed;
        let mut dice = Dice::new(self.world, salt as u64, x, z);
        let [width, depth] = self.size;
        let tallest = dice.within(*height);
        // The walls are highest at one corner and lowest at the one across from it.
        let high = [dice.below(2) * (width - 1), dice.below(2) * (depth - 1)];
        // The way in is in a wall that has mostly gone.
        let door = if dice.below(2) == 0 {
            [width - 1 - high[0], depth / 2]
        } else {
            [width / 2, depth - 1 - high[1]]
        };
        let pillar = [width / 2, depth / 2].map(|middle| middle + dice.below(2) - 1);
        for ((x, z), &ground) in cells(self.size).zip(&self.ground) {
            let mut put = |y: i32, how: How, state: BlockState| {
                canvas.put(
                    [self.corner[0] + x, self.floor + y, self.corner[1] + z],
                    how,
                    state,
                );
            };
            let is_wall = x == 0 || z == 0 || x == width - 1 || z == depth - 1;
            for y in 1..=(ground - self.floor).max(0) {
                put(y, How::Always, BlockState::AIR);
            }
            // Here and there the floor is gone, and what grows around grows inside too.
            let bare = dice.below(6) == 0 && ground == self.floor;
            if is_wall || !bare {
                put(
                    0,
                    How::Always,
                    dice.one_of(if is_wall { walls } else { floor }),
                );
                put(-1, How::Rooted, dice.one_of(walls));
            }
            let away = (x - high[0]).abs() + (z - high[1]).abs();
            let left = tallest * (width + depth - away * 5 / 4) / (width + depth);
            let height = if is_wall {
                left + dice.below(3) - 1
            } else if [x, z] == pillar {
                1 + dice.below(tallest)
            } else {
                // Rubble.
                i32::from(dice.below(14) == 0)
            };
            // Only where there is wall left over it.
            let window = is_wall && height >= 4 && (x + z) % 3 == 1;
            for y in 1..=height {
                let state = dice.one_of(walls);
                if [x, z] != door && !(window && y == 2) {
                    put(y, How::Always, state);
                }
            }
        }
    }
}

fn cells([width, depth]: [i32; 2]) -> impl Iterator<Item = (i32, i32)> {
    (0..depth).flat_map(move |z| (0..width).map(move |x| (x, z)))
}
