//! One step of a body: what it wants, gravity and water, then the world's say.

use glam::DVec3;
use outcrop_types::BlockPos;

use crate::collide::sweep;
use crate::{
    Aabb, Body, BodyState, CollisionWorld, EPSILON, MoveIntent, Moved, collides, is_supported,
    move_box,
};

/// Blocks per second, per second.
pub const GRAVITY: f64 = 28.0;
/// Falling gets no faster than this.
pub const TERMINAL_SPEED: f64 = 60.0;
/// Blocks per second upwards with jump held in water.
pub const SWIM_SPEED: f64 = 3.0;
/// Blocks per second downwards in water, and twice as much with sneak held.
pub const SINK_SPEED: f64 = 2.0;
/// Upwards speed out of water onto a ledge.
pub const CLIMB_SPEED: f64 = 9.6;
/// No body is faster along any axis, whatever brought it up to speed.
const MAX_SPEED: f64 = 100.0;

/// Per second: how much of the difference to the wanted speed goes. On the ground a body
/// answers at once, in the air it keeps most of its way.
const GROUND_RESPONSE: f64 = 14.0;
const AIR_RESPONSE: f64 = 4.0;
const WATER_RESPONSE: f64 = 6.0;
/// Blocks per second that flowing water takes a body along, if it drifts.
pub const CURRENT_SPEED: f64 = 1.4;
/// Walking in water is this much slower.
const WATER_SPEED: f64 = 0.5;
/// Water above this height over the feet carries the body.
const SWIM_DEPTH: f64 = 0.4;
/// A swimmer climbs out if there is room this much higher up.
const LEDGE: f64 = 1.5;
/// How much a sneaking body shortens its way at a time until it stays on the ledge.
const LEDGE_SHRINK: f64 = 0.05;
const LONGEST_STEP: f64 = 1.0;
/// Slower than this, a body that wants to stand does.
const REST_SPEED: f64 = 1.0e-3;

/// Moves the body on by `dt` seconds. It walks or swims as `input` says, falls, and stops at
/// what is solid in `world`.
///
/// Nothing happens while the body is in a part of the world that is not loaded.
pub fn step(state: &mut BodyState, input: &MoveIntent, world: &impl CollisionWorld, dt: f64) {
    if !state.position.is_finite() || !(dt > 0.0 && dt <= LONGEST_STEP) {
        return;
    }
    let body = state.body;
    let area = state.bounds();
    let Surroundings {
        known,
        wet,
        deep,
        flow,
    } = surroundings(world, &area);
    if !known {
        state.velocity = DVec3::ZERO;
        return;
    }

    let sane = |speed: f64| {
        if speed.is_nan() {
            0.0
        } else {
            speed.clamp(-MAX_SPEED, MAX_SPEED)
        }
    };
    let mut velocity = DVec3::new(
        sane(state.velocity.x),
        sane(state.velocity.y),
        sane(state.velocity.z),
    );

    // Where to, along the ground.
    let response = if wet {
        WATER_RESPONSE
    } else if state.on_ground {
        GROUND_RESPONSE
    } else {
        AIR_RESPONSE
    };
    let share = (response * dt).min(1.0);
    let mut wanted = wanted(&body, input, wet);
    if body.drifts {
        wanted += current(flow);
    }
    velocity.x += (wanted.x - velocity.x) * share;
    velocity.z += (wanted.z - velocity.z) * share;
    // Otherwise it would creep on for ever.
    let slow = velocity.x * velocity.x + velocity.z * velocity.z < REST_SPEED * REST_SPEED;
    if wanted == DVec3::ZERO && slow {
        (velocity.x, velocity.z) = (0.0, 0.0);
    }

    // Up and down.
    let mut rise;
    if deep {
        let goal = if input.jump {
            SWIM_SPEED
        } else if input.sneak {
            -2.0 * SINK_SPEED
        } else {
            -SINK_SPEED
        };
        velocity.y += (goal - velocity.y) * share;
        rise = velocity.y * dt;
    } else {
        if input.jump && state.on_ground {
            velocity.y = body.jump_speed();
        }
        // Gravity does not speed up a fall beyond the terminal speed, and does not slow down
        // one that is faster already.
        let after = (velocity.y - GRAVITY * dt).max(velocity.y.min(-TERMINAL_SPEED));
        rise = (velocity.y + after) / 2.0 * dt;
        velocity.y = after;
    }
    let mut way = DVec3::new(velocity.x * dt, 0.0, velocity.z * dt);
    if wet && input.jump && may_climb_out(world, &area, way) {
        velocity.y = CLIMB_SPEED;
        rise = velocity.y * dt;
    }
    if input.sneak && state.on_ground && !deep && rise <= 0.0 {
        way = stay_on_ledge(world, &area, way, body.step_height);
        // Otherwise the speed would carry the body over the edge once it stops sneaking.
        if way.x == 0.0 {
            velocity.x = 0.0;
        }
        if way.z == 0.0 {
            velocity.z = 0.0;
        }
    }
    way.y = rise;

    let mut moved = move_box(world, area, way);
    let mut stepped = false;
    if state.on_ground && way.y <= 0.0 && (moved.blocked[0] || moved.blocked[2]) {
        let over = step_up(world, &area, way, body.step_height);
        let far = |delta: DVec3| delta.x * delta.x + delta.z * delta.z;
        if far(over.delta) > far(moved.delta) + EPSILON {
            moved = over;
            stepped = true;
        }
    }

    state.position += moved.delta;
    state.on_ground = stepped || (moved.blocked[1] && way.y < 0.0);
    for axis in 0..3 {
        if moved.blocked[axis] {
            velocity[axis] = 0.0;
        }
    }
    state.velocity = velocity;
}

