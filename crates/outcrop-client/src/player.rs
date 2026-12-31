//! The player, moved ahead of the server.
//!
//! Flying, they pass through everything and move with every frame. On foot, they have a body that
//! moves in steps of one tick, with the same physics as the server's, and are drawn between the
//! last two. Every move is kept for a while: if the server disagrees with one, the client goes
//! back to where the server says and takes the later steps again.

use std::collections::VecDeque;

use glam::DVec3;
use outcrop_physics::{
    Aabb, Body, BodyState, CollisionWorld, MoveIntent, TERMINAL_SPEED, collides, is_supported, step,
};
use outcrop_protocol::MoveInput;
use outcrop_types::TICK_SECONDS;

use crate::{Action, ActionState, Axis, EYE_HEIGHT, Fly};

/// After a longer pause than this many steps, the rest of the time is dropped.
const MOST_STEPS: u32 = 10;
/// Moves that are kept to be taken again: five seconds. The server has long answered an older one.
const HISTORY: usize = 100;

/// A step taken on foot, kept so that it can be taken again.
#[derive(Clone, Debug)]
struct Taken {
    /// Ties it to its move while that waits in the outbox.
    id: u64,
    /// The number of its move, once that has been sent.
    seq: Option<u32>,
    intent: MoveIntent,
}

/// Where the player is, how they move, and what the server has yet to hear about it.
#[derive(Clone, Debug)]
pub struct Player {
    /// Of the feet, in blocks. On foot, after the last step: [`Self::eye`] is what to draw from.
    pub position: DVec3,
    /// Blocks per second.
    pub velocity: DVec3,
    /// Radians, as in `MoveInput`. Between -π and π.
    pub yaw: f32,
    /// Radians.
    pub pitch: f32,
    flying: bool,
    may_fly: bool,
    on_ground: bool,
    sneaking: bool,
    /// Where the feet were before the last step.
    previous: DVec3,
    /// Seconds towards the next step.
    clock: f64,
    /// Jump was pressed since the last step, however briefly.
    jump: bool,
    /// Moves not yet sent, oldest first. They are numbered when they go.
    outbox: VecDeque<(u64, MoveInput)>,
    /// Steps taken on foot, oldest first.
    history: VecDeque<Taken>,
    /// How many moves have been queued.
    made: u64,
    /// Number of the last move sent.
    seq: u32,
    /// Corrections of moves up to this number are old news.
    stale: u32,
    /// The last move, with the number left out.
    said: Option<MoveInput>,
}

/// Flying, as the games of scripts and benchmarks begin. Whoever plays calls
/// [`Player::set_flying`].
impl Default for Player {
    fn default() -> Self {
        Self {
            position: DVec3::ZERO,
            velocity: DVec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            flying: true,
            may_fly: true,
            on_ground: false,
            sneaking: false,
            previous: DVec3::ZERO,
            clock: 0.0,
            jump: false,
            outbox: VecDeque::with_capacity(HISTORY),
            history: VecDeque::with_capacity(HISTORY),
            made: 0,
            seq: 0,
            stale: 0,
            said: None,
        }
    }
}

impl Player {
    pub fn is_flying(&self) -> bool {
        self.flying
    }

    /// Whether the last step ended on something. Never while flying.
    pub fn on_ground(&self) -> bool {
        self.on_ground
    }

    /// The box of the player's body, which no block may be placed into.
    pub fn bounds(&self) -> Aabb {
        Body::PLAYER.bounds(self.position)
    }

    /// Where the camera is: between the last two steps on foot, so that it moves evenly.
    pub fn eye(&self) -> DVec3 {
        self.shown() + DVec3::Y * EYE_HEIGHT
    }

    fn shown(&self) -> DVec3 {
        if self.flying {
            self.position
        } else {
            let share = (self.clock / TICK_SECONDS).clamp(0.0, 1.0);
            self.previous.lerp(self.position, share)
        }
    }

