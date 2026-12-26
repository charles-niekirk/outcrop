//! One player's end of a connection.

use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::DVec3;
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{ClientMsg, ClientTransport, MoveInput, PROTOCOL_VERSION, ServerMsg};
use outcrop_render::Camera;
use outcrop_types::{BlockPos, Error, Result};

use crate::{ActionState, ClientWorld, Fly, MeshSink, ViewDistance};

/// The player, the world around them, and the connection to the server that both come from.
pub struct Client {
    transport: Box<dyn ClientTransport>,
    pub world: ClientWorld,
    /// Where the player is. Means nothing before [`Self::has_joined`].
    pub player: Fly,
    view: ViewDistance,
    joined: bool,
    /// Number of the last move that was sent.
    seq: u32,
    /// What it said.
    sent: Option<Fly>,
    corrections: u32,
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
            world: ClientWorld::new(content, jobs),
            player: Fly::default(),
            view,
            joined: false,
            seq: 0,
            sent: None,
            corrections: 0,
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

    /// Applies what the server has sent, for no longer than `budget`. The rest waits for the
    /// next call.
    ///
    /// # Errors
    /// If the connection has ended, with the server's reason if it gave one.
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
                ..
            } => {
                if protocol != PROTOCOL_VERSION {
                    return Err(Error::Decode(format!(
                        "the server speaks protocol {protocol}, this client {PROTOCOL_VERSION}"
                    )));
                }
                self.player.teleport(position);
                self.player.look(yaw, pitch);
                self.joined = true;
            }
            ServerMsg::ColumnLoaded(column) => self.world.load(column),
            ServerMsg::ColumnUnloaded(pos) => self.world.unload(pos, sink),
            ServerMsg::BlocksChanged { section, blocks } => {
                self.world.set_blocks(section, &blocks);
            }
            ServerMsg::LightChanged { section, light } => self.world.set_light(section, light),
            ServerMsg::CorrectPosition { seq, position, .. } => {
                tracing::warn!(seq, %position, "the server corrected the position");
                self.corrections += 1;
                self.player.teleport(position);
            }
            ServerMsg::Disconnect { reason } => {
                tracing::error!(reason, "the server closed the connection");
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
            self.player.update(actions, dt);
        }
    }

    /// Tells the server where the player is, if that has changed. Call once per tick.
    pub fn send_move(&mut self) -> Result<()> {
        if !self.joined || self.sent == Some(self.player) {
            return Ok(());
        }
        let Fly {
            position,
            velocity,
            yaw,
            pitch,
        } = self.player;
        let input = MoveInput {
            seq: self.seq + 1,
            position,
            velocity: velocity.as_vec3(),
            yaw,
            pitch,
            on_ground: false,
            sneaking: false,
            flying: true,
        };
        match self.transport.send(ClientMsg::Move(input)) {
            Ok(()) => {
                self.seq += 1;
                self.sent = Some(self.player);
                Ok(())
            }
            // The server is busy. The next move says it all.
            Err(Error::Full) => Ok(()),
            Err(error) => Err(error),
        }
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
