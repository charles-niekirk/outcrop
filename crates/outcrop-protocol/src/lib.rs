//! Contract between client and server: messages, transports, storage and generation traits.
//!
//! The client and the server share no mutable state. Everything that crosses between them is a
//! [`ClientMsg`] or a [`ServerMsg`], so a real network can replace the in-process transport.
//! Like `outcrop-types`, changes here are **additive only**: append enum variants at the end.

mod messages;
mod traits;

pub use messages::{ClientMsg, FallingBlock, MoveInput, PROTOCOL_VERSION, ServerMsg};
pub use traits::{
    ClientTransport, ColumnGenerator, PlayerData, ServerTransport, WorldMeta, WorldStore,
};
