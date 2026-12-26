//! Connections: who is there, what they say, and how they leave.

use bevy_ecs::prelude::*;
use glam::DVec3;
use outcrop_protocol::{ClientMsg, PROTOCOL_VERSION, ServerMsg};
use outcrop_types::{Error, PlayerId, Result};

use crate::persistence::WorldInfo;
use crate::transport::ServerEnd;
use crate::view::View;

/// A client that floods the server is read over several ticks instead of stalling one.
const MESSAGES_PER_TICK: usize = 256;

/// One connection. The entity becomes a player with the first message.
#[derive(Component)]
pub(crate) struct Client {
    transport: ServerEnd,
    /// What the client said since the last tick, in order. Each system picks the messages it
    /// is there for.
    pub inbox: Vec<ClientMsg>,
}

#[derive(Component, Debug)]
#[expect(dead_code, reason = "only logged so far")]
pub(crate) struct Player {
    pub id: PlayerId,
    pub name: String,
}

/// Where a player is and looks.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct Pose {
    /// Centre of the feet.
    pub position: DVec3,
    pub yaw: f32,
    pub pitch: f32,
}

/// Number of the last player. Never reused.
#[derive(Resource, Default)]
pub(crate) struct LastPlayer(u32);

impl Client {
    pub fn new(transport: ServerEnd) -> Self {
        Self {
            transport,
            inbox: Vec::new(),
        }
    }

    /// Sends a message. If the client is gone, [`receive`] notices in the next tick.
    pub fn send(&mut self, msg: ServerMsg) -> Result<()> {
        self.transport.send(msg)
    }

    pub fn unread(&self) -> usize {
        self.transport.unread()
    }

    /// Tells the client why the connection ends. The caller removes the entity.
    pub fn dismiss(&mut self, reason: &str) {
        // If this does not fit, the client still sees that the connection is gone.
        let _ = self.send(ServerMsg::Disconnect {
            reason: reason.to_owned(),
        });
    }

    fn next(&mut self) -> Result<Option<ClientMsg>, Leave> {
        self.transport.try_recv().map_err(|error| match error {
            Error::Disconnected => Leave::Gone,
            error => Leave::Dismissed(error.to_string()),
        })
    }
}

/// Why a connection ends.
enum Leave {
    /// With or without a goodbye.
    Gone,
    Dismissed(String),
}

/// Fills the inboxes, lets clients join and removes those that left or broke the rules.
pub(crate) fn receive(
    mut commands: Commands,
    mut clients: Query<(Entity, &mut Client, Option<&Player>)>,
    mut last: ResMut<LastPlayer>,
    info: Res<WorldInfo>,
) {
    for (entity, mut client, player) in &mut clients {
        client.inbox.clear();
        let joined = match read(&mut client, player.is_some()) {
            Ok(joined) => joined,
            Err(leave) => {
                match leave {
                    Leave::Gone => tracing::info!(?player, "client left"),
                    Leave::Dismissed(reason) => {
                        tracing::warn!(?player, reason, "client dismissed");
                        client.dismiss(&reason);
                    }
                }
                commands.entity(entity).despawn();
                continue;
            }
        };
        if let Some((name, view_distance)) = joined {
            last.0 += 1;
            let id = PlayerId(last.0);
            let pose = Pose {
                position: info.0.spawn,
                yaw: 0.0,
                pitch: 0.0,
            };
            let welcome = ServerMsg::Welcome {
                protocol: PROTOCOL_VERSION,
                player: id,
                position: pose.position,
                yaw: pose.yaw,
                pitch: pose.pitch,
                time: info.0.time,
                game_mode: info.0.game_mode,
            };
            // Nothing was sent before, so there is room.
            let _ = client.send(welcome);
            let player = Player { id, name };
            tracing::info!(?player, "client joined");
            commands
                .entity(entity)
                .insert((player, pose, View::new(view_distance)));
        }
    }
}

/// Moves waiting messages to the inbox. Returns name and view distance if the client joins.
fn read(client: &mut Client, mut joined: bool) -> Result<Option<(String, u8)>, Leave> {
    let mut hello = None;
    for _ in 0..MESSAGES_PER_TICK {
        let Some(msg) = client.next()? else {
            break;
        };
        match msg {
            ClientMsg::Hello {
                protocol,
                name,
                view_distance,
            } => {
                if joined {
                    return Err(Leave::Dismissed("said hello twice".into()));
                }
                if protocol != PROTOCOL_VERSION {
                    return Err(Leave::Dismissed(format!(
                        "the server speaks protocol {PROTOCOL_VERSION}, the client {protocol}"
                    )));
                }
                joined = true;
                hello = Some((name, view_distance));
            }
            _ if !joined => return Err(Leave::Dismissed("did not say hello first".into())),
            ClientMsg::Goodbye => return Err(Leave::Gone),
            msg => client.inbox.push(msg),
        }
    }
    Ok(hello)
}
