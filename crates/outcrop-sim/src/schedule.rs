//! The order of a tick.

use bevy_ecs::prelude::*;
use bevy_ecs::schedule::{ScheduleLabel, SingleThreadedExecutor};

use crate::{chunks, light, player_move, session, view};

#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct Tick;

/// Every system, one line each, in the order they run. Work that can run in parallel goes to the
/// job pool, not into parallel systems, so that a tick always does the same things in the same
/// order.
pub(crate) fn build() -> Schedule {
    let mut schedule = Schedule::new(Tick);
    schedule.set_executor(SingleThreadedExecutor::new());
    let receive = (session::receive, player_move::apply, view::follow).chain();
    let simulate = (
        chunks::update_tickets,
        chunks::collect,
        light::light_new_columns,
    )
        .chain();
    let send = (view::stream_columns,).chain();
    schedule.add_systems((receive, simulate, send).chain());
    schedule
}
