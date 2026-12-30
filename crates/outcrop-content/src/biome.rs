//! Biomes: where they lie, what the ground is made of there, and which colours things take on.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use outcrop_types::{BiomeId, BlockState, Result};
use serde::Deserialize;

use crate::block::{BlockRegistry, Tint};
use crate::load::{Definition, Source, Sources, content_error};

/// How many blocks from the surface down rules can reach.
pub const MAX_SURFACE_DEPTH: u8 = 16;
/// How far from water [`SurfaceRule::shore`] can tell, in blocks.
pub const MAX_SHORE: f32 = 16.0;

/// The last number is [`BiomeId::UNKNOWN`].
const MAX_BIOMES: usize = BiomeId::UNKNOWN.index();
const MAX_RULES: usize = 64;
/// Far more than any block state string needs.
const MAX_STATE_BYTES: usize = 256;

/// From one number to another, both included. An end that is left out is open.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Span {
    pub min: f32,
    pub max: f32,
}

impl Span {
    pub const ALL: Self = Self {
        min: f32::NEG_INFINITY,
        max: f32::INFINITY,
    };

    #[inline]
    pub fn contains(&self, value: f32) -> bool {
        self.min <= value && value <= self.max
    }

    /// How far outside `value` is. 0 inside.
    #[inline]
    pub fn distance(&self, value: f32) -> f32 {
        if value < self.min {
            self.min - value
        } else if value > self.max {
            value - self.max
        } else {
            0.0
        }
    }

    /// Whether every value is inside.
    pub fn is_all(&self) -> bool {
        *self == Self::ALL
    }

    pub(crate) fn check(&self, what: &str) -> Result<(), String> {
        // Also refuses what is no number.
        if self.min <= self.max && self.min < f32::INFINITY && self.max > f32::NEG_INFINITY {
            Ok(())
        } else {
            Err(format!("{what}: min has to be at most max"))
        }
    }
}

impl Default for Span {
    fn default() -> Self {
        Self::ALL
    }
}

/// The climate that a biome is made for. Every value there is lies between -1 and 1.
///
/// A place gets the biome whose spans are nearest: the one with the least sum of the squared
/// distances. Of two that are equally near it is the first by name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ClimateTarget {
    /// -1 is the coldest.
    pub temperature: Span,
    /// -1 is the driest.
    pub humidity: Span,
    /// -1 is the middle of an ocean, 0 the coast, 1 far inland.
    pub continentalness: Span,
    /// -1 is mountainous, 1 is worn flat.
    pub erosion: Span,
}

/// How much of the shape that the climate gives the land is there, 0 to 1.
///
/// Where one biome ends and another begins, one goes over into the other within 32 blocks.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Relief {
    /// Rolling ground.
    pub hills: f32,
    /// Cliffs and overhangs.
    pub crags: f32,
}

impl Default for Relief {
    fn default() -> Self {
        Self {
            hills: 1.0,
            crags: 1.0,
        }
    }
}

/// sRGB colours that blocks with a [`Tint`] take on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BiomeColours {
    pub grass: [u8; 3],
    pub foliage: [u8; 3],
    pub water: [u8; 3],
}

/// What a place is made of where no [`SurfaceRule`] says something else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ground {
    /// The lowest layer of the world.
    pub floor: BlockState,
    /// All other ground.
    pub rock: BlockState,
    /// What fills the open up to the height of the sea.
    pub sea: BlockState,
    /// What fills caves near the bottom of the world. Air if the pack names nothing.
    pub deep: BlockState,
}

/// Lays a block on the ground where all its conditions hold.
///
/// All conditions are about the surface: the highest block of ground under something open, which
/// may also be the bottom of a cave. Each layer below it goes by the first rule that holds and
/// reaches down to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceRule {
    pub block: BlockState,
    /// How many layers it reaches down, counting the surface. At most [`MAX_SURFACE_DEPTH`].
    pub depth: u8,
    /// The height of the surface, as the world y of its block.
    pub height: Span,
    /// How steep it is, in blocks up per block along.
    pub slope: Span,
    /// Noise between -1 and 1 in patches some 30 blocks wide.
    pub noise: Span,
    /// Blocks to the nearest place that lies below the sea, or infinity if it is further away
    /// than [`MAX_SHORE`]. Goes by the lie of the land and not by single blocks.
    pub shore: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BiomeProps {
    pub climate: ClimateTarget,
    pub relief: Relief,
    pub colours: BiomeColours,
    pub ground: Ground,
    /// In order: the first that holds counts.
    pub surface: Vec<SurfaceRule>,
}

