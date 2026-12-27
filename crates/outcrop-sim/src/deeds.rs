//! What players do in a tick: they move, and break and place blocks.
//!
//! Each message is judged by the world and the place that the one before it left. A player steps
//! into the gap that they have just opened, and builds where they have just stood, so neither all
//! moves nor all edits can go first. Nobody knows such an order between two players, so there
//! whoever has been here longer goes first.

use bevy_ecs::prelude::*;
use glam::DVec3;
use outcrop_physics::Voxels;
use outcrop_protocol::ClientMsg;
use outcrop_types::GameMode;

use crate::chunks::Chunks;
use crate::edit::{self, Editor};
use crate::persistence::WorldInfo;
use crate::player_move::{Blocks, Judge, Lost, Steps};
use crate::session::{Client, Pose};

/// Goes through the inboxes, one player after the other.
pub(crate) fn apply(
    mut players: Query<(&mut Client, &mut Pose, &mut Steps, &mut Editor)>,
    mut chunks: ResMut<Chunks>,
    content: Res<Blocks>,
    info: Res<WorldInfo>,
    mut lost: ResMut<Lost>,
    // Where everyone stands, in the order of the players. Reused.
    mut feet: Local<Vec<DVec3>>,
) {
    let content = &*content.0;
    let chunks = &mut *chunks;
    let may_fly = info.0.game_mode == GameMode::Creative;
    let lost = std::mem::take(&mut lost.0);
    feet.clear();
    feet.extend(players.iter().map(|(_, pose, ..)| pose.position));
    for (i, (mut client, mut pose, mut steps, mut editor)) in players.iter_mut().enumerate() {
        let mut judge = Judge::new(&mut steps, lost, may_fly);
        editor.rest();
        // Taken out, because corrections go to the same client.
        let inbox = std::mem::take(&mut client.inbox);
        for msg in &inbox {
            if let ClientMsg::Move(input) = msg {
                let world = Voxels::new(&content.blocks, |pos| {
                    chunks.get(pos.column()).map(|column| column.get(pos))
                });
                let before = pose.position;
                if judge.takes(input, &mut pose, &world) {
                    editor.moved(before, &pose);
                    feet[i] = pose.position;
                }
            } else {
                edit::apply(msg, &mut editor, &pose, &feet, chunks, content);
            }
        }
        client.inbox = inbox;
        judge.finish(&mut client, &pose);
    }
}
