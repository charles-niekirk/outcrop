//! One player's end of a connection.

use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::DVec3;
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_physics::Voxels;
use outcrop_protocol::{ClientMsg, ClientTransport, PROTOCOL_VERSION, ServerMsg};
use outcrop_render::{Camera, MovingBlock};
use outcrop_types::{BlockPos, Error, GameMode, Result, WorldTime};
use outcrop_world::RayHit;

use crate::clock::Clock;
use crate::edit::{Aim, Edit, Edits, Tool, look_at};
use crate::falling::Falling;
use crate::sound::Noises;
use crate::{ActionState, ClientWorld, Hand, MeshSink, Player, ViewDistance};

/// The player, the world around them, and the connection to the server that both come from.
pub struct Client {
    transport: Box<dyn ClientTransport>,
    pub world: ClientWorld,
    /// Where the player is. Means nothing before [`Self::has_joined`].
    pub player: Player,
    /// What the player places.
    pub hand: Hand,
    /// Those that the server has not answered.
    edits: Edits,
    falling: Falling,
    /// Of the player's edits, for [`Soundscape`](crate::Soundscape).
    pub(crate) noises: Noises,
    content: Arc<Content>,
    view: ViewDistance,
    /// Whether the server has yet to hear of the view distance.
    view_unsent: bool,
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
            hand: Hand::new(&content),
            edits: Edits::default(),
            falling: Falling::default(),
            noises: Noises::default(),
            content,
            view,
            view_unsent: false,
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

    /// Sees this far from now on. The server sends and takes back columns as it goes.
    ///
    /// # Errors
    /// If the message cannot be sent for another reason than that the server is busy or gone.
    pub fn set_view_distance(&mut self, view: ViewDistance) -> Result<()> {
        if view != self.view {
            self.view = view;
            self.view_unsent = true;
            self.send_view_distance()?;
        }
        Ok(())
    }

    /// Kept until the server has room for it.
    fn send_view_distance(&mut self) -> Result<()> {
        if !self.view_unsent {
            return Ok(());
        }
        let msg = ClientMsg::SetViewDistance(self.view.requested());
        match self.transport.send(msg) {
            Ok(()) => self.view_unsent = false,
            Err(Error::Full | Error::Disconnected) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }

    /// How often the server has put the player somewhere else.
    pub fn corrections(&self) -> u32 {
        self.corrections
    }

    /// How many blocks the player sees differently from the server, until it has answered. Stairs
    /// that join one of these do not count.
    pub fn unanswered_edits(&self) -> usize {
        self.edits.len()
    }

    /// How many edits the server has refused. Their blocks are back as they were.
    pub fn refused_edits(&self) -> u32 {
        self.edits.refused()
    }

    /// The name of the item in the hand, if there is any.
    pub fn held(&self) -> Option<&str> {
        self.content.items.name(self.hand.item()?)
    }

    /// Takes the item of this name in the hand. Returns false if there is none that is placed.
    pub fn take(&mut self, name: &str) -> bool {
        let item = self.content.items.id(name);
        item.is_some_and(|item| self.hand.take(item))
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
            ServerMsg::ColumnLoaded(column) => {
                self.edits
                    .load(&mut self.world, &self.content.blocks, column);
            }
            ServerMsg::ColumnUnloaded(pos) => self.world.unload(pos, sink),
            ServerMsg::BlocksChanged { section, blocks } => {
                self.edits
                    .change_blocks(&mut self.world, &self.content.blocks, section, blocks);
            }
            ServerMsg::LightChanged { section, light } => {
                self.edits
                    .change_light(&mut self.world, &self.content.blocks, section, light);
            }
            ServerMsg::EditResult { seq, accepted } => {
                if !accepted {
                    tracing::debug!(seq, "the server refused an edit");
                }
                self.edits
                    .answer(&mut self.world, &self.content.blocks, seq, accepted);
            }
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
            ServerMsg::FallingBlocks(blocks) => {
                let mut all = blocks.iter();
                numbers(all.all(|block| block.position.is_finite() && block.moved.is_finite()))?;
                self.falling.hear(blocks);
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

    /// The block that the player looks at, if it is within reach, and the side of it.
    pub fn target(&self) -> Option<RayHit> {
        let (eye, forward) = (self.player.eye(), self.forward());
        look_at(&self.world, &self.content.blocks, eye, forward)
    }

    fn forward(&self) -> DVec3 {
        let Player { yaw, pitch, .. } = self.player;
        // Only its direction matters here.
        let camera = Camera {
            position: self.player.eye(),
            yaw,
            pitch,
            fov_y: 1.0,
            aspect: 1.0,
        };
        camera.forward().as_dvec3()
    }

    /// Breaks and places blocks as the actions say, and shows the result at once. Call in every
    /// frame, after [`Self::steer`], so that it goes by where the player looks now.
    pub fn interact(&mut self, actions: &ActionState, dt: f64) -> Result<()> {
        if !self.joined {
            return Ok(());
        }
        self.edits.settle(&mut self.world, dt);
        self.hand.choose(actions);
        for tool in Tool::ALL {
            if !self.hand.wants(tool, actions, dt) {
                continue;
            }
            let Some(edit) = self.plan(tool) else {
                continue;
            };
            // The server judges the reach by where it believes the player to be.
            self.send_move()?;
            match self.transport.send(edit.message(self.edits.next())) {
                Ok(()) => {
                    let before = self.world.block(edit.pos);
                    (self.noises).note(&self.content.blocks, edit.pos, before, edit.state);
                    self.edits
                        .predict(&mut self.world, &self.content.blocks, &edit);
                    self.hand.acted(tool, actions);
                }
                // What the server never hears of is not shown either. See `send_move`.
                Err(Error::Full | Error::Disconnected) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// What a button would do now.
    fn plan(&self, tool: Tool) -> Option<Edit> {
        let blocks = &self.content.blocks;
        let hit = self.target()?;
        match tool {
            Tool::Break => Edit::breaking(&self.world, blocks, &hit),
            Tool::Place => {
                let body = self.player.bounds();
                let aim = Aim::new(self.player.eye(), self.forward(), self.player.yaw, &hit);
                Edit::placing(&self.world, blocks, &hit, self.hand.state()?, &aim, &body)
            }
        }
    }

    /// Tells the server where the player is, if that has changed. Call once per tick.
    pub fn send_move(&mut self) -> Result<()> {
        self.send_view_distance()?;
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
        self.falling.advance(dt);
    }

    /// The blocks that are falling, where they are drawn now.
    pub fn falling(&self) -> impl Iterator<Item = MovingBlock> {
        self.falling.shown(&self.world, &self.content.blocks)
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
