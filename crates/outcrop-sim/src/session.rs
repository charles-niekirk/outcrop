//! Connections: who is there, what they say, and how they leave.

use bevy_ecs::prelude::*;
use glam::DVec3;
use outcrop_protocol::{ClientMsg, PROTOCOL_VERSION, ServerMsg};
use outcrop_types::{Error, GameMode, PlayerId, Result};
use rustc_hash::FxHashSet;

use crate::edit::Editor;
use crate::inventory::{Carrier, Inventory, SeenItems, Viewing};
use crate::persistence::{Storage, WorldInfo};
use crate::player_move::{self, Blocks, Steps};
use crate::survival;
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
    /// The time of day was due while they were not reading. For `time`.
    pub owed_time: bool,
}

#[derive(Component, Debug)]
#[expect(dead_code, reason = "only logged so far")]
pub(crate) struct Player {
    pub id: PlayerId,
    pub name: String,
}

/// A client that said hello and waits for what was saved of its player.
#[derive(Component)]
pub(crate) struct Joining {
    name: String,
    view_distance: u8,
}

/// A player who is gone. Saved and removed at the end of the tick, after what they last said.
#[derive(Component)]
pub(crate) struct Leaving;

/// Where a player is and looks.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct Pose {
    /// Centre of the feet.
    pub position: DVec3,
    pub yaw: f32,
    pub pitch: f32,
    pub flying: bool,
}

/// Number of the last player. Never reused.
#[derive(Resource, Default)]
pub(crate) struct LastPlayer(u32);

impl Client {
    pub fn new(transport: ServerEnd) -> Self {
        Self {
            transport,
            inbox: Vec::new(),
            owed_time: false,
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

/// Fills the inboxes, lets clients join and sees off those that left or broke the rules.
pub(crate) fn receive(
    mut commands: Commands,
    mut clients: Query<(Entity, &mut Client, Option<&Player>, Option<&Joining>)>,
    mut last: ResMut<LastPlayer>,
    info: Res<WorldInfo>,
    content: Res<Blocks>,
    mut storage: ResMut<Storage>,
) {
    // Whoever leaves goes before anybody comes, or those who come back at once would find their
    // own name taken.
    let mut hellos = Vec::new();
    let mut left = FxHashSet::default();
    for (entity, mut client, player, joining) in &mut clients {
        client.inbox.clear();
        match read(&mut client, player.is_some() || joining.is_some()) {
            Ok(None) if joining.is_none() => {}
            Ok(hello) => hellos.push((entity, hello)),
            Err(leave) => {
                match leave {
                    Leave::Gone => tracing::info!(?player, "client left"),
                    Leave::Dismissed(reason) => {
                        tracing::warn!(?player, reason, "client dismissed");
                        client.dismiss(&reason);
                    }
                }
                left.insert(entity);
                if player.is_some() {
                    // Saved at the end of the tick, after their last moves. Without a view they
                    // hold on to no columns in the meantime.
                    commands.entity(entity).remove::<View>().insert(Leaving);
                } else {
                    storage.take_player(entity);
                    commands.entity(entity).despawn();
                }
            }
        }
    }
    if hellos.is_empty() {
        return;
    }
    let here = clients.iter().filter(|(entity, ..)| !left.contains(entity));
    let here = here.filter_map(|(_, _, player, joining)| {
        let name = player.map(|player| &player.name);
        name.or(joining.map(|joining| &joining.name)).cloned()
    });
    let mut names: FxHashSet<String> = here.collect();
    for (entity, hello) in hellos {
        let Ok((_, mut client, _, joining)) = clients.get_mut(entity) else {
            continue;
        };
        if let Some((name, _)) = &hello
            && !names.insert(name.clone())
        {
            // They would have everything twice.
            tracing::warn!(name, "client dismissed: the name is taken");
            client.dismiss("a player of this name is here already");
            commands.entity(entity).despawn();
            continue;
        }
        let (name, view_distance, saved) = match (hello, joining) {
            (Some((name, view_distance)), _) if storage.keeps() => {
                storage.load_player(entity, &name);
                let joining = Joining {
                    name,
                    view_distance,
                };
                commands.entity(entity).insert(joining);
                continue;
            }
            (Some((name, view_distance)), _) => (name, view_distance, None),
            (None, Some(joining)) => {
                let Some(saved) = storage.take_player(entity) else {
                    continue;
                };
                commands.entity(entity).remove::<Joining>();
                (joining.name.clone(), joining.view_distance, saved)
            }
            (None, None) => continue,
        };

        last.0 += 1;
        let id = PlayerId(last.0);
        // Whatever is wrong with the rest.
        let inventory = saved.map_or_else(Inventory::default, |saved| {
            Inventory::new(saved.items, saved.held)
        });
        let vitals = saved.map(|saved| saved.vitals);
        // Where they were, unless that is nowhere a player could be, or they left dead.
        let saved = saved.filter(|saved| {
            saved.vitals.health > 0
                && player_move::is_possible(saved.position)
                && saved.yaw.is_finite()
                && saved.pitch.is_finite()
        });
        let pose = match saved {
            Some(saved) => Pose {
                position: saved.position,
                yaw: saved.yaw,
                pitch: saved.pitch,
                flying: saved.flying,
            },
            None => Pose {
                position: info.0.spawn,
                yaw: 0.0,
                pitch: 0.0,
                flying: false,
            },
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
        if pose.flying && info.0.game_mode == GameMode::Creative {
            let _ = client.send(ServerMsg::SetFlying(true));
        }
        let _ = client.send(ServerMsg::HeldSlot(inventory.held_slot()));
        storage.joined(&name);
        let mut steps = Steps::default();
        let body = survival::join(vitals, &pose, &mut steps);
        let player = Player { id, name };
        tracing::info!(?player, "client joined");
        commands.entity(entity).insert((
            player,
            pose,
            View::new(view_distance),
            Editor::new(&pose),
            steps,
            Carrier::new(inventory, &content.0.items),
            Viewing::default(),
            SeenItems::default(),
            body,
        ));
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
