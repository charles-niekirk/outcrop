//! Turns sections into quads and face connectivity. No GPU code.
//!
//! [`mesh_section`] reads a [`Neighbourhood`] snapshot and fills a [`SectionMesh`]. The bits of a
//! [`Quad`] are a contract with the terrain shader: see [`layout`]. It also says which faces of the
//! section see each other through it, see [`FaceLinks`].
//!
//! Grass, leaves and water have the colours of the biomes around them, if the snapshot has any: see
//! [`Neighbourhood::with_biomes`].
//!
//! What is not made of whole block faces, such as stairs and water, becomes [`ModelQuad`]s, whose
//! bits [`model_layout`] describes.

mod mesher;
mod models;
mod neighbourhood;
mod quad;
mod single;
mod tint;
mod visibility;

pub use mesher::{Scratch, SectionMesh, mesh_section};
pub use models::{FLUID_REACH, ModelCorner, ModelFields, ModelQuad, model_layout};
pub use neighbourhood::Neighbourhood;
// The surface that the camera and the server go by.
pub use outcrop_world::{FluidSurface, fluid_surface};
pub use quad::{Quad, QuadFields, layout};
pub use single::{mesh_block, mesh_picture};
pub use visibility::{FaceLinks, connectivity};
