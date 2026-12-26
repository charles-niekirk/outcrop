//! Light. There is no light engine yet.

use std::sync::Arc;

use bevy_ecs::prelude::*;
use outcrop_world::ColumnStage;

use crate::chunks::Chunks;

/// Declares new columns lit as they are: generated columns carry full sky light everywhere.
/// PR-201 replaces this with real light. It is the only place that sets the stage.
pub(crate) fn light_new_columns(mut chunks: ResMut<Chunks>) {
    let mut arrived = std::mem::take(&mut chunks.arrived);
    for pos in arrived.drain(..) {
        if let Some(column) = chunks.get_mut(pos) {
            // Nobody else has the column yet, so this does not copy.
            Arc::make_mut(column).stage = ColumnStage::Lit;
        }
    }
    chunks.arrived = arrived;
}