/// A biome as written in a pack.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BiomeDef {
    #[serde(default)]
    climate: ClimateTarget,
    #[serde(default)]
    relief: Relief,
    colours: BiomeColours,
    ground: GroundDef,
    #[serde(default)]
    surface: Vec<RuleDef>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GroundDef {
    floor: String,
    rock: String,
    sea: String,
    #[serde(default)]
    deep: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleDef {
    block: String,
    #[serde(default = "one")]
    depth: u8,
    #[serde(default)]
    height: Span,
    #[serde(default)]
    slope: Span,
    #[serde(default)]
    noise: Span,
    #[serde(default)]
    shore: Span,
}

fn one() -> u8 {
    1
}

impl Definition for BiomeDef {
    fn check(&self) -> Result<(), String> {
        let climate = &self.climate;
        climate.temperature.check("temperature")?;
        climate.humidity.check("humidity")?;
        climate.continentalness.check("continentalness")?;
        climate.erosion.check("erosion")?;
        for (what, share) in [("hills", self.relief.hills), ("crags", self.relief.crags)] {
            if !(0.0..=1.0).contains(&share) {
                return Err(format!("{what}: is from 0 to 1"));
            }
        }
        if self.surface.len() > MAX_RULES {
            return Err(format!("surface: at most {MAX_RULES} rules"));
        }
        let ground = &self.ground;
        let ground = [&ground.floor, &ground.rock, &ground.sea]
            .into_iter()
            .chain(&ground.deep);
        let blocks = self.surface.iter().map(|rule| &rule.block).chain(ground);
        if blocks.into_iter().any(|name| name.len() > MAX_STATE_BYTES) {
            return Err(format!("a block state is at most {MAX_STATE_BYTES} bytes"));
        }
        for (i, rule) in self.surface.iter().enumerate() {
            let check = || {
                if !(1..=MAX_SURFACE_DEPTH).contains(&rule.depth) {
                    return Err(format!("depth: is from 1 to {MAX_SURFACE_DEPTH}"));
                }
                if rule.shore.max.is_finite() && rule.shore.max > MAX_SHORE {
                    return Err(format!("shore: max is at most {MAX_SHORE}"));
                }
                rule.height.check("height")?;
                rule.slope.check("slope")?;
                rule.noise.check("noise")?;
                rule.shore.check("shore")
            };
            check().map_err(|message| format!("surface rule {}: {message}", i + 1))?;
        }
        Ok(())
    }
}

/// All biomes, numbered by name.
#[derive(Debug)]
pub struct BiomeRegistry {
    props: Vec<BiomeProps>,
    names: Vec<String>,
    by_name: HashMap<String, BiomeId>,
    tints: Arc<BiomeTints>,
}

impl BiomeRegistry {
    pub(crate) fn build(sources: Sources<BiomeDef>, blocks: &BlockRegistry) -> Result<Self> {
        let mut props = Vec::with_capacity(sources.len());
        let mut names = Vec::with_capacity(sources.len());
        let mut by_name = HashMap::with_capacity(sources.len());
        for (name, Source { def, file }) in sources {
            let fail = |message: String| content_error(&file, format!("biome `{name}`: {message}"));
            let state = |block: &str| {
                let state = blocks.state(block);
                state.ok_or_else(|| fail(format!("unknown block state `{block}`")))
            };
            if props.len() == MAX_BIOMES {
                return Err(fail("too many biomes".into()));
            }
            let rule = |rule: &RuleDef| {
                Ok(SurfaceRule {
                    block: state(&rule.block)?,
                    depth: rule.depth,
                    height: rule.height,
                    slope: rule.slope,
                    noise: rule.noise,
                    shore: rule.shore,
                })
            };
            by_name.insert(name.clone(), BiomeId(props.len() as u8));
            props.push(BiomeProps {
                climate: def.climate,
                relief: def.relief,
                colours: def.colours,
                ground: Ground {
                    floor: state(&def.ground.floor)?,
                    rock: state(&def.ground.rock)?,
                    sea: state(&def.ground.sea)?,
                    deep: (def.ground.deep.as_deref())
                        .map(state)
                        .transpose()?
                        .unwrap_or(BlockState::AIR),
                },
                surface: def.surface.iter().map(rule).collect::<Result<_>>()?,
            });
            names.push(name);
        }
        let colours: Vec<_> = props.iter().map(|props| props.colours).collect();
        Ok(Self {
            tints: Arc::new(BiomeTints::new(&colours)),
            props,
            names,
            by_name,
        })
    }

    /// `None` for [`BiomeId::UNKNOWN`] and any other id that is not from this registry.
    pub fn get(&self, biome: BiomeId) -> Option<&BiomeProps> {
        self.props.get(biome.index())
    }

    pub fn id(&self, name: &str) -> Option<BiomeId> {
        self.by_name.get(name).copied()
    }

    pub fn name(&self, biome: BiomeId) -> Option<&str> {
        self.names.get(biome.index()).map(String::as_str)
    }

    /// In the order of their ids.
    pub fn iter(&self) -> std::slice::Iter<'_, BiomeProps> {
        self.props.iter()
    }

    /// The colours of all biomes, as quads name them.
    pub fn tints(&self) -> &Arc<BiomeTints> {
        &self.tints
    }

    pub fn len(&self) -> usize {
        self.props.len()
    }

    pub fn is_empty(&self) -> bool {
        self.props.is_empty()
    }
}

