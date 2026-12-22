//! Voxel storage: copy-on-write sections, light and columns.
//!
//! The public API of [`Section`], [`LightSection`] and [`Column`] is a contract. The storage
//! behind it is a plain array for now; PR-101 replaces it with bit-packed palettes.

mod column;
mod light_section;
mod section;

pub use column::{Column, ColumnStage};
pub use light_section::{Light, LightSection};
pub use section::Section;
