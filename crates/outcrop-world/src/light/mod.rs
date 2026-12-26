//! Sky and block light.
//!
//! Both channels follow one rule: a voxel is as bright as the brightest of its neighbours, less
//! what entering it costs. That is its `light_filter`, but at least one, so light always fades.
//! The one exception is sky light falling into a clear block, which costs nothing. Sources are the
//! sky above the world and `light_emission`; a source inside a filtering or opaque block shines all
//! the same, because a block's filter only counts on the way in.
//!
//! Light never gets brighter on its way, and never comes back to where it was undimmed, so only one
//! light fits the blocks of a world. The order in which columns were lit or blocks changed does
//! not matter.
//! There are two ways to get there:
//!
//! - [`light_column`] lights a whole column from nothing, given the 8 around it.
//! - [`LightUpdater`] repairs the light around a block that changed.

mod column;
mod height;
mod update;

pub use column::light_column;
pub use update::{LightUpdater, LightWorld};

use outcrop_content::{BlockRegistry, StateProps};
use outcrop_types::{BlockState, SECTION_SIZE};

use crate::Light;

/// How far light can get sideways: from a source of 15 to a voxel at 1. Everything that matters
/// for a column is therefore in the 3×3 columns around it.
const REACH: i32 = Light::MAX as i32 - 1;
const _: () = assert!(REACH < SECTION_SIZE);

/// What light loses when it enters a block with this filter, but for falling sky light.
#[inline]
const fn loss(filter: u8) -> u8 {
    if filter == 0 { 1 } else { filter }
}

/// The two properties that light depends on, `emission << 4 | filter`.
#[inline]
const fn traits(props: &StateProps) -> u8 {
    (props.light_emission & 15) << 4 | (props.light_filter & 15)
}

/// [`traits`] of every state, by its number.
fn fill_traits(blocks: &BlockRegistry, out: &mut Vec<u8>) {
    out.clear();
    let states = (0..blocks.len()).map(|i| BlockState(i as u16));
    out.extend(states.map(|state| traits(blocks.props(state))));
}
