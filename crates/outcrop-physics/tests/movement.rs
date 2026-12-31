//! Jumping, stepping, sneaking, sliding and swimming, on worlds made for each.

mod common;

use common::{Block, EAST, World, player, run, standing, walk};
use glam::DVec3;
use outcrop_physics::{BodyState, CURRENT_SPEED, MoveIntent, collides, step};
use outcrop_types::TICK_SECONDS;

const NEAR: f64 = 1.0e-6;

fn jump() -> MoveIntent {
    MoveIntent {
        jump: true,
        ..MoveIntent::default()
    }
}

/// The highest the feet get, stepping at `dt`.
fn apex(world: &World, mut state: BodyState, input: &MoveIntent, dt: f64) -> f64 {
    let mut highest = state.position.y;
    for _ in 0..(1.0 / dt) as u32 {
        step(&mut state, input, world, dt);
        highest = highest.max(state.position.y);
    }
    highest
}

fn speed_along_the_ground(state: &BodyState) -> f64 {
    state.velocity.x.hypot(state.velocity.z)
}

#[test]
fn a_body_falls_onto_the_floor_and_rests() {
    let world = World::flat();
    let mut state = player(0.5, 7.0, 0.5);
    run(&mut state, &MoveIntent::default(), &world, 2.0);
    assert!((state.position.y).abs() < NEAR, "{}", state.position);
    assert!(state.on_ground);
    assert_eq!(state.velocity, DVec3::ZERO);
    let rest = state.position;
    run(&mut state, &MoveIntent::default(), &world, 2.0);
    assert_eq!(state.position, rest);
}

#[test]
fn a_jump_clears_a_block_and_a_quarter() {
    let world = World::flat();
    let rest = standing(&world, 0.5, 0.0, 0.5);
    for dt in [TICK_SECONDS, TICK_SECONDS / 4.0, 0.001] {
        let height = apex(&world, rest, &jump(), dt);
        assert!((1.25..1.27).contains(&height), "{height} at {dt}");
    }
}

#[test]
fn a_jump_takes_the_body_up_a_block() {
    let mut world = World::flat();
    world.fill([3, 0, -2], [9, 0, 2], Block::Full);
    let mut state = standing(&world, 0.5, 0.0, 0.5);
    run(&mut state, &walk(EAST), &world, 1.0);
    // Without a jump the block stops it.
    assert!((state.position.x - 2.7).abs() < NEAR, "{}", state.position);
    assert_eq!(state.position.y, 0.0);
    let over = MoveIntent {
        jump: true,
        ..walk(EAST)
    };
    run(&mut state, &over, &world, 0.45);
    run(&mut state, &walk(EAST), &world, 0.5);
    assert!(state.position.x > 3.5, "{}", state.position);
    assert!((state.position.y - 1.0).abs() < NEAR);
}

#[test]
fn a_slab_and_stairs_are_walked_up_without_a_jump() {
    for (ledge, top) in [(Block::Slab, 0.5), (Block::Stairs, 1.0)] {
        let mut world = World::flat();
        world.fill([2, 0, -2], [2, 0, 2], ledge);
        // A floor at the height of the ledge behind it, so that the body stays up there.
        if top == 1.0 {
            world.fill([3, 0, -2], [20, 0, 2], Block::Full);
        } else {
            world.fill([3, 0, -2], [20, 0, 2], Block::Slab);
        }
        let mut state = standing(&world, 0.5, 0.0, 0.5);
        for i in 0..30 {
            step(&mut state, &walk(EAST), &world, TICK_SECONDS);
            assert!(state.on_ground, "{ledge:?} step {i}: {}", state.position);
            assert!(!collides(&world, &state.bounds()));
        }
        assert!(state.position.x > 4.0, "{ledge:?}: {}", state.position);
        assert!((state.position.y - top).abs() < NEAR, "{ledge:?}");
    }
}

#[test]
fn a_ledge_higher_than_the_step_stops_the_walk() {
    let mut world = World::flat();
    world.fill([2, 0, -2], [2, 0, 2], Block::Full);
    let mut state = standing(&world, 0.5, 0.0, 0.5);
    run(&mut state, &walk(EAST), &world, 1.0);
    assert!((state.position.x - 1.7).abs() < NEAR, "{}", state.position);
    assert_eq!(state.velocity.x, 0.0);
}