    pub fn look(&mut self, yaw: f32, pitch: f32) {
        let mut fly = self.as_fly();
        fly.look(yaw, pitch);
        (self.yaw, self.pitch) = (fly.yaw, fly.pitch);
    }

    /// Puts the player somewhere, standing still. On foot, the server only believes it for a
    /// short way: fly to go further.
    pub fn teleport(&mut self, position: DVec3) {
        self.position = position;
        self.previous = position;
        self.velocity = DVec3::ZERO;
        self.on_ground = false;
    }

    /// Changes between flying and walking, wherever the player is.
    pub fn set_flying(&mut self, flying: bool) {
        if flying == self.flying {
            return;
        }
        if flying {
            // No jump back to where the last step ended.
            self.position = self.shown();
            self.flying = true;
            self.on_ground = false;
            self.history.clear();
        } else {
            // The server has to know where the flight ended before it can check a step from there.
            self.note_flight();
            self.land();
        }
    }

    /// From flying to walking, without telling anyone.
    fn land(&mut self) {
        // What the server takes for a walker's speed.
        let along = self.velocity.with_y(0.0);
        let along = along.clamp_length_max(Body::PLAYER.sprint_speed);
        let up = self
            .velocity
            .y
            .clamp(-TERMINAL_SPEED, Body::PLAYER.jump_speed());
        self.velocity = along.with_y(up);
        (self.previous, self.clock, self.jump) = (self.position, 0.0, false);
        self.flying = false;
        self.on_ground = false;
        self.history.clear();
    }

    /// Takes in where the server says the player begins. Nothing from before counts.
    pub(crate) fn join(&mut self, position: DVec3, yaw: f32, pitch: f32) {
        self.teleport(position);
        self.look(yaw, pitch);
        self.outbox.clear();
        self.history.clear();
        self.said = None;
    }

    /// Takes in that the server has put the player somewhere else, standing still. What it says
    /// about moves made before this is old news.
    pub(crate) fn put(&mut self, position: DVec3, yaw: f32, pitch: f32) {
        if self.flying {
            self.land();
        }
        self.join(position, yaw, pitch);
        self.stale = self.seq;
    }

    /// Throws a walker: along the ground at this speed, whatever it was, and up at least so fast.
    pub(crate) fn shove(&mut self, velocity: DVec3) {
        if !self.flying {
            self.velocity = velocity.with_y(velocity.y.max(self.velocity.y));
            self.on_ground = false;
        }
    }

    pub(crate) fn allow_flying(&mut self, allowed: bool) {
        self.may_fly = allowed;
        if !allowed && self.flying {
            // The server no longer believes in a flight, so what is left of this one is not
            // told. If it has the player further back, its correction says so.
            self.outbox.retain(|(_, input)| !input.flying);
            self.said = None;
            self.land();
        }
    }

    /// Moves on by `dt` seconds. `world` is what a walker collides with.
    pub(crate) fn update(&mut self, actions: &ActionState, dt: f64, world: &impl CollisionWorld) {
        if actions.pressed(Action::ToggleFlying) {
            self.toggle_flying(world);
        }
        if self.flying {
            let mut fly = self.as_fly();
            fly.update(actions, dt);
            (self.position, self.velocity) = (fly.position, fly.velocity);
            (self.yaw, self.pitch) = (fly.yaw, fly.pitch);
            return;
        }

        self.look(
            self.yaw + actions.axis(Axis::Turn),
            self.pitch + actions.axis(Axis::Tilt),
        );
        self.jump |= actions.pressed(Action::Jump);
        self.clock += dt;
        let mut steps = 0;
        // Not zero, because three frames of a sixtieth do not quite add up to a twentieth.
        while self.clock > TICK_SECONDS - 1.0e-6 {
            if steps == MOST_STEPS {
                self.clock = 0.0;
                break;
            }
            steps += 1;
            self.clock -= TICK_SECONDS;
            let intent = MoveIntent {
                forward: actions.axis(Axis::Advance),
                strafe: actions.axis(Axis::Strafe),
                yaw: self.yaw,
                jump: std::mem::take(&mut self.jump) || actions.held(Action::Jump),
                sneak: actions.held(Action::Sneak),
                sprint: actions.held(Action::Sprint),
            };
            self.walk(intent, world);
        }
    }

