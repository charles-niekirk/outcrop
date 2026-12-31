//! What the server follows of a walker's way, move by move: that it falls when nothing holds
//! it, how far it has fallen, and how much work it has done.
//!
//! All of it comes from the moves that the server has believed, and none from what the client
//! says about standing on something. It counts in moves and not in ticks, so that it makes no
//! difference how long they were on the way, or how many of them arrive at once.

use glam::DVec3;
use outcrop_physics::{
    Body, CLIMB_SPEED, CollisionWorld, GRAVITY, TERMINAL_SPEED, collides, in_fluid, is_supported,
};
use outcrop_types::TICK_SECONDS;

/// A fall of this many blocks does nothing. Each whole block beyond costs a point of health.
const SAFE_FALL: f64 = 3.0;
/// Positions are sums of floating point numbers.
const ROUNDING: f64 = 1.0e-3;
/// A move up in the air by more than this is a jump.
const JUMP_RISE: f64 = 0.15;
/// Moves for which a walker who has been thrown may go where they like: two seconds, which is
/// long enough for the news to get there and the flight to end.
const THROWN_MOVES: u8 = 40;

/// What a walker has done since it was last asked for.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Effort {
    /// Blocks along the ground.
    pub sprinted: f64,
    pub swum: f64,
    pub jumps: u32,
    pub sprint_jumps: u32,
    /// Points of health that falls have cost.
    pub fallen: u32,
}

pub(crate) struct Walk {
    /// The most that they can be going up, in blocks per second. Negative once they must be
    /// falling.
    rise: f64,
    /// The height that they are falling from, or jumped up to. `None` while something holds
    /// them.
    peak: Option<f64>,
    /// The last move may have left their client standing on something.
    landed: bool,
    thrown: u8,
    pub effort: Effort,
}

impl Default for Walk {
    fn default() -> Self {
        Self {
            rise: Body::PLAYER.jump_speed(),
            peak: None,
            landed: false,
            thrown: 0,
            effort: Effort::default(),
        }
    }
}

impl Walk {
    /// Whether a walker who is at `from` can be at `to` next, as far as gravity goes. What is
    /// in the way is not looked at. If it can, this takes the move in.
    pub fn takes(&mut self, world: &impl CollisionWorld, from: DVec3, to: DVec3) -> bool {
        let body = Body::PLAYER;
        let (start, end) = (body.bounds(from), body.bounds(to));
        let wet = in_fluid(world, &start) || in_fluid(world, &end);
        let stood = self.landed || is_supported(world, &start, 0.0);
        let stands = is_supported(world, &end, 0.0);
        let landed = stands || to.y <= from.y && touched(world, from, to);
        // What holds them lets them jump, and water lets them climb out.
        let rise = if wet {
            CLIMB_SPEED
        } else if stood {
            body.jump_speed()
        } else {
            self.rise
        };
        let up = to.y - from.y;
        // Onto a step, or onto what they jump at.
        let steps = landed && up <= body.step_height + ROUNDING;
        if !(steps || self.thrown > 0 || up <= rise * TICK_SECONDS + ROUNDING) {
            return false;
        }

        self.rise = if landed {
            body.jump_speed()
        } else if wet {
            CLIMB_SPEED
        } else {
            (rise - GRAVITY * TICK_SECONDS).max(-TERMINAL_SPEED)
        };
        self.fall(from.y, to.y, wet, landed);
        self.landed = landed;

        let along = (to - from).with_y(0.0).length();
        let sprint = (body.walk_speed + body.sprint_speed) / 2.0 * TICK_SECONDS;
        let running = along > sprint;
        if wet {
            self.effort.swum += along;
        } else {
            if running {
                self.effort.sprinted += along;
            }
            if stood && !stands && up > JUMP_RISE && self.thrown == 0 {
                if running {
                    self.effort.sprint_jumps += 1;
                } else {
                    self.effort.jumps += 1;
                }
            }
        }
        self.thrown = self.thrown.saturating_sub(1);
        true
    }

    fn fall(&mut self, from: f64, to: f64, wet: bool, landed: bool) {
        if wet {
            // Water takes all of it, however far.
            self.peak = None;
            return;
        }
        let top = self.peak.map_or(from, |peak| peak.max(from));
        if landed {
            let beyond = top - to - SAFE_FALL + ROUNDING;
            if beyond >= 1.0 {
                // Fits: `as` stops at the most a `u32` holds.
                self.effort.fallen = self.effort.fallen.saturating_add(beyond.floor() as u32);
            }
            self.peak = None;
        } else {
            self.peak = Some(top.max(to));
        }
    }

