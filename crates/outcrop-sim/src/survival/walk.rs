//! What the server follows of a walker's way, move by move: that it falls when nothing holds
//! it, how far it has fallen, and how much work it has done.
//!
//! All of it comes from the moves that the server has believed, and none from what the client
//! says about standing on something. It counts in moves and not in ticks, so that it makes no
//! difference how long they were on the way, or how many of them arrive at once.

use glam::DVec3;
use outcrop_physics::{
    Body, CLIMB_SPEED, CollisionWorld, GRAVITY, TERMINAL_SPEED, in_fluid, is_supported,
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
        self.fall(from.y, to.y, wet, stands, landed);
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

    fn fall(&mut self, from: f64, to: f64, wet: bool, stands: bool, landed: bool) {
        if wet {
            // Water takes all of it, however far.
            self.peak = None;
            return;
        }
        let top = self.peak.map_or(from, |peak| peak.max(from));
        let beyond = top - to - SAFE_FALL + ROUNDING;
        // One who only touched an edge on the way, and too low to be hurt, goes on falling from
        // as high as before. So does everybody who walks off a ledge.
        if stands || landed && beyond >= 1.0 {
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
fn touched(world: &impl CollisionWorld, from: DVec3, to: DVec3) -> bool {
    [(from.x, from.z), (to.x, from.z), (from.x, to.z)]
        .into_iter()
        .any(|(x, z)| {
            let area = Body::PLAYER.bounds(DVec3::new(x, to.y, z));
            is_supported(world, &area, 0.0)
        })
}