    fn toggle_flying(&mut self, world: &impl CollisionWorld) {
        if !self.flying {
            if self.may_fly {
                self.set_flying(true);
            }
        // Nobody lands inside a block: they would be stuck there.
        } else if !collides(world, &self.bounds()) {
            self.set_flying(false);
        }
    }

    /// One step on foot.
    fn walk(&mut self, intent: MoveIntent, world: &impl CollisionWorld) {
        let mut state = BodyState {
            body: Body::PLAYER,
            position: self.position,
            velocity: self.velocity,
            on_ground: self.on_ground,
        };
        step(&mut state, &intent, world, TICK_SECONDS);
        self.previous = self.position;
        (self.position, self.velocity) = (state.position, state.velocity);
        self.on_ground = state.on_ground;
        self.sneaking = intent.sneak;
        if let Some(id) = self.queue() {
            if self.history.len() == HISTORY {
                self.history.pop_front();
            }
            self.history.push_back(Taken {
                id,
                seq: None,
                intent,
            });
        }
    }

    /// The server disagrees with move number `seq`: goes to where it says and takes the steps
    /// since then again. Returns false if this is old news.
    pub(crate) fn correct(
        &mut self,
        seq: u32,
        position: DVec3,
        velocity: DVec3,
        world: &impl CollisionWorld,
    ) -> bool {
        if seq <= self.stale {
            return false;
        }
        // Until the server hears of this, it refuses what comes after, too.
        self.stale = self.seq;
        self.outbox.clear();
        self.said = None;
        self.teleport(position);
        if !self.flying {
            self.velocity = velocity;
            self.on_ground = is_supported(world, &self.bounds(), 0.0);
            // All steps after the last one up to `seq`, sent or not.
            let done = (self.history.iter())
                .rposition(|taken| taken.seq.is_some_and(|n| n <= seq))
                .map_or(0, |i| i + 1);
            let later: Vec<_> = self.history.drain(..).skip(done).collect();
            for taken in later {
                self.walk(taken.intent, world);
            }
        }
        true
    }

    /// The oldest move that the server has not been told of, with the number that it gets if it
    /// is sent now.
    pub(crate) fn next_move(&self) -> Option<MoveInput> {
        let (_, input) = self.outbox.front()?;
        Some(MoveInput {
            seq: self.seq + 1,
            ..*input
        })
    }

    /// The move from [`Self::next_move`] is on its way.
    pub(crate) fn was_sent(&mut self) {
        let Some((id, _)) = self.outbox.pop_front() else {
            return;
        };
        self.seq += 1;
        if let Some(taken) = self.history.iter_mut().find(|taken| taken.id == id) {
            taken.seq = Some(self.seq);
        }
    }

    /// Queues where a flight is by now: it is told as it is at the moment, not step by step. Call
    /// before sending. Does nothing on foot, where every step queues itself.
    pub(crate) fn note_flight(&mut self) {
        if !self.flying {
            return;
        }
        // One that is still waiting is out of date.
        if (self.outbox.back())
            .is_some_and(|(_, last)| last.flying && self.said != Some(self.report()))
        {
            self.outbox.pop_back();
        }
        self.queue();
    }

    /// The player as a move tells it, without the number.
    fn report(&self) -> MoveInput {
        MoveInput {
            seq: 0,
            position: self.position,
            velocity: self.velocity.as_vec3(),
            yaw: self.yaw,
            pitch: self.pitch,
            on_ground: !self.flying && self.on_ground,
            sneaking: !self.flying && self.sneaking,
            flying: self.flying,
        }
    }

