//! Voxel storage: copy-on-write sections, light and columns, and the queries on them.
//!
//! The public API of [`Section`], [`LightSection`] and [`Column`] is a contract. How they store
//! their voxels is not: see `Repr` in each module.

mod column;
mod fluid;
mod light;
mod light_section;
mod packed;
mod palette;
mod pending;
mod ray;
mod section;
mod wire;

pub use column::{Column, ColumnStage};
pub use fluid::{FULL_FLUID, FluidSurface, fluid_height, fluid_surface};
pub use light::{LightUpdater, LightWorld, light_column};
pub use light_section::{Light, LightSection};
pub use pending::{Pending, PendingFall, PendingItem, PendingTick};
pub use ray::{RayHit, raycast};
pub use section::Section;
