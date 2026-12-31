//! The order of a tick.

use bevy_ecs::prelude::*;
use bevy_ecs::schedule::{ScheduleLabel, SingleThreadedExecutor};

use crate::{
    blocks, chunks, deeds, edit, inventory, light, mining, persistence, session, survival, time,
    view,
};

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
        survival::silence,
        time::advance,
        deeds::apply,
        survival::live,
        survival::apply,
        survival::fates,
        view::follow,
    )
        .chain();
    // Whatever changes blocks goes before `light::update`. What players do comes even before
    // `update_tickets`: they may edit and then go far away in one tick, or leave, and the columns
    // are dropped only after that.
    let simulate = (
        chunks::update_tickets,
        chunks::collect,
        blocks::update,
        inventory::update_dropped,
        light::update,
    )
        .chain();
    // Blocks before their light, and saving last, to see all of a tick.
    let send = (
        edit::send,
        mining::send,
        blocks::send,
        light::send,
        inventory::send_dropped,
        inventory::send,
        view::stream_columns,
        persistence::save,
    )
        .chain();
    schedule.add_systems((receive, simulate, send).chain());
    schedule
}
