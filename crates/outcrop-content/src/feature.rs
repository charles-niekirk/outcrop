//! Features: what stands on the finished ground. Trees, boulders, plants and ruins.
//!
//! A pack says what they are made of, how large they get and where they are common. The shapes
//! themselves are drawn by `outcrop-worldgen`.

use std::collections::BTreeMap;

use outcrop_types::{BiomeId, BlockState, Result};
use serde::Deserialize;

use crate::biome::{BiomeRegistry, Span};
use crate::block::BlockRegistry;
use crate::load::{Definition, Source, Sources, content_error};

const MAX_FEATURES: usize = 256;
/// Blocks that one list of a feature may name.
const MAX_LIST: usize = 16;
/// Far more than any block state string needs.
const MAX_STATE_BYTES: usize = 256;

/// The highest trunk, and the most blocks of a stack.
const MAX_HEIGHT: u8 = 24;
/// The widest crown, from the trunk outwards.
const MAX_CROWN: u8 = 6;
/// Of a boulder.
const MAX_RADIUS: u8 = 6;
/// Of a ruin along one side. It has to fit into a column of 32 with room to choose a place.
const RUIN_SIDES: [u8; 2] = [5, 16];

/// What a sum of chances may be off by.
const ROUNDING: f32 = 1e-4;

/// From one number to another, both included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extent {
    pub min: u8,
    pub max: u8,
}

impl Extent {
    fn check(self, what: &str, lowest: u8, highest: u8) -> Result<(), String> {
        if lowest <= self.min && self.min <= self.max && self.max <= highest {
            Ok(())
        } else {
            Err(format!("{what}: {lowest} <= min <= max <= {highest}"))
        }
    }
}

/// How the crown of a tree is formed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Crown {
    /// Round clouds of leaves, the largest around the top and others on boughs.
    Clouds,
    /// Tiers that get narrower towards a tip.
    Tiers,
}

/// What a feature looks like. `B` is a block: its name in a pack, its state once loaded.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum FeatureShape<B = BlockState> {
    /// Broken walls around a floor, on foundations that reach down to the ground.
    Ruin {
        walls: Vec<B>,
        floor: Vec<B>,
        /// Blocks along each side.
        side: Extent,
        /// Of the corner that stands highest.
        height: Extent,
    },
    Tree {
        crown: Crown,
        trunk: B,
        leaves: B,
        /// Blocks of trunk.
        height: Extent,
        /// How far the largest part of the crown reaches out from the trunk.
        width: Extent,
    },
    /// A lump, half sunk into the ground.
    Boulder { blocks: Vec<B>, radius: Extent },
    /// Blocks on top of each other, such as a cactus.
    Stack { block: B, height: Extent },
    /// A single block.
    Plant { block: B },
}

impl<B> FeatureShape<B> {
    /// The furthest that a block of it can be from the place where it stands, along x or z.
    ///
    /// Whoever generates a column looks at the features of the 3×3 columns around it, so this is
    /// never more than a column is wide.
    pub fn reach(&self) -> i32 {
        match self {
            // Counted from its corner. It never leaves the column that it starts in.
            Self::Ruin { side, .. } => i32::from(side.max) - 1,
            Self::Tree { crown, width, .. } => match crown {
                // A bough is at most as long as the crown is wide, with a smaller cloud at its end.
                Crown::Clouds => 2 * i32::from(width.max) + 1,
                Crown::Tiers => i32::from(width.max),
            },
            Self::Boulder { radius, .. } => 2 * i32::from(radius.max),
            Self::Stack { .. } | Self::Plant { .. } => 0,
        }
    }

    /// The order in which kinds are placed. Where two meet, the first has the place.
    fn rank(&self) -> u8 {
        match self {
            Self::Ruin { .. } => 0,
            Self::Tree { .. } => 1,
            Self::Boulder { .. } => 2,
            Self::Stack { .. } => 3,
            Self::Plant { .. } => 4,
        }
    }

    fn blocks(&self) -> Vec<&B> {
        match self {
            Self::Ruin { walls, floor, .. } => walls.iter().chain(floor).collect(),
            Self::Tree { trunk, leaves, .. } => vec![trunk, leaves],
            Self::Boulder { blocks, .. } => blocks.iter().collect(),
            Self::Stack { block, .. } | Self::Plant { block } => vec![block],
        }
    }

