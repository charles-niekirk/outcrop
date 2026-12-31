//! What a player in a real world hears of what they do.

mod common;

use std::sync::Arc;

use common::{Screen, content, square, terrain};
use glam::DVec3;
use outcrop_audio::{Listener, Loop, SoundId, Speaker};
use outcrop_client::{Action, ActionState, Client, Soundscape, ViewDistance};
use outcrop_content::Material;
use outcrop_jobs::JobPool;
use outcrop_protocol::{ClientMsg, ClientTransport, PROTOCOL_VERSION, ServerMsg};
use outcrop_types::{BlockPos, GameMode, PlayerId, Result, WorldTime};

/// A server that says where the player is, and takes whatever is said after that.
struct Sink(Option<ServerMsg>);

impl ClientTransport for Sink {
    fn send(&mut self, _: ClientMsg) -> Result<()> {
        Ok(())
    }

    fn try_recv(&mut self) -> Result<Option<ServerMsg>> {
        Ok(self.0.take())
    }
}

#[derive(Default)]
struct Heard(Vec<(SoundId, Option<DVec3>)>);

impl Speaker for Heard {
    fn listen(&mut self, _: Listener) {}

    fn play_at(&mut self, id: SoundId, at: Option<DVec3>, _: f32) {
        self.0.push((id, at));
    }

    fn set_loop(&mut self, _: Loop, _: f32, _: Option<DVec3>) {}
}

#[test]
fn walking_digging_and_building_are_heard() {
    let content = content();
    let welcome = ServerMsg::Welcome {
        protocol: PROTOCOL_VERSION,
        player: PlayerId(1),
        position: DVec3::new(8.5, 130.0, 8.5),
        yaw: 0.0,
        pitch: -1.55,
        game_mode: GameMode::Creative,
        time: WorldTime(0),
    };
    let jobs = Arc::new(JobPool::new(1).unwrap());
    let transport = Box::new(Sink(Some(welcome)));
    let view = ViewDistance::new(2);
    let mut client = Client::join(transport, Arc::clone(&content), jobs, view).unwrap();
    let mut scape = Soundscape::new(Arc::clone(&content));
    client.receive(&mut Screen::default(), None).unwrap();
    let column = terrain(&content);
    square(2).for_each(|pos| client.world.load(column(pos)));
    client.player.set_flying(false);

    let mut heard = Heard::default();
    let mut frames = |client: &mut Client, actions: &ActionState, count, heard: &mut Heard| {
        let mut actions = actions.clone();
        for _ in 0..count {
            client.steer(&actions, 1.0 / 60.0);
            client.interact(&actions, 1.0 / 60.0).unwrap();
            scape.update(client, 1.0 / 60.0, heard);
            actions.end_frame();
        }
    };
    let still = ActionState::default();
    // The fall to the ground ends with a thump.
    frames(&mut client, &still, 300, &mut heard);
    assert!(client.player.on_ground());
    let material = |client: &Client, pos: BlockPos| {
        let state = client.world.block(pos).unwrap();
        content.blocks.props(state).material
    };
    let under = BlockPos::containing(client.player.position - DVec3::Y * 0.5);
    let ground = material(&client, under);
    assert_ne!(ground, Material::None);
    assert_eq!(
        heard.0.pop().map(|(id, _)| id),
        Some(SoundId::Place(ground))
    );

    let press = |action| {
        let mut actions = ActionState::default();
        actions.press(action);
        actions.release(action);
        actions
    };
    let target = client.target().expect("the ground at the feet").pos;
    let ground = material(&client, target);
    heard.0.clear();
    frames(&mut client, &press(Action::Break), 1, &mut heard);
    let middle = Some(target.min_corner() + DVec3::splat(0.5));
    assert_eq!(heard.0, [(SoundId::Break(ground), middle)]);

    // Another block in the hand clicks, and sounds of itself when it is put down.
    heard.0.clear();
    assert!(client.take("planks").unwrap());
    frames(&mut client, &still, 1, &mut heard);
    assert_eq!(heard.0, [(SoundId::Click, None)]);
    heard.0.clear();
    client.player.set_flying(true);
    client
        .player
        .teleport(client.player.position + DVec3::Y * 2.0);
    frames(&mut client, &still, 1, &mut heard);
    frames(&mut client, &press(Action::Place), 1, &mut heard);
    let placed = SoundId::Place(Material::Wood);
    assert!(
        matches!(heard.0[..], [(id, Some(_))] if id == placed),
        "{:?}",
        heard.0
    );

    // Walking on what is there.
    client.player.set_flying(false);
    frames(&mut client, &still, 120, &mut heard);
    heard.0.clear();
    let mut walking = ActionState::default();
    walking.press(Action::MoveForward);
    walking.press(Action::Jump);
    frames(&mut client, &walking, 240, &mut heard);
    let steps = |id: &SoundId| matches!(id, SoundId::Step(_) | SoundId::Place(_));
    let count = heard.0.iter().filter(|(id, _)| steps(id)).count();
    assert!(count >= 3, "{:?}", heard.0);
}
