//! The order of a tick.

use bevy_ecs::prelude::*;
use bevy_ecs::schedule::{ScheduleLabel, SingleThreadedExecutor};

use crate::{chunks, edit, light, persistence, player_move, session, view};

#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct Tick;

/// Every system, one line each, in the order they run. Work that can run in parallel goes to the
/// job pool, not into parallel systems, so that a tick always does the same things in the same
/// order.
pub(crate) fn build() -> Schedule {
    let mut schedule = Schedule::new(Tick);
    schedule.set_executor(SingleThreadedExecutor::new());
    let receive = (
        persistence::receive,
        session::receive,
        player_move::apply,
        view::follow,
    )
        .chain();
    // Whatever changes blocks goes before `light::update`. Players edit where they were before
    // they moved on, so that goes before the columns there are dropped.
    let simulate = (
        edit::apply,
        chunks::update_tickets,
        chunks::collect,
        light::update,
    )
        .chain();
    // Blocks before their light, and saving last, to see all of a tick.
    let send = (
        edit::send,
        light::send,
        view::stream_columns,
        persistence::save,
    )
        .chain();
    schedule.add_systems((receive, simulate, send).chain());
    schedule
}