    fn check(&self) -> Result<(), String> {
        let list = |what: &str, blocks: &[B]| {
            if (1..=MAX_LIST).contains(&blocks.len()) {
                Ok(())
            } else {
                Err(format!("{what}: names 1 to {MAX_LIST} blocks"))
            }
        };
        match self {
            Self::Ruin {
                walls,
                floor,
                side,
                height,
            } => {
                list("walls", walls)?;
                list("floor", floor)?;
                side.check("side", RUIN_SIDES[0], RUIN_SIDES[1])?;
                height.check("height", 1, MAX_HEIGHT)
            }
            Self::Tree { height, width, .. } => {
                height.check("height", 3, MAX_HEIGHT)?;
                width.check("width", 1, MAX_CROWN)
            }
            Self::Boulder { blocks, radius } => {
                list("blocks", blocks)?;
                radius.check("radius", 1, MAX_RADIUS)
            }
            Self::Stack { height, .. } => height.check("height", 1, MAX_HEIGHT),
            Self::Plant { .. } => Ok(()),
        }
    }

    fn resolve<C>(&self, find: impl Fn(&B) -> Result<C>) -> Result<FeatureShape<C>> {
        let all = |blocks: &[B]| blocks.iter().map(&find).collect::<Result<Vec<_>>>();
        Ok(match self {
            Self::Ruin {
                walls,
                floor,
                side,
                height,
            } => FeatureShape::Ruin {
                walls: all(walls)?,
                floor: all(floor)?,
                side: *side,
                height: *height,
            },
            Self::Tree {
                crown,
                trunk,
                leaves,
                height,
                width,
            } => FeatureShape::Tree {
                crown: *crown,
                trunk: find(trunk)?,
                leaves: find(leaves)?,
                height: *height,
                width: *width,
            },
            Self::Boulder { blocks, radius } => FeatureShape::Boulder {
                blocks: all(blocks)?,
                radius: *radius,
            },
            Self::Stack { block, height } => FeatureShape::Stack {
                block: find(block)?,
                height: *height,
            },
            Self::Plant { block } => FeatureShape::Plant {
                block: find(block)?,
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeatureProps {
    pub shape: FeatureShape,
    /// The ground it stands on.
    pub on: Vec<BlockState>,
    /// The land is divided into squares with sides of this many blocks, a power of two. Each has
    /// one spot for all features of a kind that name the same number.
    pub every: u16,
    /// Noise between -1 and 1 in patches some 40 blocks wide.
    pub noise: Span,
    /// The height of the ground, as the world y of its block.
    pub height: Span,
    /// By biome: the chance that this is what stands on a spot.
    chances: Vec<f32>,
}

impl FeatureProps {
    #[inline]
    pub fn chance(&self, biome: BiomeId) -> f32 {
        self.chances.get(biome.index()).copied().unwrap_or(0.0)
    }

    /// Whether the two share their spots, so that at most one of them stands on each.
    pub fn shares_spots_with(&self, other: &Self) -> bool {
        self.order() == other.order()
    }

    /// Features are placed in this order, and by their names where it is the same.
    pub fn order(&self) -> (u8, u16) {
        (self.shape.rank(), self.every)
    }
}

/// A feature as written in a pack.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FeatureDef {
    shape: FeatureShape<String>,
    on: Vec<String>,
    every: u16,
    #[serde(default)]
    noise: Span,
    #[serde(default)]
    height: Span,
    biomes: BTreeMap<String, f32>,
}

impl Definition for FeatureDef {
    fn check(&self) -> Result<(), String> {
        self.shape.check()?;
        if !(1..=MAX_LIST).contains(&self.on.len()) {
            return Err(format!("on: names 1 to {MAX_LIST} blocks"));
        }
        // A ruin is alone in its column. Of all else a column has at least one spot.
        let (least, most) = match self.shape {
            FeatureShape::Ruin { .. } => (64, 1024),
            FeatureShape::Tree { .. } | FeatureShape::Boulder { .. } => (4, 32),
            FeatureShape::Stack { .. } | FeatureShape::Plant { .. } => (1, 32),
        };
        if !self.every.is_power_of_two() || !(least..=most).contains(&self.every) {
            return Err(format!(
                "every: is a power of two from {least} to {most} for this shape"
            ));
        }
        self.noise.check("noise")?;
        if matches!(self.shape, FeatureShape::Ruin { .. }) && !self.noise.is_all() {
            return Err("noise: means nothing for a ruin".into());
        }
        self.height.check("height")?;
        if let Some((biome, _)) = (self.biomes.iter()).find(|(_, c)| !(0.0..=1.0).contains(*c)) {
            return Err(format!("biomes: the chance in `{biome}` is from 0 to 1"));
        }
        let names = self.shape.blocks().into_iter().chain(&self.on);
        if names.into_iter().any(|name| name.len() > MAX_STATE_BYTES) {
            return Err(format!("a block state is at most {MAX_STATE_BYTES} bytes"));
        }
        Ok(())
    }
}

/// All features in the order in which they are placed: by kind, then by `every`, then by name.
#[derive(Debug)]
pub struct FeatureRegistry {
    all: Vec<(String, FeatureProps)>,
}

impl FeatureRegistry {
    pub(crate) fn build(
        sources: Sources<FeatureDef>,
        blocks: &BlockRegistry,
        biomes: &BiomeRegistry,
    ) -> Result<Self> {
        let mut all = Vec::with_capacity(sources.len());
        // By what shares its spots, and biome.
        let mut taken: BTreeMap<_, Vec<f32>> = BTreeMap::new();
        for (name, Source { def, file }) in sources {
            let fail =
                |message: String| content_error(&file, format!("feature `{name}`: {message}"));
            let state = |block: &String| {
                let state = blocks.state(block);
                state.ok_or_else(|| fail(format!("unknown block state `{block}`")))
            };
            if all.len() == MAX_FEATURES {
                return Err(fail("too many features".into()));
            }
            let mut chances = vec![0.0; biomes.len()];
            for (biome, &chance) in &def.biomes {
                let id = biomes.id(biome);
                let id = id.ok_or_else(|| fail(format!("unknown biome `{biome}`")))?;
                chances[id.index()] = chance;
            }
            let props = FeatureProps {
                shape: def.shape.resolve(state)?,
                on: def.on.iter().map(state).collect::<Result<_>>()?,
                every: def.every,
                noise: def.noise,
                height: def.height,
                chances,
            };
            // Whoever comes last would never stand anywhere.
            let taken = (taken.entry(props.order())).or_insert_with(|| vec![0.0; biomes.len()]);
            for biome in def.biomes.keys() {
                let id = biomes.id(biome).unwrap_or(BiomeId::UNKNOWN);
                let Some(taken) = taken.get_mut(id.index()) else {
                    continue;
                };
                *taken += props.chance(id);
                if *taken > 1.0 + ROUNDING {
                    return Err(fail(format!(
                        "biomes: with the others of its kind that have the same `every`, the \
                         chances in `{biome}` add up to more than 1"
                    )));
                }
            }
            all.push((name.clone(), props));
        }
        // Stable, and they come sorted by name.
        all.sort_by_key(|(_, props)| props.order());
        Ok(Self { all })
    }

    /// Every feature with its name, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &FeatureProps)> {
        self.all.iter().map(|(name, props)| (name.as_str(), props))
    }

    /// Those that share their spots, in order. None is empty.
    pub fn groups(&self) -> impl Iterator<Item = &[(String, FeatureProps)]> {
        self.all.chunk_by(|(_, a), (_, b)| a.shares_spots_with(b))
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Content;
    use std::fs;
    use std::sync::Arc;

    const BLOCKS: &str = r#"{"grass": (), "wood": (), "green": (), "rock": (), "bud": ()}"#;
    const BIOMES: &str = r#"{"here": (
        colours: (grass: (1, 2, 3), foliage: (1, 2, 3), water: (1, 2, 3)),
        ground: (floor: "rock", rock: "rock", sea: "air"),
    )}"#;

    fn load(features: &str) -> Result<Arc<Content>, String> {
        let pack = tempfile::tempdir().unwrap();
        for (folder, text) in [
            ("blocks", BLOCKS),
            ("biomes", BIOMES),
            ("features", features),
        ] {
            let folder = pack.path().join("data").join(folder);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("some.ron"), text).unwrap();
        }
        Content::load(&[pack.path().to_owned()]).map_err(|error| error.to_string())
    }

    const TREE: &str = r#"Tree(crown: Clouds, trunk: "wood", leaves: "green",
        height: (min: 4, max: 9), width: (min: 2, max: 3))"#;