#[test]
fn no_step_up_where_there_is_no_room_above() {
    let mut world = World::flat();
    world.fill([2, 0, -2], [3, 0, 2], Block::Slab);
    // A ceiling at 2.0 over the slab: 1.5 are left, and the body needs 1.8.
    world.fill([2, 2, -2], [3, 2, 2], Block::Full);
    let mut state = standing(&world, 0.5, 0.0, 0.5);
    run(&mut state, &walk(EAST), &world, 1.0);
    assert!((state.position.x - 1.7).abs() < NEAR, "{}", state.position);
    assert_eq!(state.position.y, 0.0);
}

#[test]
fn a_ceiling_stops_a_jump() {
    let mut world = World::flat();
    world.fill([-2, 2, -2], [2, 2, 2], Block::Full);
    let rest = standing(&world, 0.5, 0.0, 0.5);
    let height = apex(&world, rest, &jump(), TICK_SECONDS);
    assert!((height - 0.2).abs() < NEAR, "{height}");
}

#[test]
fn walking_reaches_the_speeds_of_the_player() {
    let world = World::flat();
    for (intent, speed) in [
        (walk(0.3), 4.3),
        (
            MoveIntent {
                sprint: true,
                ..walk(0.3)
            },
            5.6,
        ),
        (
            MoveIntent {
                sneak: true,
                sprint: true,
                ..walk(0.3)
            },
            1.3,
        ),
        (
            MoveIntent {
                strafe: 1.0,
                ..walk(0.3)
            },
            4.3,
        ),
    ] {
        let mut state = standing(&world, 0.5, 0.0, 0.5);
        run(&mut state, &intent, &world, 1.0);
        let got = speed_along_the_ground(&state);
        assert!((got - speed).abs() < 1.0e-6, "{intent:?}: {got}");
        let before = state.position;
        run(&mut state, &intent, &world, 1.0);
        assert!((state.position.distance(before) - speed).abs() < 1.0e-6);
        // And it stops soon.
        let before = state.position;
        run(&mut state, &MoveIntent::default(), &world, 1.0);
        assert!(state.position.distance(before) < 0.15);
        assert!(speed_along_the_ground(&state) < 1.0e-6);
    }
}

#[test]
fn directions_follow_the_conventions() {
    let world = World::flat();
    let way = |forward, strafe, yaw| {
        let intent = MoveIntent {
            forward,
            strafe,
            yaw,
            ..MoveIntent::default()
        };
        let mut state = standing(&world, 0.5, 0.0, 0.5);
        run(&mut state, &intent, &world, 1.0);
        (state.position - DVec3::new(0.5, 0.0, 0.5)).normalize()
    };
    let near = |a: DVec3, b: DVec3| assert!((a - b).length() < 1.0e-6, "{a} {b}");
    near(way(1.0, 0.0, 0.0), DVec3::NEG_Z);
    near(way(1.0, 0.0, EAST), DVec3::X);
    near(way(0.0, 1.0, 0.0), DVec3::X);
    near(way(-1.0, 0.0, 0.0), DVec3::Z);
}

#[test]
fn walking_into_a_wall_slides_along_it() {
    let mut world = World::flat();
    // A wall along z, west face at x = 3.
    world.fill([3, 0, -40], [3, 3, 40], Block::Full);
    let mut state = standing(&world, 2.0, 0.0, 0.5);
    // North east.
    let intent = walk(std::f32::consts::FRAC_PI_4);
    run(&mut state, &intent, &world, 2.0);
    assert!((state.position.x - 2.7).abs() < NEAR, "{}", state.position);
    // At 4.3 times the sine of 45 degrees, hardly slowed down by the wall.
    let along = 4.3 * std::f64::consts::FRAC_PI_4.sin();
    let before = state.position.z;
    run(&mut state, &intent, &world, 1.0);
    assert!((before - state.position.z - along).abs() < 1.0e-6);
    assert_eq!(state.velocity.x, 0.0);
}

#[test]
fn an_inner_corner_holds_and_an_outer_corner_does_not_catch() {
    let mut world = World::flat();
    world.fill([3, 0, -3], [3, 3, 3], Block::Full);
    world.fill([-3, 0, -3], [3, 3, -3], Block::Full);
    let mut state = standing(&world, 0.5, 0.0, 0.5);
    run(&mut state, &walk(std::f32::consts::FRAC_PI_4), &world, 3.0);
    let corner = DVec3::new(2.7, 0.0, -1.7);
    assert!(state.position.distance(corner) < NEAR, "{}", state.position);

    // A single block, met diagonally just past its corner: the body slides round it.
    let mut world = World::flat();
    world.fill([2, 0, -2], [2, 3, -2], Block::Full);
    let mut state = standing(&world, 0.5, 0.0, 0.0);
    run(&mut state, &walk(std::f32::consts::FRAC_PI_4), &world, 2.0);
    assert!(
        state.position.x > 4.0 && state.position.z < -3.0,
        "{}",
        state.position
    );
}

