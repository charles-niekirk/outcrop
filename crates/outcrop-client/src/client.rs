//! One player's end of a connection.

use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::DVec3;
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_physics::Voxels;
use outcrop_protocol::{ClientMsg, ClientTransport, PROTOCOL_VERSION, ServerMsg};
use outcrop_render::Camera;
use outcrop_types::{BlockPos, Error, GameMode, Result, WorldTime};

use crate::{ActionState, ClientWorld, MeshSink, Player, ViewDistance, clock::Clock};

/// The player, the world around them, and the connection to the server that both come from.
pub struct Client {
    transport: Box<dyn ClientTransport>,
    pub world: ClientWorld,
    /// Where the player is. Means nothing before [`Self::has_joined`].
    pub player: Player,
    /// For the blocks that the player walks on.
    content: Arc<Content>,
    view: ViewDistance,
    joined: bool,
    corrections: u32,
    farewell: Option<String>,
    clock: Clock,
    /// Whether [`Self::set_time`] waits for its answer.
    setting_time: bool,
}

impl Client {
    /// Says hello. The answer, and with it the player's position, comes with a later
    /// [`Self::receive`].
    pub fn join(
        mut transport: Box<dyn ClientTransport>,
        content: Arc<Content>,
        jobs: Arc<JobPool>,
        view: ViewDistance,
    ) -> Result<Self> {
        transport.send(ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            name: "Player".into(),
            view_distance: view.requested(),
        })?;
        Ok(Self {
            transport,
            world: ClientWorld::new(Arc::clone(&content), jobs),
            player: Player::default(),
            content,
            view,
            joined: false,
            corrections: 0,
            farewell: None,
            clock: Clock::default(),
            setting_time: false,
        })
    }

    pub fn has_joined(&self) -> bool {
        self.joined
    }

    pub fn view(&self) -> ViewDistance {
        self.view
    }

    /// How often the server has put the player somewhere else.
    pub fn corrections(&self) -> u32 {
        self.corrections
    }

    /// Why the server closed the connection, if it said so before [`Self::receive`] failed.
    pub fn farewell(&self) -> Option<&str> {
        self.farewell.as_deref()
    }

    /// Applies what the server has sent, for no longer than `budget`. The rest waits for the
    /// next call.
    ///
    /// # Errors
    /// If the connection has ended. [`Self::farewell`] may know why.
    pub fn receive(&mut self, sink: &mut impl MeshSink, budget: Option<Duration>) -> Result<()> {
        let started = Instant::now();
        while let Some(msg) = self.transport.try_recv()? {
            self.apply(msg, sink)?;
            if budget.is_some_and(|budget| started.elapsed() >= budget) {
                break;
            }
        }
        Ok(())
    }

    fn apply(&mut self, msg: ServerMsg, sink: &mut impl MeshSink) -> Result<()> {
        match msg {
            ServerMsg::Welcome {
                protocol,
                position,
                yaw,
                pitch,
                game_mode,
                time,
                ..
            } => {
                if protocol != PROTOCOL_VERSION {
                    return Err(Error::Decode(format!(
                        "the server speaks protocol {protocol}, this client {PROTOCOL_VERSION}"
                    )));
                }
                numbers(position.is_finite() && yaw.is_finite() && pitch.is_finite())?;
                self.player.join(position, yaw, pitch);
                self.player.allow_flying(game_mode == GameMode::Creative);
                self.clock.set(time);
                self.joined = true;
            }
            ServerMsg::Time(time) => self.clock.hear(time),
            ServerMsg::TimeSet(time) => {
                self.clock.set(time);
                self.setting_time = false;
            }
            ServerMsg::SetFlying(flying) => self.player.set_flying(flying),
            ServerMsg::GameModeChanged(mode) => {
                self.player.allow_flying(mode == GameMode::Creative);
            }
            ServerMsg::ColumnLoaded(column) => self.world.load(column),
            ServerMsg::ColumnUnloaded(pos) => self.world.unload(pos, sink),
            ServerMsg::BlocksChanged { section, blocks } => {
                self.world.set_blocks(section, &blocks);
            }
            ServerMsg::LightChanged { section, light } => self.world.set_light(section, light),
            ServerMsg::CorrectPosition {
                seq,
                position,
                velocity,
            } => {
                numbers(position.is_finite() && velocity.is_finite())?;
                let world = Voxels::new(&self.content.blocks, |pos| self.world.block(pos));
                // The server says it again for every move that it had on its way here.
                if self
                    .player
                    .correct(seq, position, velocity.as_dvec3(), &world)
                {
                    tracing::warn!(seq, %position, "the server corrected the position");
                    self.corrections += 1;
                }
            }
            ServerMsg::Disconnect { reason } => {
                tracing::error!(reason, "the server closed the connection");
                self.farewell = Some(reason);
                return Err(Error::Disconnected);
            }
            // Nothing sends or shows these yet.
            other => tracing::debug!(?other, "ignored"),
        }
        Ok(())
    }

    /// Moves the player as the actions say. Does nothing before the server has said where they
    /// are.
    pub fn steer(&mut self, actions: &ActionState, dt: f64) {
        if self.joined {
            let world = Voxels::new(&self.content.blocks, |pos| self.world.block(pos));
            self.player.update(actions, dt, &world);
        }
    }

    /// Tells the server where the player is, if that has changed. Call once per tick.
    pub fn send_move(&mut self) -> Result<()> {
        if !self.joined {
            return Ok(());
        }
        self.player.note_flight();
        // Ends, since nothing is queued meanwhile.
        while let Some(input) = self.player.next_move() {
            match self.transport.send(ClientMsg::Move(input)) {
                Ok(()) => self.player.was_sent(),
                // If the server is busy, the move waits. If it is gone, `receive` says so, after
                // the messages in which it may have said why.
                Err(Error::Full | Error::Disconnected) => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Lets `dt` seconds of the world's day pass. Call once per frame.
    pub fn advance_time(&mut self, dt: f64) {
        self.clock.advance(dt);
    }

    /// The world's time, which means nothing before [`Self::has_joined`].
    pub fn time(&self) -> WorldTime {
        self.clock.time()
    }

    /// The fraction of the day, as [`WorldTime::day_fraction`], but running between ticks.
    pub fn day_fraction(&self) -> f32 {
        self.clock.day_fraction()
    }

    /// Asks the server to jump to `time`, for debugging and scripts. It allows that in creative
    /// mode; the clock follows when [`Self::is_setting_time`] is `false` again.
    ///
    /// # Errors
    /// If the message cannot be sent.
    pub fn set_time(&mut self, time: WorldTime) -> Result<()> {
        self.transport.send(ClientMsg::SetTime(time))?;
        self.setting_time = true;
        Ok(())
    }

    pub fn is_setting_time(&self) -> bool {
        self.setting_time
    }

    /// Takes in finished meshes and starts new ones, for a view from `camera`.
    pub fn mesh(&mut self, camera: &Camera, sink: &mut impl MeshSink) {
        self.world.finish_meshes(sink);
        self.world.start_meshes(camera);
    }

    /// Whether all columns within the view distance are here and on their way to the screen.
    pub fn is_loaded(&self) -> bool {
        let center = BlockPos::containing(self.player.position).column();
        self.joined
            && self.world.is_meshed()
            && (self.view.sent(center)).all(|pos| self.world.column(pos).is_some())
    }

    /// The horizontal distance in blocks from the player to the nearest column that is not drawn
    /// yet. The fog should hide it.
    pub fn edge(&self) -> f64 {
        let DVec3 { x, z, .. } = self.player.position;
        let center = BlockPos::containing(self.player.position).column();
        let missing = (self.view.sent(center)).filter(|pos| !self.world.is_surrounded(*pos));
        let distance = |pos: outcrop_types::ColumnPos| {
            let corner = pos.section(0).origin().min_corner();
            let size = f64::from(outcrop_types::SECTION_SIZE);
            let gap = |at: f64, from: f64| (from - at).max(at - from - size).max(0.0);
            gap(x, corner.x).hypot(gap(z, corner.z))
        };
        missing.map(distance).fold(f64::INFINITY, f64::min)
    }

    /// Says goodbye. Dropping the client has the same effect on the server.
    pub fn leave(mut self) {
        // If this does not fit, the server sees the closed connection.
        let _ = self.transport.send(ClientMsg::Goodbye);
    }
}

/// Refuses a position that is no number: nothing could be computed with it.
fn numbers(finite: bool) -> Result<()> {
    finite
        .then_some(())
        .ok_or_else(|| Error::Decode("the server sent a position that is no number".into()))
}
