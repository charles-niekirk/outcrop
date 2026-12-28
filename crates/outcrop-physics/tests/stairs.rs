//! Walking over stairs that join in corners.

mod common;

use std::collections::HashMap;
use std::path::Path;

use common::{player, walk};
use glam::DVec3;
use outcrop_content::{BlockRegistry, Content, Corner};
use outcrop_physics::{BodyState, Voxels, collides, step};
use outcrop_types::{BlockPos, BlockState, Direction, TICK_SECONDS};

/// Of the lowest free blocks.
const GROUND: i32 = 64;
const SIDES: [(Direction, &str); 4] = [
    (Direction::North, "north"),
    (Direction::South, "south"),
    (Direction::West, "west"),
    (Direction::East, "east"),
];

/// Some blocks on a floor without end.
struct Land {
    content: std::sync::Arc<Content>,
    blocks: HashMap<BlockPos, BlockState>,
}

impl Land {
    fn new() -> Self {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Self {
            content: Content::load(&[pack]).unwrap(),
            blocks: HashMap::new(),
        }
    }

    fn registry(&self) -> &BlockRegistry {
        &self.content.blocks
    }

    fn put(&mut self, x: i32, z: i32, name: &str) {
        let state = self.registry().state(name).unwrap();
        self.blocks.insert(BlockPos::new(x, GROUND, z), state);
    }

    fn get(&self, pos: BlockPos) -> BlockState {
        let below = if pos.y < GROUND { "stone" } else { "air" };
        let below = || self.registry().state(below).unwrap();
        self.blocks.get(&pos).copied().unwrap_or_else(below)
    }

    /// Lets all stairs join.
    fn join(&mut self) {
        let get = |pos| Some(self.get(pos));
        let joined = |(&pos, &state): (_, _)| (pos, self.registry().joined(state, pos, get));
        let joined = self.blocks.iter().map(joined);
        self.blocks = joined.map(|(pos, state)| (pos, state.unwrap())).collect();
    }

    /// Walks straight to a place, without a jump, and checks that nothing is in the way.
    #[track_caller]
    fn walk_to(&self, state: &mut BodyState, x: f64, z: f64, what: &str) {
        self.go(state, x, z, true, what);
    }

    /// The same, but with short falls from step to step.
    #[track_caller]
    fn walk_down(&self, state: &mut BodyState, x: f64, z: f64, what: &str) {
        self.go(state, x, z, false, what);
    }

    #[track_caller]
    fn go(&self, state: &mut BodyState, x: f64, z: f64, up: bool, what: &str) {
        let world = Voxels::new(self.registry(), |pos| Some(self.get(pos)));
        let start = state.position;
        for _ in 0..200 {
            let way = DVec3::new(x, state.position.y, z) - state.position;
            if way.length() < 0.12 {
                return;
            }
            let yaw = way.x.atan2(-way.z) as f32;
            let mut input = walk(yaw);
            // Not past it.
            input.forward = (way.length() as f32).min(1.0);
            step(state, &input, &world, TICK_SECONDS);
            assert!(
                state.on_ground || !up,
                "{what}: in the air at {}",
                state.position
            );
            assert!(!collides(&world, &state.bounds()), "{what}: in a block");
        }
        let at = state.position;
        panic!("{what}: from {start} to {x} {z}, stuck at {at}");
    }
}

