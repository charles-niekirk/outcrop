//! Random worlds, random intents, and speeds up to 100 blocks per second: a body never ends
//! inside a block, and the server's check never doubts where it got to. Some cells are not
//! loaded, and some worlds are as far out as players can go.

mod common;

use common::{Block, World, player};
use glam::DVec3;
use outcrop_physics::{Body, BodyState, MoveIntent, collides, is_possible_move, step};
use outcrop_types::TICK_SECONDS;
use proptest::prelude::*;

/// Half the edge of the filled cube.
const REACH: i32 = 6;

#[derive(Clone, Debug)]
struct Case {
    blocks: Vec<(i32, i32, i32, u8)>,
    /// Where the middle of it all is, along x and z.
    far: (i32, i32),
    start: DVec3,
    velocity: DVec3,
    body: Body,
    intents: Vec<MoveIntent>,
}

fn kind(n: u8) -> Block {
    match n {
        0..=4 => Block::Full,
        5 => Block::Slab,
        6 => Block::UpperSlab,
        7 => Block::Stairs,
        8..=9 => Block::Water,
        _ => Block::Unknown,
    }
}

/// Mostly the origin, sometimes next to the border of the world.
fn far() -> impl Strategy<Value = i32> {
    prop_oneof![6 => Just(0), 1 => Just(29_999_990), 1 => Just(-29_999_990)]
}

fn intent() -> impl Strategy<Value = MoveIntent> {
    (
        -1.0_f32..=1.0,
        -1.0_f32..=1.0,
        -7.0_f32..7.0,
        any::<bool>(),
        prop::bool::weighted(0.3),
        any::<bool>(),
    )
        .prop_map(|(forward, strafe, yaw, jump, sneak, sprint)| MoveIntent {
            forward,
            strafe,
            yaw,
            jump,
            sneak,
            sprint,
        })
}

/// Mostly a player, sometimes something that runs and jumps far faster.
fn body() -> impl Strategy<Value = Body> {
    prop_oneof![
        Just(Body::PLAYER),
        (0.2..1.4_f64, 0.5..2.4_f64, 0.0..100.0_f64, 0.0..12.0_f64).prop_map(
            |(width, height, speed, jump_height)| Body {
                width,
                height,
                walk_speed: speed,
                sprint_speed: speed,
                sneak_speed: speed / 3.0,
                jump_height,
                ..Body::PLAYER
            }
        ),
    ]
}

fn case() -> impl Strategy<Value = Case> {
    let block = (-REACH..REACH, -1..2 * REACH, -REACH..REACH, 0..11_u8);
    let velocity = (-100.0..100.0_f64, -100.0..100.0_f64, -100.0..100.0_f64);
    let start = (-3.0..3.0_f64, 0.0..8.0_f64, -3.0..3.0_f64);
    (
        prop::collection::vec(block, 0..400),
        (far(), far()),
        start,
        velocity,
        body(),
        prop::collection::vec(intent(), 1..40),
    )
        .prop_map(|(blocks, far, start, velocity, body, intents)| Case {
            blocks,
            far,
            start: start.into(),
            velocity: velocity.into(),
            body,
            intents,
        })
}

/// The world of a case, and the body at a place in it that is free: the start, or above it.
fn set_up(case: &Case) -> (World, BodyState) {
    let mut world = World::flat();
    let (east, south) = case.far;
    for &(x, y, z, n) in &case.blocks {
        world.put(east + x, y, south + z, kind(n));
    }
    let x = case.start.x + f64::from(east);
    let z = case.start.z + f64::from(south);
    let mut state = player(x, case.start.y, z);
    state.body = case.body;
    state.velocity = case.velocity;
    while collides(&world, &state.bounds()) {
        state.position.y += 0.25;
    }
    (world, state)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    #[test]
    fn a_body_never_ends_inside_a_block(case in case()) {
        let (world, mut state) = set_up(&case);
        for intent in &case.intents {
            step(&mut state, intent, &world, TICK_SECONDS);
            prop_assert!(!collides(&world, &state.bounds()), "{state:?}");
            prop_assert!(state.position.is_finite() && state.velocity.is_finite());
        }
    }

    /// Only for the player: the check allows as much speed as the body it is given has, and
    /// players are what the server checks today. Their speeds are what matters here, so the
    /// body starts at rest and is thrown only up and down.
    #[test]
    fn the_server_believes_every_step_of_a_player(case in case()) {
        let case = Case { body: Body::PLAYER, ..case };
        let (world, mut state) = set_up(&case);
        state.velocity = DVec3::new(0.0, case.velocity.y, 0.0);
        for intent in &case.intents {
            let before = state.position;
            step(&mut state, intent, &world, TICK_SECONDS);
            // A fall may begin faster than gravity ever makes it, which the check need not allow.
            if before.y - state.position.y > 3.0 {
                break;
            }
            // Nor a leap upwards that no jump gives.
            if state.position.y - before.y > 0.6 {
                prop_assert!(case.velocity.y > 9.6, "{before} {state:?}");
                continue;
            }
            prop_assert!(
                is_possible_move(&world, &state.body, before, state.position),
                "{before} {state:?} {intent:?}"
            );
        }
    }
}

#[test]
fn the_server_does_not_believe_in_walking_through_walls_or_leaping() {
    let mut world = World::flat();
    world.fill([2, 0, -3], [2, 3, 3], Block::Full);
    let body = Body::PLAYER;
    let at = |x, y| DVec3::new(x, y, 0.5);
    let possible = |from, to| is_possible_move(&world, &body, from, to);
    assert!(possible(at(1.0, 0.0), at(1.2, 0.0)));
    assert!(possible(at(1.5, 0.0), at(1.7, 0.0)));
    // Into the wall, and through it.
    assert!(!possible(at(1.7, 0.0), at(1.72, 0.0)));
    assert!(!possible(at(1.7, 0.0), at(2.0, 0.0)));
    assert!(!possible(at(1.7, 0.0), at(3.4, 0.0)));
    // Too far in one step, up, along or down.
    assert!(!possible(at(0.0, 0.0), at(-0.6, 0.0)));
    assert!(!possible(at(0.0, 0.0), at(0.0, 0.7)));
    assert!(!possible(at(0.0, 9.0), at(0.0, 5.0)));
    assert!(!possible(at(0.0, 0.0), at(f64::NAN, 0.0)));
    // Below the floor.
    assert!(!possible(at(0.0, 0.0), at(0.0, -0.1)));
    // Somebody who is in the wall already may get out.
    assert!(possible(at(1.9, 0.0), at(1.7, 0.0)));
}