/// The speed along the ground that the body is after.
fn wanted(body: &Body, input: &MoveIntent, wet: bool) -> DVec3 {
    let axis = |value: f32| {
        if value.is_nan() {
            0.0
        } else {
            f64::from(value.clamp(-1.0, 1.0))
        }
    };
    let yaw = f64::from(input.yaw);
    // The same on every system, unlike `f64::sin_cos`.
    let (sin, cos) = if yaw.is_finite() {
        libm::sincos(yaw)
    } else {
        (0.0, 1.0)
    };
    let (forward, strafe) = (axis(input.forward), axis(input.strafe));
    let way = DVec3::new(sin, 0.0, -cos) * forward + DVec3::new(cos, 0.0, sin) * strafe;
    // In water, sneak means down and not slow.
    let speed = if input.sneak && !wet {
        body.sneak_speed
    } else if input.sprint {
        body.sprint_speed
    } else {
        body.walk_speed
    };
    let drag = if wet { WATER_SPEED } else { 1.0 };
    way.clamp_length_max(1.0) * speed * drag
}

struct Surroundings {
    known: bool,
    /// Some of the body is in a fluid.
    wet: bool,
    /// Enough of it to swim.
    deep: bool,
    /// The [`Cell::flow`] of all of it, added up.
    flow: [i32; 2],
}

/// Whether any of the box is in a fluid.
pub fn in_fluid(world: &impl CollisionWorld, area: &Aabb) -> bool {
    surroundings(world, area).wet
}

/// How fast the water takes a body along, if it flows.
fn current([x, z]: [i32; 2]) -> DVec3 {
    let way = DVec3::new(f64::from(x), 0.0, f64::from(z));
    way.normalize_or_zero() * CURRENT_SPEED
}

fn surroundings(world: &impl CollisionWorld, area: &Aabb) -> Surroundings {
    let range = |axis: usize| {
        (area.min[axis] + EPSILON).floor() as i32..=(area.max[axis] - EPSILON).floor() as i32
    };
    let swim_line = (area.min.y + SWIM_DEPTH).floor() as i32;
    let mut found = Surroundings {
        known: true,
        wet: false,
        deep: false,
        flow: [0; 2],
    };
    for y in range(1) {
        for z in range(2) {
            for x in range(0) {
                let cell = world.cell(BlockPos::new(x, y, z));
                found.known &= cell.known;
                found.wet |= cell.fluid;
                found.deep |= cell.fluid && y >= swim_line;
                found.flow[0] += i32::from(cell.flow[0]);
                found.flow[1] += i32::from(cell.flow[1]);
            }
        }
    }
    found
}

/// Whether the way ahead is blocked, but free a ledge higher up.
fn may_climb_out(world: &impl CollisionWorld, area: &Aabb, way: DVec3) -> bool {
    (way.x != 0.0 || way.z != 0.0)
        && collides(world, &area.translated(way))
        && !collides(world, &area.translated(way + DVec3::Y * LEDGE))
}

/// Up, along and down again: the way over a ledge of at most `height`.
pub(crate) fn step_up(world: &impl CollisionWorld, area: &Aabb, way: DVec3, height: f64) -> Moved {
    let up = sweep(world, area, 1, height);
    let raised = area.translated(DVec3::Y * up);
    let mut moved = move_box(world, raised, DVec3::new(way.x, 0.0, way.z));
    let along = raised.translated(moved.delta);
    // As far down as gravity would have taken it from where it began.
    let down = sweep(world, &along, 1, way.y.min(0.0) - up);
    moved.delta.y = up + down;
    moved.blocked[1] = down != way.y.min(0.0) - up;
    moved
}

/// Shortens `way` until there is still something to stand on at the end of it.
fn stay_on_ledge(world: &impl CollisionWorld, area: &Aabb, way: DVec3, depth: f64) -> DVec3 {
    let holds =
        |x: f64, z: f64| is_supported(world, &area.translated(DVec3::new(x, 0.0, z)), depth);
    let shorter = |value: f64| {
        if value.abs() <= LEDGE_SHRINK {
            0.0
        } else {
            value - LEDGE_SHRINK.copysign(value)
        }
    };
    let DVec3 { mut x, mut z, .. } = way;
    while x != 0.0 && !holds(x, 0.0) {
        x = shorter(x);
    }
    while z != 0.0 && !holds(0.0, z) {
        z = shorter(z);
    }
    // Over a corner, each alone may hold, but not both together.
    while (x != 0.0 || z != 0.0) && !holds(x, z) {
        (x, z) = (shorter(x), shorter(z));
    }
    DVec3::new(x, 0.0, z)
}
