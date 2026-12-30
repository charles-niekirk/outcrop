//! What stands on the ground: trees, boulders, plants and ruins.
//!
//! The land is divided into squares, and every square has one spot for each group of features that
//! share theirs. What stands there follows from the seed, the place and the terrain of the one
//! column that the spot lies in. It may reach into the next column. So every column works out for
//! itself what stands in the 3×3 around it, and takes the blocks that fall into it.
//!
//! Where two meet, all columns have to agree on who has the place. Therefore there is one order for
//! the whole world: by kind of feature, then by column, then by square. And whether a block is
//! placed depends on nothing but what is in its own block column by then, which is known in
//! whichever chunk column it lies. A ruin never leaves its column, so it is known there too whether
//! a block column goes through one.

mod canvas;
mod ruin;
mod shapes;

use std::cell::OnceCell;
use std::sync::Arc;

use outcrop_content::{Content, FeatureProps, FeatureShape, Span};
use outcrop_types::{
    BiomeId, BlockPos, BlockState, COLUMN_AREA, ColumnPos, MAX_Y, SECTION_SIZE, column_index,
};
use outcrop_world::Column;

use crate::biome::Land;
use crate::noise::{Fractal, Seeds};
use canvas::{Canvas, How};
use ruin::Ruin;

/// The streams of the world's seed for what stands where, and for the noise that features go by.
/// They are part of the world.
const SPOTS: u64 = 25;
const PATCHES: u64 = 26;

/// The size of the patches in blocks.
const PATCH: f64 = 40.0;
/// How many blocks of ground a tree or a boulder needs below it, so that it does not stand on the
/// roof of a cave.
const GROUND: i32 = 4;
/// Nothing is higher than this above the ground.
const TALLEST: i32 = 40;
/// Column numbers of which every block has an `i32` for its position.
const COLUMNS: std::ops::Range<i32> = i32::MIN / SECTION_SIZE..i32::MAX / SECTION_SIZE + 1;

#[derive(Debug)]
pub struct Features {
    content: Arc<Content>,
    /// The world's part of all random numbers here.
    seed: u64,
    patches: Fractal<3>,
    /// What trunks and boulders push aside.
    leaves: Vec<BlockState>,
}

/// Features that share their spots.
struct Group<'a> {
    features: &'a [(String, FeatureProps)],
    /// Tells its random numbers from those of the others.
    salt: u64,
    every: i32,
    reach: i32,
    /// The highest chance that a spot is taken, in any biome.
    chance: f32,
    /// Whether any of them goes by the noise.
    by_noise: bool,
}

/// One column of terrain, with all that a feature may know about the place where it stands.
struct Ground<'a> {
    pos: ColumnPos,
    terrain: Arc<Column>,
    ruins: Vec<Ruin<'a>>,
    /// Noise of all its block columns, or nothing if few of them are asked for.
    patches: Option<Box<[f32; COLUMN_AREA]>>,
}

/// A feature in its place.
struct Standing<'a> {
    props: &'a FeatureProps,
    /// The lowest block of it. `x` and `z` are counted from the column that it stands in.
    at: [i32; 3],
    /// For its shape.
    dice: Dice,
}

impl Features {
    pub fn new(seed: u64, content: Arc<Content>) -> Self {
        for (name, props) in content.features.iter() {
            // The loader sees to it. If it did not, features would be cut off at borders.
            assert!(props.shape.reach() <= SECTION_SIZE, "`{name}` is too wide");
        }
        let leaves = content.features.iter().filter_map(|(_, props)| {
            let FeatureShape::Tree { leaves, .. } = props.shape else {
                return None;
            };
            Some(leaves)
        });
        let mut leaves: Vec<_> = leaves.collect();
        leaves.sort_unstable();
        leaves.dedup();
        Self {
            seed: Seeds::new(seed, SPOTS).next(),
            patches: Fractal::flat(Seeds::new(seed, PATCHES), PATCH),
            leaves,
            content,
        }
    }

