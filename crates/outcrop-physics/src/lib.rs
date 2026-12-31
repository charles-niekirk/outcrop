//! Box-against-voxel movement shared by client prediction and the server.
//!
//! A body is a box standing on its feet. [`step`] moves one on by one time step: walking,
//! jumping, falling, swimming, stepping up ledges and, when sneaking, staying on them. It is
//! pure: the same state, intent, world and time step always give the same result, so the client
//! can predict what the server will find.
//!
//! The world is anything that is a [`CollisionWorld`]. [`Voxels`] makes one of blocks and the
//! content registry, which is what both sides use.
//!
//! Flying players have no body here: they pass through everything, and the client moves them.

mod body;
mod check;
mod collide;
mod edit;
mod motion;
mod world;

pub use body::{Body, BodyState, MoveIntent};
pub use check::is_possible_move;
pub use collide::{Aabb, EPSILON, Moved, collides, is_supported, move_box};
pub use edit::{
    REACH, distance_to, enter, footing, is_breakable, is_in_the_way, is_target, joined_around,
    looks_of, outline_of, place_at, placed_state,
};
pub use motion::{
    CLIMB_SPEED, CURRENT_SPEED, GRAVITY, SINK_SPEED, SWIM_SPEED, TERMINAL_SPEED, in_fluid, step,
};
pub use world::{Cell, CollisionWorld, FULL, Voxels, boxes_of};

/// How far the eyes of a player are above the feet, in blocks.
pub const EYE_HEIGHT: f64 = 1.62;
