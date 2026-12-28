//! What blocks do by themselves. The server carries it out; here is only what the packs say.

use outcrop_types::{BlockId, BlockState};
use serde::Deserialize;

use crate::block::{Property, Shape};

/// The longest that a fluid may take from one block to the next: a minute.
const MAX_TICKS: u16 = 1200;

/// What a block does by itself, as in `behaviour: falls`. A block does at most one of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behaviour {
    /// Falls when nothing holds it from below.
    Falls,
    /// Flows.
    Fluid(Fluid),
    /// Spreads to blocks nearby, and dies where it is covered.
    Spreads(Spreads),
}

/// How a fluid flows. Its levels are those of [`Property::Level`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fluid {
    /// How many ticks it takes from one block to the next.
    pub ticks: u16,
    /// Its state at each level.
    pub levels: [BlockState; 8],
    /// Whether two sources next to a place make a third there.
    pub renews: bool,
    pub hardens: Option<Hardens>,
}

/// A fluid turns to stone where it touches another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hardens {
    /// The other fluid.
    pub by: BlockId,
    /// What a source becomes.
    pub source: BlockState,
    /// What becomes of the rest.
    pub flowing: BlockState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spreads {
    /// What it grows over, and what is left of it where it dies.
    pub over: BlockState,
}

/// A [`Behaviour`] as written in a pack, with names instead of blocks.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename = "behaviour")]
pub(crate) enum BehaviourDef {
    #[serde(rename = "falls")]
    Falls,
    #[serde(rename = "fluid")]
    Fluid {
        ticks: u16,
        #[serde(default)]
        renews: bool,
        #[serde(default)]
        hardens: Option<HardensDef>,
    },
    #[serde(rename = "spreads")]
    Spreads { over: String },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HardensDef {
    by: String,
    source: String,
    flowing: String,
}

impl BehaviourDef {
    /// What can be told without the other blocks.
    pub fn check(&self, shape: Shape, properties: &[Property]) -> Result<(), String> {
        match self {
            Self::Falls | Self::Spreads { .. } if shape == Shape::Fluid => {
                Err("behaviour: a fluid can only be `fluid(...)`".into())
            }
            // That is how one that falls is drawn.
            Self::Falls if shape != Shape::Cube => {
                Err("behaviour: only the shape `Cube` can be `falls`".into())
            }
            Self::Fluid { .. }
                if shape != Shape::Fluid || !properties.contains(&Property::Level) =>
            {
                Err("behaviour: `fluid` needs the shape `Fluid` and the property `Level`".into())
            }
            Self::Fluid { ticks, .. } if !(1..=MAX_TICKS).contains(ticks) => {
                Err(format!("behaviour: `ticks` is 1 to {MAX_TICKS}"))
            }
            _ => Ok(()),
        }
    }

    /// Looks up the names, for the block called `name`. `find` gives the state of a written one, and
    /// the block of it.
    pub fn resolve(
        &self,
        name: &str,
        find: impl Fn(&str) -> Option<(BlockId, BlockState)>,
    ) -> Result<Behaviour, String> {
        let find =
            |name: &str| find(name).ok_or_else(|| format!("behaviour: there is no block `{name}`"));
        Ok(match self {
            Self::Falls => Behaviour::Falls,
            Self::Fluid {
                ticks,
                renews,
                hardens,
            } => Behaviour::Fluid(Fluid {
                ticks: *ticks,
                levels: {
                    let mut levels = [BlockState::AIR; 8];
                    for (level, state) in levels.iter_mut().enumerate() {
                        *state = find(&format!("{name}[level={level}]"))?.1;
                    }
                    levels
                },
                renews: *renews,
                hardens: match hardens {
                    None => None,
                    Some(HardensDef {
                        by,
                        source,
                        flowing,
                    }) => Some(Hardens {
                        by: find(by)?.0,
                        source: find(source)?.1,
                        flowing: find(flowing)?.1,
                    }),
                },
            }),
            Self::Spreads { over } => Behaviour::Spreads(Spreads {
                over: find(over)?.1,
            }),
        })
    }
}