    /// Adds a move to the outbox, unless it says nothing new. Returns what it is known by there.
    fn queue(&mut self) -> Option<u64> {
        let report = self.report();
        if self.said == Some(report) {
            return None;
        }
        self.said = Some(report);
        self.made += 1;
        // A server that takes nothing gets the latest.
        if self.outbox.len() == HISTORY {
            self.outbox.pop_front();
        }
        self.outbox.push_back((self.made, report));
        Some(self.made)
    }

    fn as_fly(&self) -> Fly {
        Fly {
            position: self.position,
            velocity: self.velocity,
            yaw: self.yaw,
            pitch: self.pitch,
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use outcrop_physics::Cell;
    use outcrop_types::BlockPos;

    use super::*;

    /// A floor whose top is at zero.
    struct Flat;

    impl CollisionWorld for Flat {
        fn cell(&self, pos: BlockPos) -> Cell<'_> {
            if pos.y < 0 { Cell::SOLID } else { Cell::EMPTY }
        }
    }

    const FRAME: f64 = 1.0 / 60.0;

    fn walker() -> Player {
        let mut player = Player::default();
        player.join(DVec3::new(0.5, 0.0, 0.5), 0.0, 0.0);
        player.set_flying(false);
        player
    }

    fn holding(actions: &[Action]) -> ActionState {
        let mut state = ActionState::default();
        actions.iter().for_each(|action| state.press(*action));
        state
    }

    /// Frames, with all moves sent after each.
    fn play(player: &mut Player, actions: &[Action], frames: u32) -> Vec<MoveInput> {
        let mut actions = holding(actions);
        let mut sent = Vec::new();
        for _ in 0..frames {
            player.update(&actions, FRAME, &Flat);
            actions.end_frame();
            player.note_flight();
            while let Some(input) = player.next_move() {
                sent.push(input);
                player.was_sent();
            }
        }
        sent
    }

    #[test]
    fn walks_at_twenty_steps_a_second_and_is_drawn_between_them() {
        let mut player = walker();
        play(&mut player, &[], 30);
        let sent = play(&mut player, &[Action::MoveForward], 60);
        assert_eq!(sent.len(), 20);
        assert!(sent.iter().all(|m| !m.flying && m.on_ground));
        assert_eq!(sent[0].seq + 19, sent[19].seq);

        // The camera moves a third of a step every frame.
        let mut before = player.eye();
        let actions = holding(&[Action::MoveForward]);
        for _ in 0..30 {
            player.update(&actions, FRAME, &Flat);
            let moved = (player.eye() - before).length();
            assert!((moved - 4.3 / 60.0).abs() < 1.0e-6, "{moved}");
            before = player.eye();
        }
        assert!((player.eye().y - EYE_HEIGHT).abs() < 1.0e-9);
        // Standing still, there is nothing to say.
        play(&mut player, &[], 60);
        assert!(play(&mut player, &[], 60).is_empty());
    }

    #[test]
    fn a_short_jump_between_two_steps_is_not_lost() {
        let mut player = walker();
        play(&mut player, &[], 30);
        let mut actions = holding(&[Action::Jump]);
        actions.release(Action::Jump);
        player.update(&actions, FRAME / 2.0, &Flat);
        play(&mut player, &[], 6);
        assert!(player.position.y > 0.3, "{}", player.position);
    }

    #[test]
    fn a_correction_takes_the_later_steps_again_and_only_once() {
        let mut player = walker();
        play(&mut player, &[], 30);
        let sent = play(&mut player, &[Action::MoveForward], 60);
        let end = player.position;
        // Ten steps back, the server has the player two blocks to the east.
        let (seq, at) = (sent[9].seq, sent[9].position + DVec3::X * 2.0);
        assert!(player.correct(seq, at, sent[9].velocity.as_dvec3(), &Flat));
        let expected = end + DVec3::X * 2.0;
        assert!(
            player.position.distance(expected) < 1.0e-6,
            "{}",
            player.position
        );
        // The server says the same about the moves it had not seen yet.
        assert!(!player.correct(sent[19].seq, DVec3::ZERO, DVec3::ZERO, &Flat));
        // The steps go out again, from the new place.
        let again = play(&mut player, &[], 1);
        assert_eq!(again.len(), 10);
        assert!(again[0].seq > sent[19].seq);
        assert!(player.correct(again[9].seq, DVec3::ZERO, DVec3::ZERO, &Flat));
        assert_eq!(player.position, DVec3::ZERO);
    }

    #[test]
    fn flying_lands_where_there_is_room_and_tells_the_server_first() {
        let mut player = Player::default();
        player.join(DVec3::new(0.5, -5.0, 0.5), 0.0, 0.0);
        play(&mut player, &[Action::ToggleFlying], 1);
        assert!(player.is_flying(), "inside the ground");

        player.teleport(DVec3::new(0.5, 3.0, 0.5));
        player.velocity = DVec3::new(96.0, 0.0, 0.0);
        let mut actions = holding(&[Action::ToggleFlying]);
        player.update(&actions, FRAME, &Flat);
        actions.end_frame();
        assert!(!player.is_flying());
        for _ in 0..2 {
            player.update(&actions, FRAME, &Flat);
        }
        let first = player.next_move().unwrap();
        assert!(first.flying);
        assert_eq!(first.velocity, Vec3::new(96.0, 0.0, 0.0));
        player.was_sent();
        let step = player.next_move().unwrap();
        assert!(!step.flying && step.velocity.x <= 5.6);

        // Not where flying is not allowed.
        player.allow_flying(false);
        play(&mut player, &[Action::ToggleFlying], 1);
        assert!(!player.is_flying());
        player.allow_flying(true);
        play(&mut player, &[Action::ToggleFlying], 1);
        assert!(player.is_flying());

        // A flight that is forbidden ends at once, and the server hears no more of it.
        player.teleport(DVec3::new(0.5, 9.0, 0.5));
        player.note_flight();
        player.allow_flying(false);
        assert!(!player.is_flying());
        let sent = play(&mut player, &[], 6);
        assert!(!sent.is_empty() && sent.iter().all(|m| !m.flying));
    }

    #[test]
    fn only_the_latest_of_a_flight_waits_for_a_busy_server() {
        let mut player = Player::default();
        player.join(DVec3::ZERO, 0.0, 0.0);
        player.note_flight();
        let first = player.next_move().unwrap();
        for x in 1..5 {
            player.teleport(DVec3::X * f64::from(x));
            player.note_flight();
            assert_eq!(player.next_move().unwrap().seq, first.seq);
        }
        assert_eq!(player.next_move().unwrap().position, DVec3::X * 4.0);
        player.was_sent();
        player.note_flight();
        assert_eq!(player.next_move(), None);
        player.teleport(DVec3::Y);
        player.note_flight();
        assert_eq!(player.next_move().unwrap().seq, first.seq + 1);
    }

    #[test]
    fn numbers_have_no_gaps_when_a_busy_server_misses_moves() {
        let mut player = walker();
        let first = play(&mut player, &[], 3);
        // Seven and a half seconds, of which the last five wait.
        let mut actions = holding(&[Action::MoveForward]);
        for _ in 0..450 {
            player.update(&actions, FRAME, &Flat);
            actions.end_frame();
        }
        let sent = play(&mut player, &[], 1);
        assert_eq!(sent.len(), HISTORY);
        let numbers: Vec<_> = sent.iter().map(|m| m.seq).collect();
        let from = first.last().unwrap().seq + 1;
        assert_eq!(numbers, (from..from + HISTORY as u32).collect::<Vec<_>>());
        // A correction still finds the steps that go with a number.
        let (seq, at) = (sent[90].seq, sent[90].position);
        let end = player.position;
        assert!(player.correct(seq, at, sent[90].velocity.as_dvec3(), &Flat));
        assert!(player.position.distance(end) < 1.0e-6, "{end}");
    }
}