#[test]
fn sneaking_stops_at_an_edge() {
    let mut world = World::flat();
    world.no_floor = true;
    // A platform from x = -2 to x = 3.
    world.fill([-2, -1, -2], [2, -1, 2], Block::Full);
    let rest = standing(&world, 0.5, 0.0, 0.5);
    let sneak = |yaw| MoveIntent {
        sneak: true,
        ..walk(yaw)
    };
    let mut state = rest;
    run(&mut state, &sneak(EAST), &world, 5.0);
    assert!(state.on_ground && state.position.y.abs() < NEAR);
    // The box still overlaps the platform a little: the feet are centred past the edge.
    let edge = 3.0 + 0.3;
    assert!(
        state.position.x < edge && state.position.x > edge - 0.1,
        "{}",
        state.position
    );

    // And over a corner.
    run(
        &mut state,
        &sneak(std::f32::consts::FRAC_PI_4 * 3.0),
        &world,
        5.0,
    );
    assert!(state.on_ground && state.position.y.abs() < NEAR);
    assert!(
        state.position.x < edge && state.position.z < edge,
        "{}",
        state.position
    );
    assert!(state.position.z > edge - 0.1, "{}", state.position);

    // Without sneaking it falls off.
    run(&mut state, &walk(EAST), &world, 1.0);
    assert!(state.position.y < -2.0, "{}", state.position);
}

#[test]
fn sneaking_goes_down_a_slab_but_not_further() {
    let mut world = World::flat();
    world.no_floor = true;
    world.fill([-2, -1, -2], [1, -1, 2], Block::Full);
    world.fill([2, -1, -2], [4, -1, 2], Block::Slab);
    let mut state = standing(&world, 0.5, 0.0, 0.5);
    let sneak = MoveIntent {
        sneak: true,
        ..walk(EAST)
    };
    run(&mut state, &sneak, &world, 8.0);
    assert!((state.position.y + 0.5).abs() < NEAR, "{}", state.position);
    assert!(state.position.x < 5.3, "{}", state.position);
}

#[test]
fn a_fall_into_water_is_slowed_and_the_body_swims() {
    let mut world = World::flat();
    world.fill([-4, 0, -4], [4, 9, 4], Block::Water);
    let mut state = player(0.5, 16.0, 0.5);
    let mut fastest_in_water: f64 = 0.0;
    for _ in 0..30 {
        step(&mut state, &MoveIntent::default(), &world, TICK_SECONDS);
        if state.position.y < 8.0 {
            fastest_in_water = fastest_in_water.min(state.velocity.y);
        }
    }
    assert!(fastest_in_water > -12.0, "{fastest_in_water}");
    run(&mut state, &MoveIntent::default(), &world, 1.0);
    assert!((state.velocity.y + 2.0).abs() < 0.1, "{}", state.velocity);

    // Jump goes up, and holds the body at the surface.
    run(&mut state, &jump(), &world, 8.0);
    assert!(
        (8.8..10.4).contains(&state.position.y),
        "{}",
        state.position
    );

    // Sneak dives twice as fast.
    let dive = MoveIntent {
        sneak: true,
        ..MoveIntent::default()
    };
    run(&mut state, &dive, &world, 1.0);
    assert!((state.velocity.y + 4.0).abs() < 0.1, "{}", state.velocity);

    // Walking in water is half as fast.
    let mut state = player(0.5, 3.0, 0.5);
    run(&mut state, &walk(EAST), &world, 0.5);
    let speed = speed_along_the_ground(&state);
    assert!((speed - 2.15).abs() < 0.2, "{speed}");
}

#[test]
fn flowing_water_takes_a_body_along() {
    let mut world = World::flat();
    world.fill([-4, 0, -4], [40, 0, 4], Block::Stream);
    let mut drifting = player(0.5, 0.0, 0.5);
    run(&mut drifting, &MoveIntent::default(), &world, 2.0);
    let speed = speed_along_the_ground(&drifting);
    assert!((speed - CURRENT_SPEED).abs() < 0.05, "{speed}");
    assert!(drifting.position.x > 2.0, "{}", drifting.position);
    // Wading against it is slower than wading in still water, and with it faster.
    let pace = |yaw| {
        let mut state = player(10.5, 0.0, 0.5);
        run(&mut state, &walk(yaw), &world, 1.5);
        speed_along_the_ground(&state)
    };
    assert!((pace(EAST) - 3.55).abs() < 0.1);
    assert!((pace(-EAST) - 0.75).abs() < 0.1);
}

