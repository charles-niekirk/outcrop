//! The authoritative server: 20 ticks per second, entities, block updates and survival rules.
//!
//! [`Server::start`] runs a [`Sim`] on its own thread; clients reach it through
//! [`ServerHandle::connect`] and exchange messages, nothing else. A [`Sim`] can also be driven by
//! hand, one [`tick`](Sim::tick) at a time, which is what tests and benches do.
//!
//! A tick runs the systems listed in `schedule`, in that order: read the clients' messages,
//! simulate, send. To add a system, write a module and add a line there. Systems that act on
//! messages find them in `Client::inbox`.

mod blocks;
mod chunks;
mod clock;
mod deeds;
mod edit;
pub mod inventory;
mod light;
mod mining;
mod persistence;
mod player_move;
mod rings;
mod schedule;
mod server;
mod session;
mod sim;
mod survival;
mod time;
mod transport;
mod view;

pub use clock::TickStats;
pub use mining::wear_tool;
pub use server::{Server, ServerConfig, ServerHandle};
pub use sim::Sim;
pub use survival::DamageSource;
pub use transport::TransportKind;
pub use view::{COLUMNS_PER_TICK, MAX_VIEW_DISTANCE, UNLOAD_MARGIN};
