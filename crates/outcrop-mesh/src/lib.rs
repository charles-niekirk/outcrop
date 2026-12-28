//! Turns sections into quads and face connectivity. No GPU code.
//!
//! [`mesh_section`] reads a [`Neighbourhood`] snapshot and fills a [`SectionMesh`]. The bits of a
//! [`Quad`] are a contract with the terrain shader: see [`layout`]. It also says which faces of the
//! section see each other through it, see [`FaceLinks`].
//!
//! What is not made of whole block faces, such as stairs and water, becomes [`ModelQuad`]s, whose
//! bits [`model_layout`] describes.

mod mesher;
mod models;
mod neighbourhood;
mod quad;
mod visibility;

pub use mesher::{Scratch, SectionMesh, mesh_section};
pub use models::{
    FLUID_REACH, FluidSurface, ModelCorner, ModelFields, ModelQuad, fluid_surface, model_layout,
};
pub use neighbourhood::Neighbourhood;
pub use quad::{Quad, QuadFields, layout};
pub use visibility::{FaceLinks, connectivity};
