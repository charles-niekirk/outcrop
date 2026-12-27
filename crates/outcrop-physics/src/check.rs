//! Whether a move that somebody else claims can be true.

use glam::DVec3;
use outcrop_types::TICK_SECONDS;

use crate::collide::{enters, move_in_order, sweep};
use crate::{Body, CLIMB_SPEED, CollisionWorld, TERMINAL_SPEED, move_box};

/// How far the end of a move may be from where the server gets on the same way.
const TOLERANCE: f64 = 0.01;
/// How much faster than it can walk a body may seem.
const SPEED_MARGIN: f64 = 1.5;
const ORDERS: [[usize; 3]; 6] = [
    [1, 0, 2],
    [1, 2, 0],
    [0, 1, 2],
    [2, 1, 0],
    [0, 2, 1],
    [2, 0, 1],
];

/// Whether the one move from `from` to `to` is within what a tick allows: no further than the body
/// can go, not through anything, and into nothing that it was not in already.
///
/// Accepts every step of [`step`](crate::step) in the same world, so an honest client is never
/// corrected. It accepts more than that: each move is judged by itself, so nothing here makes a
/// body fall, and moves upwards or level through the air pass one after the other.
pub fn is_possible_move(world: &impl CollisionWorld, body: &Body, from: DVec3, to: DVec3) -> bool {
    let delta = to - from;
    if !delta.is_finite() {
        return false;
    }
    let along = body.sprint_speed.max(body.walk_speed) * SPEED_MARGIN * TICK_SECONDS;
    let up = body
        .step_height
        .max(body.jump_speed().max(CLIMB_SPEED) * TICK_SECONDS);
    let down = TERMINAL_SPEED * TICK_SECONDS;
    let reach = along + TOLERANCE;
    if delta.x * delta.x + delta.z * delta.z > reach * reach
        || delta.y > up + TOLERANCE
        || delta.y < -(down + TOLERANCE)
    {
        return false;
    }
    let area = body.bounds(from);
    if enters(world, &area, &body.bounds(to)) {
        return false;
    }
    let arrives = |moved: DVec3| (moved - delta).abs().max_element() <= TOLERANCE;
    ORDERS
        .into_iter()
        .any(|order| arrives(move_in_order(world, area, delta, order).delta))
        || {
            // Over a ledge, which no single order of axes describes.
            let raise = sweep(world, &area, 1, body.step_height);
            let raised = area.translated(DVec3::Y * raise);
            let moved = move_box(world, raised, DVec3::new(delta.x, 0.0, delta.z));
            let over = raised.translated(moved.delta);
            let fall = sweep(world, &over, 1, delta.y - raise);
            arrives(moved.delta + DVec3::Y * (raise + fall))
        }
}