/// sRGB by [`Tint`], where no biome is known. The palette of [`BiomeTints`] begins with them, so
/// `Tint::Grass as u8` is a number in it.
pub const DEFAULT_TINTS: [[u8; 3]; TINTS] = [
    [0xFF, 0xFF, 0xFF],
    [0x8E, 0xB5, 0x57],
    [0x6C, 0x9C, 0x46],
    [0x4A, 0x7F, 0xC4],
    [0xFF, 0x7A, 0x24],
];
const TINTS: usize = 5;

/// Colours in the palette: all that the 8 bits of a quad can name.
pub const PALETTE: usize = 256;

/// Steps between two biomes that the palette tries to have: those of 5×5 blocks.
const STEPS: usize = 25;
/// Colours to choose the palette from, about. Keeps packs with very many biomes quick to load.
const CANDIDATES: usize = 20_000;

/// Turns the colours of biomes into numbers of a palette of 256 colours that all share.
///
/// Biomes blend into each other, and all the colours in between would be too many. So the palette
/// has those of the biomes themselves, exactly, and then those between any two that are furthest
/// from all it has already. What is blended gets the nearest. That depends only on the content.
#[derive(Debug)]
pub struct BiomeTints {
    palette: [[u8; 3]; PALETTE],
    /// How much of the palette is in use.
    len: usize,
    /// By biome and [`Tint`]: the colour, and its number.
    biomes: Vec<[([u8; 3], u8); TINTS]>,
}

impl BiomeTints {
    fn new(biomes: &[BiomeColours]) -> Self {
        let mut tints = Self {
            palette: [DEFAULT_TINTS[0]; PALETTE],
            len: TINTS,
            biomes: Vec::with_capacity(biomes.len()),
        };
        tints.palette[..TINTS].copy_from_slice(&DEFAULT_TINTS);

        let kinds = |b: &BiomeColours| [b.grass, b.foliage, b.water];
        // Sorted and each once, so that nothing depends on how they are found.
        let own: BTreeSet<_> = biomes.iter().flat_map(kinds).collect();
        tints.add_furthest(own.into_iter().collect());
        let pairs = biomes.len() * biomes.len().saturating_sub(1) / 2 * 3;
        let steps = (CANDIDATES / pairs.max(1)).clamp(2, STEPS) as u32;
        let mut between = BTreeSet::new();
        for (i, a) in biomes.iter().enumerate() {
            for b in &biomes[i + 1..] {
                for (a, b) in kinds(a).into_iter().zip(kinds(b)) {
                    let mix = |step: u32| {
                        let share = |c: usize| {
                            let sum = u32::from(a[c]) * (steps - step) + u32::from(b[c]) * step;
                            mean(sum, steps)
                        };
                        [share(0), share(1), share(2)]
                    };
                    between.extend((1..steps).map(mix));
                }
            }
        }
        tints.add_furthest(between.into_iter().collect());

        for colours in biomes {
            let kinds = kinds(colours);
            let of = std::array::from_fn(|tint| {
                let colour = match tint {
                    1..=3 => kinds[tint - 1],
                    _ => DEFAULT_TINTS[tint],
                };
                (colour, tints.nearest(colour))
            });
            tints.biomes.push(of);
        }
        tints
    }

    /// Adds the colour that is furthest from all in the palette, again and again, until there is
    /// no more room or all are in it.
    fn add_furthest(&mut self, colours: Vec<[u8; 3]>) {
        let mut left: Vec<_> = colours.iter().map(|&c| (self.distance(c), c)).collect();
        while self.len < PALETTE {
            // The last of those that are equal, whichever that is: always the same.
            let Some(&(distance, colour)) = left.iter().max_by_key(|(distance, _)| *distance)
            else {
                return;
            };
            if distance == 0 {
                return;
            }
            self.palette[self.len] = colour;
            self.len += 1;
            for (distance, other) in &mut left {
                *distance = (*distance).min(apart(colour, *other));
            }
        }
    }

    fn distance(&self, colour: [u8; 3]) -> u32 {
        apart(self.palette[usize::from(self.nearest(colour))], colour)
    }

