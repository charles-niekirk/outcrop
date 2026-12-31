//! What players do in a tick: they move, break and place blocks, and put items about.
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
use crate::edit::{self, Builder, Editor};
use crate::inventory::{Carrier, Containers, Hands, Viewing};
use crate::mining::Elapsed;
use crate::persistence::WorldInfo;
use crate::player_move::{Blocks, Judge, Lost, Steps};
use crate::session::{Client, Pose};
use crate::survival::{self, Needs};

/// Everything about a player that their messages can change.
type Doer = (
    &'static mut Client,
    &'static mut Pose,
    &'static mut Steps,
    &'static mut Editor,
    &'static mut Carrier,
    &'static mut Viewing,
    &'static mut Needs,
);

/// Goes through the inboxes, one player after the other.
pub(crate) fn apply(
    mut players: Query<Doer>,
    mut chunks: ResMut<Chunks>,
    mut containers: ResMut<Containers>,
    content: Res<Blocks>,
    info: Res<WorldInfo>,
    (mut lost, mut elapsed): (ResMut<Lost>, ResMut<Elapsed>),
    // Where everyone stands, in the order of the players. Reused.
    mut feet: Local<Vec<DVec3>>,
) {
    let content = &*content.0;
    let chunks = &mut *chunks;
    let creative = info.0.game_mode == GameMode::Creative;
    let lost = std::mem::take(&mut lost.0);
    let passed = elapsed.take(lost);
    feet.clear();
    feet.extend(players.iter().map(|(_, pose, ..)| pose.position));
    for (i, player) in players.iter_mut().enumerate() {
        let (mut client, mut pose, mut steps, mut editor, mut carrier, mut viewing, mut needs) =
            player;
        let mut judge = Judge::new(&mut steps, lost, creative);
        editor.rest();
        (editor.dig).advance(passed, &carrier.inventory, &pose, chunks, content);
        carrier.rest();
        needs.digest(passed.0 + passed.1, content.food.hunger());
        // Taken out, because corrections go to the same client.
        let inbox = std::mem::take(&mut client.inbox);
        for msg in &inbox {
            match msg {
                ClientMsg::Move(input) => {
                    let world = Voxels::new(&content.blocks, |pos| {
                        chunks.get(pos.column()).map(|column| column.get(pos))
                    });
                    let before = pose.position;
                    if judge.takes(input, &mut pose, &world) {
                        editor.moved(before, &pose);
                        feet[i] = pose.position;
                    }
                }
                ClientMsg::BreakBlock { .. } | ClientMsg::PlaceBlock { .. } | ClientMsg::Dig(_) => {
                    let mut builder = Builder {
                        editor: &mut editor,
                        carrier: &mut carrier,
                        pose: &pose,
                        needs: &mut needs,
                        creative,
                    };
                    edit::apply(msg, &mut builder, &feet, chunks, content);
                }
                ClientMsg::Eat { seq } => {
                    survival::eat(*seq, &mut carrier, &mut needs, creative, content);
                }
                msg => {
                    let mut hands = Hands {
                        carrier: &mut carrier,
                        viewing: &mut viewing,
                        pose: &pose,
                        creative,
                    };
                    hands.apply(msg, &mut containers, chunks, &content.items);
                }
            }
        }
        client.inbox = inbox;
        editor.settle(&pose);
        judge.finish(&mut client, &pose);
    }
}