#[test]
fn flowing_water_leaves_a_body_that_does_not_drift_where_it_is() {
    let mut world = World::flat();
    world.fill([-4, 0, -4], [40, 0, 4], Block::Stream);
    let mut state = player(0.5, 0.0, 0.5);
    state.body.drifts = false;
    run(&mut state, &MoveIntent::default(), &world, 2.0);
    assert_eq!((state.position.x, state.position.z), (0.5, 0.5));
}

#[test]
fn a_swimmer_climbs_onto_the_bank() {
    for above in [0, 1] {
        let mut world = World::flat();
        world.fill([-6, 0, -3], [2, 2, 3], Block::Water);
        // The bank, as high as the water or one block higher.
        world.fill([3, 0, -3], [40, 2 + above, 3], Block::Full);
        let mut state = player(0.5, 1.5, 0.5);
        let out = MoveIntent {
            jump: true,
            ..walk(EAST)
        };
        run(&mut state, &out, &world, 4.0);
        run(&mut state, &walk(EAST), &world, 0.5);
        let top = f64::from(3 + above);
        assert!(state.position.x > 3.5, "{above}: {}", state.position);
        assert!(
            (state.position.y - top).abs() < NEAR,
            "{above}: {}",
            state.position
        );
    }
}

#[test]
fn a_body_stays_still_where_the_world_is_not_loaded_and_does_not_walk_into_it() {
    let mut world = World::flat();
    world.fill([2, -1, -2], [3, 3, 2], Block::Unknown);
    let mut state = standing(&world, 0.5, 0.0, 0.5);
    run(&mut state, &walk(EAST), &world, 2.0);
    assert!((state.position.x - 1.7).abs() < NEAR, "{}", state.position);

    let mut state = player(2.5, 1.0, 0.5);
    run(&mut state, &walk(EAST), &world, 2.0);
    assert_eq!(state.position, DVec3::new(2.5, 1.0, 0.5));
}

#[test]
fn a_body_stuck_in_a_block_can_walk_out() {
    let mut world = World::flat();
    world.put(0, 0, 0, Block::Full);
    let mut state = player(0.5, 0.0, 0.5);
    run(&mut state, &walk(EAST), &world, 1.0);
    assert!(state.position.x > 2.0, "{}", state.position);
}

#[test]
fn nonsense_does_no_harm() {
    let world = World::flat();
    let nonsense = MoveIntent {
        forward: f32::NAN,
        strafe: f32::INFINITY,
        yaw: f32::NAN,
        ..MoveIntent::default()
    };
    let mut state = standing(&world, 0.5, 0.0, 0.5);
    state.velocity = DVec3::new(f64::NAN, f64::INFINITY, -f64::INFINITY);
    run(&mut state, &nonsense, &world, 1.0);
    assert!(state.position.is_finite() && state.velocity.is_finite());
    let before = state;
    for dt in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        step(&mut state, &walk(0.0), &world, dt);
    }
    assert_eq!(state, before);
}

/// Fast enough to cross several blocks in a step, and thin walls.
#[test]
fn nothing_is_passed_through_at_a_hundred_blocks_a_second() {
    let mut world = World::flat();
    world.fill([5, 0, -3], [5, 6, 3], Block::Full);
    world.fill([-3, 5, -3], [3, 5, 3], Block::Slab);
    let mut state = standing(&world, 0.5, 0.0, 0.5);
    state.velocity = DVec3::new(100.0, 0.0, 0.0);
    step(&mut state, &walk(EAST), &world, TICK_SECONDS);
    assert!(state.position.x <= 4.7 + NEAR, "{}", state.position);
    let mut state = standing(&world, 0.5, 0.0, 0.5);
    state.velocity.y = 100.0;
    step(&mut state, &MoveIntent::default(), &world, TICK_SECONDS);
    assert!(state.position.y + 1.8 <= 5.0 + NEAR, "{}", state.position);
    state.position.y = 20.0;
    state.velocity.y = -100.0;
    step(&mut state, &MoveIntent::default(), &world, TICK_SECONDS);
    step(&mut state, &MoveIntent::default(), &world, TICK_SECONDS);
    assert!(state.position.y >= 5.5 - NEAR, "{}", state.position);
}