/// Alone on the floor: from each side that is not whole over each quarter that is low there, and
/// from that up to each that is high, also across the middle.
#[test]
fn every_corner_is_walked_up_from_every_open_side() {
    // The middle of a body that is over the quarter and no other.
    let middle = |i: u8| if i == 0 { 0.19 } else { 0.81 };
    let mut climbs = 0;
    for (_, facing) in SIDES {
        for corner in Corner::ALL {
            let name = format!("cobble_stairs[facing={facing},corner={}]", corner.name());
            let mut land = Land::new();
            land.put(0, 0, &name);
            let props = *land.registry().props(land.get(BlockPos::new(0, GROUND, 0)));
            let is_high = |x: u8, z: u8| props.octants() >> (4 + x + 2 * z) & 1 == 1;
            let quarters = [(0, 0), (1, 0), (0, 1), (1, 1)];
            for (side, from) in SIDES {
                let (dx, _, dz) = side.offset();
                let at_side = |&(x, z): &(u8, u8)| match side {
                    Direction::North => z == 0,
                    Direction::South => z == 1,
                    Direction::West => x == 0,
                    _ => x == 1,
                };
                let low = quarters.into_iter().filter(at_side);
                let low: Vec<_> = low.filter(|&(x, z)| !is_high(x, z)).collect();
                assert_eq!(low.is_empty(), props.covers(side));
                for (x, z) in low {
                    for (to_x, to_z) in quarters.into_iter().filter(|&(x, z)| is_high(x, z)) {
                        let what = format!("{name} from the {from}, {x} {z} to {to_x} {to_z}");
                        let (low_x, low_z) = (middle(x), middle(z));
                        let mut state = player(
                            low_x + 1.5 * f64::from(dx),
                            f64::from(GROUND),
                            low_z + 1.5 * f64::from(dz),
                        );
                        state.on_ground = true;
                        land.walk_to(&mut state, low_x, low_z, &what);
                        assert_eq!(state.position.y, f64::from(GROUND) + 0.5, "{what}");
                        land.walk_to(&mut state, middle(to_x), middle(to_z), &what);
                        assert_eq!(state.position.y, f64::from(GROUND) + 1.0, "{what}");
                        climbs += 1;
                    }
                }
            }
        }
    }
    assert!(climbs > 100, "{climbs}");
}

/// A square of stairs around a block, up from all around, and one around a hole, up from the
/// middle: both ways over the corners as well as over the sides.
#[test]
fn a_roof_and_a_sunken_square_are_walked_up_in_every_direction() {
    let ring = (-2..=2).flat_map(|x| (-2..=2).map(move |z: i32| (x, z)));
    let ring: Vec<_> = ring
        .filter(|&(x, z): &(i32, i32)| x.abs().max(z.abs()) == 2)
        .collect();
    for sunken in [false, true] {
        let mut land = Land::new();
        for x in -12..=12_i32 {
            for z in -12..=12_i32 {
                let away = x.abs().max(z.abs());
                if (away < 2) != sunken && away != 2 {
                    land.put(x, z, "stone");
                }
            }
        }
        for &(x, z) in &ring {
            // The ones in the corners belong to either side.
            let out = match (x, z) {
                (_, -2) => 0,
                (_, 2) => 1,
                (-2, _) => 2,
                _ => 3,
            };
            let facing = SIDES[if sunken { out } else { out ^ 1 }].1;
            land.put(x, z, &format!("planks_stairs[facing={facing}]"));
        }
        land.join();
        let corner = |x, z| {
            let state = land.get(BlockPos::new(x, GROUND, z));
            land.registry().props(state).corner
        };
        for &(x, z) in &ring {
            let bends = x.abs() == 2 && z.abs() == 2;
            let is_inner = matches!(corner(x, z), Corner::InnerLeft | Corner::InnerRight);
            assert_eq!(corner(x, z) != Corner::Straight, bends, "{x} {z}");
            assert_eq!(is_inner, bends && sunken, "{x} {z}");
        }
        for way in 0..16 {
            let turn = f64::from(way) * std::f64::consts::TAU / 16.0;
            let (x, z) = (6.0 * turn.sin(), 6.0 * turn.cos());
            let what = format!("sunken: {sunken}, way {way}");
            let (from, to) = if sunken {
                ([0.5, 0.5], [0.5 + x, 0.5 + z])
            } else {
                ([0.5 + x, 0.5 + z], [0.5, 0.5])
            };
            let mut state = player(from[0], f64::from(GROUND), from[1]);
            state.on_ground = true;
            land.walk_to(&mut state, to[0], to[1], &what);
            assert_eq!(state.position.y, f64::from(GROUND) + 1.0, "{what}");
            // And down again.
            land.walk_down(&mut state, from[0], from[1], &what);
            assert_eq!(state.position.y, f64::from(GROUND), "{what}");
        }
    }
}