    /// The number of the colour that is most like this one. The lowest of those that are equal.
    pub fn nearest(&self, colour: [u8; 3]) -> u8 {
        let used = self.palette[..self.len].iter().zip(0_u8..=u8::MAX);
        let best = used.min_by_key(|&(&c, _)| apart(c, colour));
        best.map_or(0, |(_, number)| number)
    }

    /// sRGB by number, for the renderer. Numbers that are not in use are white.
    pub fn palette(&self) -> &[[u8; 3]; PALETTE] {
        &self.palette
    }

    /// Whether the biome decides about the colour of this tint.
    pub const fn is_by_biome(tint: Tint) -> bool {
        matches!(tint, Tint::Grass | Tint::Foliage | Tint::Water)
    }

    /// The colour of a tint in a biome, sRGB.
    #[inline]
    pub fn colour(&self, tint: Tint, biome: BiomeId) -> [u8; 3] {
        match self.biomes.get(biome.index()) {
            Some(tints) => tints[tint as usize].0,
            None => DEFAULT_TINTS[tint as usize],
        }
    }

    /// The number of a tint in a place that has only this biome around it.
    #[inline]
    pub fn number(&self, tint: Tint, biome: BiomeId) -> u8 {
        match self.biomes.get(biome.index()) {
            Some(tints) => tints[tint as usize].1,
            None => tint as u8,
        }
    }

    /// The number of the mean of `count` colours, of which this is the sum.
    pub fn blended(&self, sum: [u32; 3], count: u32) -> u8 {
        self.nearest(sum.map(|sum| mean(sum, count)))
    }
}

/// Rounded, halves up.
fn mean(sum: u32, count: u32) -> u8 {
    // Fits: no colour is larger than 255, and neither is their mean.
    ((2 * sum + count) / (2 * count).max(1)) as u8
}

/// The square of how far two colours are apart.
#[inline]
fn apart(a: [u8; 3], b: [u8; 3]) -> u32 {
    let square = |c: usize| {
        let apart = i32::from(a[c]) - i32::from(b[c]);
        (apart * apart) as u32
    };
    square(0) + square(1) + square(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colours(n: u32) -> BiomeColours {
        let colour = |salt: u32| {
            let [r, g, b, _] = (n * 3 + salt).wrapping_mul(0x9E37_79B9).to_le_bytes();
            [r, g, b]
        };
        BiomeColours {
            grass: colour(0),
            foliage: colour(1),
            water: colour(2),
        }
    }

    #[test]
    fn without_biomes_there_are_the_default_colours() {
        let tints = BiomeTints::new(&[]);
        assert_eq!(tints.palette()[..TINTS], DEFAULT_TINTS);
        let all = [
            Tint::None,
            Tint::Grass,
            Tint::Foliage,
            Tint::Water,
            Tint::Lava,
        ];
        for (i, tint) in all.into_iter().enumerate() {
            assert_eq!(usize::from(tints.number(tint, BiomeId::UNKNOWN)), i);
            assert_eq!(tints.colour(tint, BiomeId(0)), DEFAULT_TINTS[i]);
        }
    }

    /// The biomes' own colours are exact, and those between two are close.
    #[test]
    fn six_biomes_fit_with_all_between_them() {
        let biomes: Vec<_> = (0..6).map(colours).collect();
        let tints = BiomeTints::new(&biomes);
        assert_eq!(tints.len, PALETTE);
        for (i, a) in biomes.iter().enumerate() {
            let id = BiomeId(i as u8);
            for (tint, own) in [(Tint::Grass, a.grass), (Tint::Water, a.water)] {
                let number = tints.number(tint, id);
                assert_eq!(tints.palette()[usize::from(number)], own);
                assert_eq!(tints.blended(own.map(|c| u32::from(c) * 25), 25), number);
            }
            for b in &biomes[i + 1..] {
                for step in 0..=25 {
                    let sum = std::array::from_fn(|c| {
                        u32::from(a.grass[c]) * (25 - step) + u32::from(b.grass[c]) * step
                    });
                    let shown = tints.palette()[usize::from(tints.blended(sum, 25))];
                    let off = apart(shown, sum.map(|c| mean(c, 25)));
                    // These colours are far apart, those of real biomes are not.
                    assert!(off <= 24 * 24, "{off}");
                }
            }
        }
    }

    #[test]
    fn more_colours_than_the_palette_holds_get_the_nearest() {
        let biomes: Vec<_> = (0..MAX_BIOMES as u32).map(colours).collect();
        let tints = BiomeTints::new(&biomes);
        assert_eq!(tints.len, PALETTE);
        for (i, biome) in biomes.iter().enumerate() {
            let number = tints.number(Tint::Foliage, BiomeId(i as u8));
            assert_eq!(number, tints.nearest(biome.foliage));
            let shown = tints.palette()[usize::from(number)];
            assert!(apart(shown, biome.foliage) < 50 * 50);
        }
    }
}