    /// Something has thrown them upwards at this speed.
    pub fn throw(&mut self, up: f64) {
        self.thrown = THROWN_MOVES;
        self.rise = self.rise.max(up);
    }

    /// Forgets the fall, as after a flight or a jump to another place.
    pub fn forget_fall(&mut self) {
        self.peak = None;
    }

    /// The speed up or down to restart a client with that was refused a move, so that what it
    /// does next can be believed.
    pub fn correction(&self) -> f64 {
        self.rise.min(0.0)
    }

    /// How many blocks they have fallen by now, to be saved.
    pub fn fallen(&self, height: f64) -> f64 {
        self.peak.map_or(0.0, |peak| (peak - height).max(0.0))
    }

    /// Takes up a fall of which this much was done when the player left.
    pub fn resume_fall(&mut self, height: f64, fallen: f64) {
        self.peak = (fallen > 0.0).then_some(height + fallen);
    }
}

/// Whether a move downwards may have ended on something that its end is not over. A client's
/// physics move along one axis at a time, the longest way first, so it can come down on a ledge
/// and leave it sideways in the same step, and count as standing for one more.
///
/// The client was never anywhere that is inside something: a box in a wall stands on the wall,
/// and says nothing about a ledge.
fn touched(world: &impl CollisionWorld, from: DVec3, to: DVec3) -> bool {
    [(from.x, from.z), (to.x, from.z), (from.x, to.z)]
        .into_iter()
        .any(|(x, z)| {
            let area = Body::PLAYER.bounds(DVec3::new(x, to.y, z));
            !collides(world, &area) && is_supported(world, &area, 0.0)
        })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use outcrop_physics::{BodyState, Cell, MoveIntent, step};
    use outcrop_types::BlockPos;
    use proptest::prelude::*;

    use super::*;

    /// Solid blocks and water, on a floor whose top is at height 0.
    #[derive(Debug, Default)]
    struct Blocks {
        solid: HashSet<(i32, i32, i32)>,
        water: HashSet<(i32, i32, i32)>,
    }

    impl Blocks {
        /// Fills the columns in these ranges up to `height`.
        fn tower(
            &mut self,
            x: std::ops::Range<i32>,
            z: std::ops::Range<i32>,
            height: i32,
        ) -> &mut Self {
            for x in x {
                for z in z.clone() {
                    self.solid.extend((0..height).map(|y| (x, y, z)));
                }
            }
            self
        }
    }

    impl CollisionWorld for Blocks {
        fn cell(&self, pos: BlockPos) -> Cell<'_> {
            let at = (pos.x, pos.y, pos.z);
            if pos.y < 0 || self.solid.contains(&at) {
                Cell::SOLID
            } else {
                Cell {
                    fluid: self.water.contains(&at),
                    ..Cell::EMPTY
                }
            }
        }
    }

    /// What a client that goes by the physics does, and what the server makes of its moves.
    struct Honest {
        state: BodyState,
        walk: Walk,
        /// What the client's own landings cost.
        peak: f64,
        owed: u32,
    }

    impl Honest {
        fn new(position: DVec3) -> Self {
            let mut state = BodyState::new(Body::PLAYER, position);
            state.on_ground = true;
            Self {
                state,
                walk: Walk::default(),
                peak: position.y,
                owed: 0,
            }
        }

        fn step(&mut self, world: &Blocks, intent: MoveIntent) -> Result<(), TestCaseError> {
            let from = self.state.position;
            step(&mut self.state, &intent, world, TICK_SECONDS);
            let to = self.state.position;
            if from == to {
                return Ok(());
            }
            let before = self.walk.effort.fallen;
            prop_assert!(
                self.walk.takes(world, from, to),
                "refused: {from} to {to}"
            );
            // A fall can end exactly on the ground without the physics having met it yet.
            let down = self.state.on_ground || is_supported(world, &self.state.bounds(), 0.0);
            let wet = in_fluid(world, &Body::PLAYER.bounds(to))
                || in_fluid(world, &Body::PLAYER.bounds(from));
            if wet {
                self.peak = to.y;
            } else {
                self.peak = self.peak.max(to.y);
                if down {
                    let beyond = self.peak - to.y - SAFE_FALL + ROUNDING;
                    self.owed += beyond.max(0.0).floor() as u32;
                    self.peak = to.y;
                }
            }
            prop_assert!(
                self.walk.effort.fallen == before || down,
                "hurt in the air at {to}"
            );
            Ok(())
        }
    }

    fn towards(yaw: f32) -> MoveIntent {
        MoveIntent {
            forward: 1.0,
            yaw,
            ..MoveIntent::default()
        }
    }

    /// South-west, into the corner of a tower that stands north-west of the fall.
    const INTO_THE_CORNER: f32 = -std::f32::consts::FRAC_PI_4 * 3.0;

    /// Walks off the south side of a high block, with a direction held into the corner of a tower
    /// beside it.
    fn past_a_corner(world: &Blocks) -> u32 {
        let mut client = Honest::new(DVec3::new(0.5, 20.0, -0.5));
        for tick in 0..100 {
            // Straight off the edge first, then along the tower and past where it ends.
            let yaw = if tick < 6 {
                std::f32::consts::PI
            } else {
                INTO_THE_CORNER
            };
            client.step(world, towards(yaw)).unwrap();
        }
        assert!(client.state.position.y <= 0.0, "{}", client.state.position);
        client.walk.effort.fallen
    }

    fn ledge_by_a_tower() -> Blocks {
        let mut world = Blocks::default();
        // The ledge, and a tower that is higher, west of the way down and ending a little south
        // of it.
        world.tower(0..3, -3..0, 20).tower(-8..0, -8..2, 40);
        world
    }

    #[test]
    fn a_fall_past_a_corner_costs_what_a_fall_costs() {
        assert_eq!(past_a_corner(&ledge_by_a_tower()), 17);
    }

    #[test]
    fn a_fall_past_a_corner_into_water_costs_nothing() {
        let mut world = ledge_by_a_tower();
        for x in -8..8 {
            for z in 0..16 {
                let dry = |at| world.solid.contains(&at);
                let under = [(x, 0, z), (x, 1, z)].into_iter().filter(|&at| !dry(at));
                world.water.extend(under.collect::<Vec<_>>());
            }
        }
        assert_eq!(past_a_corner(&world), 0);
    }

    #[test]
    fn nobody_climbs_the_corner_of_a_wall() {
        let mut world = Blocks::default();
        world.tower(-4..0, -4..0, 40);
        let mut walk = Walk::default();
        let [east, south] = [(0.31, 0.2), (0.2, 0.31)];
        let mut at = DVec3::new(east.0, 0.0, east.1);
        let mut side = south;
        let mut takes = |at: &mut DVec3, to: DVec3| {
            let taken = walk.takes(&world, *at, to);
            if taken {
                *at = to;
            }
            taken
        };
        for _ in 0..100 {
            // Up, as far as a jump goes, and then around the corner for another.
            loop {
                let up = at + DVec3::Y * 0.3;
                if !takes(&mut at, up) {
                    break;
                }
            }
            let around = DVec3::new(side.0, at.y, side.1);
            if takes(&mut at, around) {
                side = if side == south { east } else { south };
            }
        }
        assert!(at.y < 2.0, "{at}");
    }

    proptest! {
        /// Towers, ledges and ponds, and a walker who goes about on them at random. Nothing is
        /// refused, nothing hurts in the air, and no landing is charged for that the client did
        /// not have, nor less than it had.
        #[test]
        fn an_honest_walker_pays_for_its_own_falls_and_no_others(
            // Lower than 14: a fall from rest is exactly that far after 20 steps, and may then
            // pass a ledge at exactly its height, which the server takes for a landing and the
            // client's physics do not.
            towers in prop::collection::vec((-5..5i32, -5..5i32, 1..4i32, 1..4i32, 1..14i32), 1..14),
            ponds in prop::collection::vec((-6..6i32, -6..6i32), 0..12),
            start in any::<prop::sample::Index>(),
            inputs in prop::collection::vec(
                (-3.2..3.2f32, 1..30u8, any::<bool>(), any::<bool>()),
                1..12,
            ),
        ) {
            let mut world = Blocks::default();
            for &(x, z, width, depth, height) in &towers {
                world.tower(x..x + width, z..z + depth, height);
            }
            for &(x, z) in &ponds {
                if !world.solid.contains(&(x, 0, z)) {
                    world.water.insert((x, 0, z));
                }
            }
            let tops: Vec<_> = towers.iter().map(|&(x, z, ..)| {
                let height = (0..).find(|&y| !world.solid.contains(&(x, y, z))).unwrap_or(0);
                DVec3::new(f64::from(x) + 0.5, f64::from(height), f64::from(z) + 0.5)
            }).collect();
            let mut client = Honest::new(tops[start.index(tops.len())]);
            for (yaw, ticks, jump, sprint) in inputs {
                for _ in 0..ticks {
                    let intent = MoveIntent { jump, sprint, ..towards(yaw) };
                    client.step(&world, intent)?;
                }
            }
            prop_assert_eq!(client.walk.effort.fallen, client.owed);
        }
    }
}