    fn feature(shape: &str, every: u16, rest: &str) -> String {
        format!(r#"(shape: {shape}, on: ["grass"], every: {every}, {rest})"#)
    }

    #[test]
    fn features_are_read_in_the_order_they_are_placed() {
        let common = r#"biomes: {"here": 0.25}"#;
        let text = format!(
            r#"{{"a": {}, "b": {}, "c": {}, "d": {}, "e": {}}}"#,
            feature(r#"Plant(block: "bud")"#, 1, common),
            feature(TREE, 16, common),
            feature(TREE, 8, common),
            feature(TREE, 8, r#"noise: (min: 0.5), biomes: {}"#),
            feature(
                r#"Ruin(walls: ["rock"], floor: ["rock"], side: (min: 5, max: 9),
                    height: (min: 2, max: 4))"#,
                256,
                common
            ),
        );
        let content = load(&text).unwrap();
        let names: Vec<_> = content.features.iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["e", "c", "d", "b", "a"]);
        let groups: Vec<_> = content.features.groups().map(<[_]>::len).collect();
        assert_eq!(groups, [1, 2, 1, 1]);
        let (_, d) = content.features.iter().nth(2).unwrap();
        assert_eq!(
            (d.chance(BiomeId(0)), d.chance(BiomeId::UNKNOWN)),
            (0.0, 0.0)
        );
        assert!(d.noise.contains(0.6) && !d.noise.contains(0.4));
        let (_, c) = content.features.iter().nth(1).unwrap();
        assert_eq!(c.chance(BiomeId(0)), 0.25);
    }

    #[test]
    fn what_is_out_of_bounds_is_refused() {
        let plant = r#"Plant(block: "bud")"#;
        let here = r#"biomes: {"here": 0.5}"#;
        let tree = |height: &str, width: &str| {
            format!(
                r#"Tree(crown: Tiers, trunk: "wood", leaves: "green", height: {height},
                    width: {width})"#
            )
        };
        let few = "(min: 3, max: 3)";
        for (shape, every, rest, says) in [
            (plant, 3, here, "every"),
            (plant, 0, here, "every"),
            (plant, 64, here, "every"),
            (TREE, 2, here, "every"),
            (plant, 1, r#"biomes: {"here": 1.5}"#, "here"),
            (plant, 1, r#"biomes: {"here": NaN}"#, "here"),
            (plant, 1, r#"biomes: {"gone": 0.5}"#, "gone"),
            (
                plant,
                1,
                r#"noise: (min: 1.0, max: 0.0), biomes: {}"#,
                "noise",
            ),
            (plant, 1, r#"height: (min: NaN), biomes: {}"#, "height"),
            (
                r#"Ruin(walls: ["rock"], floor: ["rock"], side: (min: 5, max: 9),
                    height: (min: 2, max: 4))"#,
                256,
                r#"noise: (min: 0.0), biomes: {"here": 1.0}"#,
                "noise",
            ),
            (r#"Plant(block: "gone")"#, 1, here, "gone"),
            (&tree("(min: 5, max: 4)", few), 8, here, "height"),
            (&tree("(min: 5, max: 25)", few), 8, here, "height"),
            (&tree(few, "(min: 0, max: 2)"), 8, here, "width"),
            (&tree(few, "(min: 1, max: 7)"), 8, here, "width"),
            (
                r#"Boulder(blocks: [], radius: (min: 1, max: 2))"#,
                8,
                here,
                "blocks",
            ),
            (
                r#"Boulder(blocks: ["rock"], radius: (min: 1, max: 7))"#,
                8,
                here,
                "radius",
            ),
            (
                r#"Stack(block: "bud", height: (min: 0, max: 2))"#,
                8,
                here,
                "height",
            ),
        ] {
            let error = load(&format!(r#"{{"bad": {}}}"#, feature(shape, every, rest)));
            let error = error.map(|_| ()).unwrap_err();
            assert!(
                error.contains(says) && error.contains("bad"),
                "{shape} {rest}: {error}"
            );
        }
    }

    #[test]
    fn chances_of_what_shares_its_spots_add_up_to_one_at_most() {
        let plant = |every, chance: f32| {
            let biomes = format!(r#"biomes: {{"here": {chance}}}"#);
            feature(r#"Plant(block: "bud")"#, every, &biomes)
        };
        let tree = feature(TREE, 4, r#"biomes: {"here": 0.9}"#);
        let (some, more, other) = (plant(4, 0.6), plant(4, 0.5), plant(8, 0.5));
        let text = format!(r#"{{"a": {some}, "b": {more}, "c": {tree}}}"#);
        let error = load(&text).map(|_| ()).unwrap_err();
        for says in ["`b`", "`here`", "more than 1"] {
            assert!(error.contains(says), "{error}");
        }
        // Another kind and another `every` have spots of their own.
        load(&format!(r#"{{"a": {some}, "b": {other}, "c": {tree}}}"#)).unwrap();
        // Ten tenths are a little more than one.
        let tenths = (0..10).map(|i| format!(r#""{i}": {}"#, plant(1, 0.1)));
        let tenths: Vec<_> = tenths.collect();
        load(&format!("{{{}}}", tenths.join(","))).unwrap();
    }

    /// The largest of each shape that a pack may ask for.
    #[test]
    fn nothing_reaches_further_than_a_column() {
        let largest = |max| Extent { min: 1, max };
        let shapes = [
            FeatureShape::Ruin {
                walls: vec![()],
                floor: vec![()],
                side: largest(RUIN_SIDES[1]),
                height: largest(MAX_HEIGHT),
            },
            FeatureShape::Tree {
                crown: Crown::Clouds,
                trunk: (),
                leaves: (),
                height: largest(MAX_HEIGHT),
                width: largest(MAX_CROWN),
            },
            FeatureShape::Tree {
                crown: Crown::Tiers,
                trunk: (),
                leaves: (),
                height: largest(MAX_HEIGHT),
                width: largest(MAX_CROWN),
            },
            FeatureShape::Boulder {
                blocks: vec![()],
                radius: largest(MAX_RADIUS),
            },
        ];
        for shape in shapes {
            assert!(shape.reach() <= outcrop_types::SECTION_SIZE, "{shape:?}");
        }
    }
}