    /// Puts all features into `column`, which is a clone of `own`, a column at stage `Terrain`.
    /// `terrain` gives those around it at the same stage. Returns whether anything has changed;
    /// heights are not set then.
    pub fn place(
        &self,
        column: &mut Column,
        own: &Arc<Column>,
        land: &Land,
        terrain: impl Fn(ColumnPos) -> Arc<Column>,
    ) -> bool {
        let pos = own.pos;
        let mut regions = Vec::new();
        let around: [OnceCell<Ground>; 9] = std::array::from_fn(|_| OnceCell::new());
        let mut canvas = Canvas::new(&self.content.blocks, &self.leaves, &mut column.sections);
        for group in self.groups() {
            for (dz, dx) in (-1..=1).flat_map(|z| (-1..=1).map(move |x| (z, x))) {
                let here = (dx, dz) == (0, 0);
                if group.reach == 0 && !here {
                    continue;
                }
                let Some(origin) = neighbour(pos, dx, dz) else {
                    continue;
                };
                // Made only for a spot that may be taken and is near enough.
                let mut ground = || {
                    around[(dz * 3 + dx + 4) as usize].get_or_init(|| {
                        let terrain = if here {
                            Arc::clone(own)
                        } else {
                            terrain(origin)
                        };
                        self.ground(terrain, land, &mut regions, here)
                    })
                };
                if group.is_ruin() {
                    // Never leaves its column.
                    if here {
                        for ruin in ground().ruins.iter().filter(|ruin| group.has(ruin.props)) {
                            ruin.draw(&mut canvas);
                            canvas.keep_free(ruin.room());
                        }
                    }
                    continue;
                }
                let shift = [dx * SECTION_SIZE, dz * SECTION_SIZE];
                for spot in group.spots() {
                    let mut dice = self.dice(group.salt, origin, spot);
                    let at = group.spot(spot, &mut dice);
                    let near = |v: i32| v >= -group.reach && v < SECTION_SIZE + group.reach;
                    if !(near(at[0] + shift[0]) && near(at[1] + shift[1])) {
                        continue;
                    }
                    let share = dice.share();
                    if share >= group.chance {
                        continue;
                    }
                    if let Some(standing) = self.standing(&group, ground(), at, share, dice) {
                        self.draw(standing, shift, &mut canvas);
                    }
                }
            }
        }
        canvas.finish()
    }

    fn groups(&self) -> impl Iterator<Item = Group<'_>> {
        self.content.features.groups().map(|features| {
            let (kind, every) = features[0].1.order();
            let all = || features.iter().map(|(_, props)| props);
            let biomes = (0..self.content.biomes.len()).map(|i| BiomeId(i as u8));
            let in_biome = |biome| all().map(|props| props.chance(biome)).sum::<f32>();
            Group {
                features,
                salt: u64::from(kind) << 16 | u64::from(every),
                every: i32::from(every),
                reach: all().map(|props| props.shape.reach()).max().unwrap_or(0),
                chance: biomes.map(in_biome).fold(0.0, f32::max),
                by_noise: all().any(|props| !props.noise.is_all()),
            }
        })
    }

    /// `all_patches` is worth it if most block columns will be asked for.
    fn ground<'a>(
        &'a self,
        terrain: Arc<Column>,
        land: &Land,
        regions: &mut Vec<ruin::Region>,
        all_patches: bool,
    ) -> Ground<'a> {
        let pos = terrain.pos;
        let ruins = self.groups().filter(Group::is_ruin).filter_map(|group| {
            let region = ruin::region(self, &group, land, regions, pos);
            Ruin::find(self, &group, region, &terrain)
        });
        let ruins = ruins.collect();
        let patches = all_patches.then(|| {
            let mut patches = Box::new([0.0; COLUMN_AREA]);
            let [x0, z0] = corner(pos);
            let xs: [f64; SECTION_SIZE as usize] = std::array::from_fn(|x| x0 + x as f64);
            for (z, row) in patches.as_chunks_mut().0.iter_mut().enumerate() {
                *row = self
                    .patches
                    .sample2(&xs, &[z0 + z as f64; SECTION_SIZE as usize]);
            }
            patches
        });
        Ground {
            pos,
            terrain,
            ruins,
            patches,
        }
    }

    /// What stands on a spot of a column. `share` decides which of the group.
    fn standing<'a>(
        &self,
        group: &Group<'a>,
        ground: &Ground,
        [x, z]: [i32; 2],
        share: f32,
        dice: Dice,
    ) -> Option<Standing<'a>> {
        let origin = ground.pos.section(0).origin();
        let at = |y| BlockPos::new(origin.x + x, y, origin.z + z);
        let terrain = &ground.terrain;
        let y = terrain.height(at(0).x, at(0).z);
        let noise = if group.by_noise {
            ground.noise(self, x, z)
        } else {
            0.0
        };
        let biome = terrain.biome(at(0).x, at(0).z);
        let props = group.choose(biome, noise, y, share)?;
        if !props.on.contains(&terrain.get(at(y - 1))) || y + TALLEST > MAX_Y {
            return None;
        }
        // Plants may grow in a ruin: they look at what is left of the ground when they are placed.
        let small = matches!(props.shape, FeatureShape::Plant { .. });
        if !small && ground.ruins.iter().any(|ruin| ruin.covers(x, z)) {
            return None;
        }
        let heavy = matches!(
            props.shape,
            FeatureShape::Tree { .. } | FeatureShape::Boulder { .. }
        );
        if heavy && (y - GROUND..y).any(|y| terrain.get(at(y)).is_air()) {
            return None;
        }
        Some(Standing {
            props,
            at: [x, y, z],
            dice,
        })
    }

    /// `shift` leads from the feature's column to that of the canvas.
    fn draw(&self, standing: Standing, shift: [i32; 2], canvas: &mut Canvas) {
        let Standing {
            props,
            at: [x, y, z],
            mut dice,
        } = standing;
        let here = [x + shift[0], z + shift[1]];
        match props.shape {
            FeatureShape::Stack { block, height } => {
                canvas.stack([here[0], y, here[1]], block, dice.within(height), &props.on);
            }
            FeatureShape::Plant { block } => {
                canvas.stack([here[0], y, here[1]], block, 1, &props.on);
            }
            _ => {
                let reach = props.shape.reach();
                let blocks = &self.content.blocks;
                shapes::draw(
                    &props.shape,
                    blocks,
                    &mut dice,
                    &mut |[dx, dy, dz], how, state| {
                        debug_assert!(
                            dx.abs() <= reach
                                && dz.abs() <= reach
                                && (-GROUND..TALLEST).contains(&dy),
                            "{dx} {dy} {dz} is out of reach: {props:?}"
                        );
                        canvas.put_outside([here[0] + dx, y + dy, here[1] + dz], how, state);
                    },
                );
            }
        }
    }

    /// Random numbers for one square of a column.
    fn dice(&self, salt: u64, pos: ColumnPos, [x, z]: [i32; 2]) -> Dice {
        Dice::new(
            self.seed,
            salt << 16 | (z * SECTION_SIZE + x) as u64,
            pos.x,
            pos.z,
        )
    }
}

