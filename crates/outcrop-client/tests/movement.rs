//! A walking client and a real server, with a connection that takes its time.

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Screen, content, solid};
use outcrop_client::{Action, ActionState, Client, ViewDistance};
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{ClientMsg, ClientTransport, ColumnGenerator, ServerMsg};
use outcrop_sim::{ServerConfig, Sim};
use outcrop_types::{BlockPos, BlockState, ColumnPos, Result, TICK_SECONDS};
use outcrop_world::{Column, ColumnStage};

/// A floor whose top is at this height.
const FLOOR: i32 = 64;

struct Flat(BlockState);

impl ColumnGenerator for Flat {
    fn generate(&self, pos: ColumnPos) -> Column {
        let mut column = Column::empty(pos);
        let origin = pos.section(0).origin();
        for z in origin.z..origin.z + 32 {
            for x in origin.x..origin.x + 32 {
                column.set(BlockPos::new(x, FLOOR - 1, z), self.0);
            }
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(8, FLOOR, 8)
    }

    fn version(&self) -> u32 {
        1
    }
}

/// What is on its way, each with the step at which it arrives.
#[derive(Default)]
struct Wire {
    now: u32,
    delay: u32,
    up: VecDeque<(u32, ClientMsg)>,
    down: VecDeque<(u32, ServerMsg)>,
}

/// The client's end of the wire.
struct Delayed(Arc<Mutex<Wire>>);

impl ClientTransport for Delayed {
    fn send(&mut self, msg: ClientMsg) -> Result<()> {
        let mut wire = self.0.lock().unwrap();
        let at = wire.now + wire.delay;
        wire.up.push_back((at, msg));
        Ok(())
    }

    fn try_recv(&mut self) -> Result<Option<ServerMsg>> {
        let mut wire = self.0.lock().unwrap();
        let arrived = wire.down.front().is_some_and(|(at, _)| *at <= wire.now);
        Ok(arrived
            .then(|| wire.down.pop_front())
            .flatten()
            .map(|(_, msg)| msg))
    }
}

/// What the world does in one step of the client.
#[derive(Clone, Copy, Default)]
struct Step {
    /// The connection holds back what the client says.
    held: bool,
    /// The server does not get to tick, and learns of it as `Server` tells it.
    stalled: bool,
}

struct Game {
    sim: Sim,
    server: Box<dyn ClientTransport>,
    wire: Arc<Mutex<Wire>>,
    client: Client,
    screen: Screen,
    steps: u32,
}

impl Game {
    /// Walking on the floor, with the world around loaded.
    fn new(content: &Arc<Content>, delay: u32) -> Self {
        let jobs = Arc::new(JobPool::new(3).unwrap());
        let generator = Arc::new(Flat(solid(content)));
        let config = ServerConfig::new(1, Arc::clone(content), generator, Arc::clone(&jobs));
        let mut sim = Sim::new(config).unwrap();
        let server = sim.connect();
        let wire = Arc::new(Mutex::new(Wire {
            delay,
            ..Wire::default()
        }));
        let transport = Box::new(Delayed(Arc::clone(&wire)));
        let view = ViewDistance::new(2);
        let client = Client::join(transport, Arc::clone(content), jobs, view).unwrap();
        let mut game = Self {
            sim,
            server,
            wire,
            client,
            screen: Screen::default(),
            steps: 0,
        };
        let started = Instant::now();
        while !game.client.is_loaded() {
            game.step(&ActionState::default(), Step::default());
            let camera = common::camera(game.client.player.eye());
            game.client.mesh(&camera, &mut game.screen);
            assert!(started.elapsed() < Duration::from_secs(30), "stuck");
            std::thread::sleep(Duration::from_millis(1));
        }
        game.client.player.set_flying(false);
        game
    }

    /// One tick of both, or what is left of it.
    fn step(&mut self, actions: &ActionState, step: Step) {
        let mut wire = self.wire.lock().unwrap();
        wire.now += 1;
        while !step.held && wire.up.front().is_some_and(|(at, _)| *at <= wire.now) {
            let (_, msg) = wire.up.pop_front().unwrap();
            self.server.send(msg).unwrap();
        }
        drop(wire);
        if step.stalled {
            self.sim.lose_ticks(1);
        } else {
            self.sim.tick();
        }
        let mut wire = self.wire.lock().unwrap();
        let at = wire.now + wire.delay;
        while let Some(msg) = self.server.try_recv().unwrap() {
            wire.down.push_back((at, msg));
        }
        drop(wire);
        self.client.receive(&mut self.screen, None).unwrap();
        self.client.steer(actions, TICK_SECONDS);
        self.client.send_move().unwrap();
    }

    /// Walks back and forth, two seconds each way. Returns the corrections of every step.
    fn walk(&mut self, count: u32, what: impl Fn(u32) -> Step) -> Vec<u32> {
        let mut forward = ActionState::default();
        forward.press(Action::MoveForward);
        (0..count)
            .map(|i| {
                let yaw = if (self.steps / 40).is_multiple_of(2) {
                    0.0
                } else {
                    std::f32::consts::PI
                };
                self.client.player.look(yaw, 0.0);
                self.steps += 1;
                let before = self.client.corrections();
                self.step(&forward, what(i));
                self.client.corrections() - before
            })
            .collect()
    }
}

/// Steps in a second.
const SECOND: usize = 20;

/// The step of the last correction, if any.
fn last(corrections: &[u32]) -> Option<usize> {
    corrections.iter().rposition(|n| *n > 0)
}

#[test]
fn a_walker_recovers_within_a_second_from_a_connection_that_stalls() {
    let content = content();
    for delay in [0, 1, 2, 4] {
        let mut game = Game::new(&content, delay);
        assert_eq!(last(&game.walk(60, |_| Step::default())), None);
        // Three seconds of steps arrive at once, more than the two that the server allows.
        let held = |i| Step {
            held: i < 60,
            ..Step::default()
        };
        let corrections = game.walk(300, held);
        assert_eq!(corrections.iter().sum::<u32>(), 1, "delay {delay}");
        let at = last(&corrections).unwrap();
        assert!(at < 60 + SECOND, "delay {delay}: step {at}");
    }
}

#[test]
fn a_slow_server_corrects_nobody() {
    let content = content();
    for delay in [0, 1, 4] {
        let mut game = Game::new(&content, delay);
        let stalled: [fn(u32) -> Step; 3] = [
            // Half as many ticks as there should be, for fifteen seconds.
            |i| Step {
                stalled: i % 2 == 0,
                ..Step::default()
            },
            // Nothing for three seconds, and for ten.
            |i| Step {
                stalled: i < 60,
                ..Step::default()
            },
            |i| Step {
                stalled: i < 200,
                ..Step::default()
            },
        ];
        for (case, what) in stalled.into_iter().enumerate() {
            let corrections = game.walk(300, what);
            assert_eq!(last(&corrections), None, "delay {delay}, case {case}");
        }
    }
}
