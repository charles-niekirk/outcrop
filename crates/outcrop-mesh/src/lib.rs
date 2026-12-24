//! Turns sections into quads and face connectivity. No GPU code.
//!
//! [`mesh_section`] reads a [`Neighbourhood`] snapshot and fills a [`SectionMesh`]. The bits of a
//! [`Quad`] are a contract with the terrain shader: see [`layout`].

mod mesher;
mod neighbourhood;
mod quad;

pub use mesher::{Scratch, SectionMesh, mesh_section};
pub use neighbourhood::Neighbourhood;
pub use quad::{Quad, QuadFields, layout};