impl<'a> Group<'a> {
    fn is_ruin(&self) -> bool {
        matches!(self.features[0].1.shape, FeatureShape::Ruin { .. })
    }

    fn has(&self, props: &FeatureProps) -> bool {
        self.features
            .iter()
            .any(|(_, own)| std::ptr::eq(own, props))
    }

    /// The squares of one column, by their number along each side.
    fn spots(&self) -> impl Iterator<Item = [i32; 2]> + use<> {
        let count = SECTION_SIZE / self.every;
        (0..count).flat_map(move |z| (0..count).map(move |x| [x, z]))
    }

    /// The place within a square, counted from the corner of its column. One row at the far sides
    /// stays free, so that two trunks never stand side by side.
    fn spot(&self, square: [i32; 2], dice: &mut Dice) -> [i32; 2] {
        square.map(|square| square * self.every + dice.below((self.every - 1).max(1)))
    }

    /// Which of the group stands in this biome where the surface is just below `y`.
    fn choose(&self, biome: BiomeId, noise: f32, y: i32, share: f32) -> Option<&'a FeatureProps> {
        let holds = |span: &Span, value| span.is_all() || span.contains(value);
        let mut below = 0.0;
        self.features.iter().map(|(_, props)| props).find(|props| {
            if !(holds(&props.noise, noise) && holds(&props.height, (y - 1) as f32)) {
                return false;
            }
            below += props.chance(biome);
            share < below
        })
    }
}

impl Ground<'_> {
    fn noise(&self, features: &Features, x: i32, z: i32) -> f32 {
        if let Some(patches) = &self.patches {
            return patches[column_index(x, z)];
        }
        let [x0, z0] = corner(self.pos);
        let [noise] = (features.patches).sample2(&[x0 + f64::from(x)], &[z0 + f64::from(z)]);
        noise
    }
}

fn corner(pos: ColumnPos) -> [f64; 2] {
    [pos.x, pos.z].map(|v| f64::from(v) * f64::from(SECTION_SIZE))
}

/// `None` beyond the end of the world.
fn neighbour(pos: ColumnPos, dx: i32, dz: i32) -> Option<ColumnPos> {
    let [x, z] = [pos.x + dx, pos.z + dz];
    (COLUMNS.contains(&x) && COLUMNS.contains(&z)).then(|| ColumnPos::new(x, z))
}

/// Random numbers for one thing in one place.
struct Dice(Seeds);

impl Dice {
    fn new(world: u64, salt: u64, x: i32, z: i32) -> Self {
        let place = u64::from(x as u32) | u64::from(z as u32) << 32;
        Self(Seeds::new(world ^ place, salt))
    }

    /// From 0 up to but not including `n`.
    fn below(&mut self, n: i32) -> i32 {
        (((self.0.next() >> 32) * n.max(1) as u64) >> 32) as i32
    }

    /// From 0 up to but not including 1.
    fn share(&mut self) -> f32 {
        (self.0.next() >> 40) as f32 / (1_u32 << 24) as f32
    }

    fn within(&mut self, extent: outcrop_content::Extent) -> i32 {
        let [min, max] = [extent.min, extent.max].map(i32::from);
        min + self.below(max - min + 1)
    }

    fn one_of(&mut self, blocks: &[BlockState]) -> BlockState {
        let chosen = blocks.get(self.below(blocks.len() as i32) as usize);
        chosen.copied().unwrap_or(BlockState::AIR)
    }
}

#[cfg(test)]
mod tests;
