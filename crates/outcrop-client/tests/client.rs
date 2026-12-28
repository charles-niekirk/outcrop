//! A client with a real server, in both transports.

mod common;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use common::{Screen, content, expected, solid};
use glam::{DVec3, Vec3};
use outcrop_client::{Action, ActionState, Client, ViewDistance};
use outcrop_jobs::JobPool;
use outcrop_protocol::{
    ClientMsg, ClientTransport, FallingBlock, MoveInput, PROTOCOL_VERSION, ServerMsg,
};
use outcrop_render::Camera;
use outcrop_sim::{ServerConfig, Sim, TransportKind};
use outcrop_types::{
    BlockPos, BlockState, ColumnPos, Error, GameMode, PlayerId, Result, SECTIONS_PER_COLUMN,
    TICK_SECONDS, WorldTime,
};
use outcrop_world::Column;
use outcrop_worldgen::TerrainGenerator;

const BOTH: [TransportKind; 2] = [TransportKind::Local, TransportKind::Serialized];

fn camera(client: &Client) -> Camera {
    common::camera(client.player.eye())
}

/// Ticks and frames until the view is full.
fn load(sim: &mut Sim, client: &mut Client, screen: &mut Screen) {
    let started = Instant::now();
    loop {
        client.send_move().unwrap();
        sim.tick();
        client.receive(screen, None).unwrap();
        client.mesh(&camera(client), screen);
        if client.is_loaded() {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(60), "stuck");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn the_view_fills_up_and_follows_the_player() {
    let content = content();
    let view = ViewDistance::new(3);
    for transport in BOTH {
        let jobs = Arc::new(JobPool::new(4).unwrap());
        let generator = TerrainGenerator::new(1, Arc::clone(&content)).unwrap();
        let config = ServerConfig {
            transport,
            ..ServerConfig::new(
                1,
                Arc::clone(&content),
                Arc::new(generator),
                Arc::clone(&jobs),
            )
        };
        let mut sim = Sim::new(config).unwrap();
        let mut screen = Screen::default();
        let connection = sim.connect();
        let mut client =
            Client::join(connection, Arc::clone(&content), Arc::clone(&jobs), view).unwrap();
        assert!(!client.has_joined() && !client.is_loaded());
        load(&mut sim, &mut client, &mut screen);
        let start = client.player.position;

        // Far enough that nothing of the first view is left, and then back.
        let places = [start + DVec3::new(1000.0, 60.0, -700.0), start];
        for place in [start].into_iter().chain(places) {
            client.player.teleport(place);
            load(&mut sim, &mut client, &mut screen);
            let center = BlockPos::containing(place).column();
            let radius = i64::from(view.columns());
            for pos in view.sent(center) {
                if pos.distance_squared(center) > radius * radius {
                    continue;
                }
                for section in (0..SECTIONS_PER_COLUMN).map(|i| pos.section(i)) {
                    let mesh = expected(&client.world, &content, section);
                    let shown = screen.meshes.get(&section);
                    assert!(shown == (!mesh.is_empty()).then_some(&mesh), "{section:?}");
                }
            }
            // The fog has something to hide behind. In the middle of nowhere in particular, the
            // player may be nearer to the edge than from the middle of a column.
            assert!(client.edge() >= f64::from(view.edge()), "{}", client.edge());
            let far = i64::from(view.requested()) + 3;
            for pos in screen.meshes.keys() {
                assert!(
                    pos.column().distance_squared(center) <= far * far,
                    "{pos:?}"
                );
            }
        }
        assert_eq!(client.corrections(), 0);

        // The server does not believe this.
        client.player.teleport(DVec3::splat(1.0e12));
        client.send_move().unwrap();
        sim.tick();
        client.receive(&mut screen, None).unwrap();
        assert_eq!(client.corrections(), 1);
        assert_eq!(client.player.position, start);

        client.leave();
        sim.tick();
        assert_eq!(sim.players(), 0);
    }
}

/// A server made of two channels.
struct Script {
    to_server: Sender<ClientMsg>,
    from_server: Receiver<ServerMsg>,
    /// How many more messages it takes.
    room: usize,
}

impl ClientTransport for Script {
    fn send(&mut self, msg: ClientMsg) -> Result<()> {
        self.room = self.room.checked_sub(1).ok_or(Error::Full)?;
        self.to_server.send(msg).map_err(|_| Error::Disconnected)
    }

    fn try_recv(&mut self) -> Result<Option<ServerMsg>> {
        use std::sync::mpsc::TryRecvError;
        match self.from_server.try_recv() {
            Ok(msg) => Ok(Some(msg)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Error::Disconnected),
        }
    }
}

fn scripted(room: usize) -> (Client, Receiver<ClientMsg>, Sender<ServerMsg>) {
    let (to_server, sent) = channel();
    let (server, from_server) = channel();
    let transport = Box::new(Script {
        to_server,
        from_server,
        room,
    });
    let jobs = Arc::new(JobPool::new(1).unwrap());
    let client = Client::join(transport, content(), jobs, ViewDistance::new(4)).unwrap();
    (client, sent, server)
}

fn welcome(position: DVec3) -> ServerMsg {
    ServerMsg::Welcome {
        protocol: PROTOCOL_VERSION,
        player: PlayerId(1),
        position,
        yaw: 1.0,
        pitch: 0.5,
        time: WorldTime(0),
        game_mode: GameMode::Creative,
    }
}

#[test]
fn moves_wait_for_the_welcome_and_are_not_repeated() {
    let (mut client, sent, server) = scripted(3);
    let mut screen = Screen::default();
    let hello = sent.try_recv().unwrap();
    assert!(matches!(
        hello,
        ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            view_distance: 6,
            ..
        }
    ));
    let mut forward = ActionState::default();
    forward.press(Action::MoveForward);
    client.steer(&forward, 0.1);
    client.send_move().unwrap();
    assert!(
        sent.try_recv().is_err(),
        "nobody knows yet where the player is"
    );

    server.send(welcome(DVec3::new(1.0, 2.0, 3.0))).unwrap();
    client.receive(&mut screen, None).unwrap();
    client.send_move().unwrap();
    client.send_move().unwrap();
    let Ok(ClientMsg::Move(first)) = sent.try_recv() else {
        panic!("no move");
    };
    assert_eq!(
        (first.position, first.yaw),
        (DVec3::new(1.0, 2.0, 3.0), 1.0)
    );
    assert!(first.flying);
    assert!(sent.try_recv().is_err(), "nothing has changed");

    client.steer(&forward, 0.1);
    client.send_move().unwrap();
    let Ok(ClientMsg::Move(second)) = sent.try_recv() else {
        panic!("no move");
    };
    assert_eq!(second.seq, first.seq + 1);
    assert_ne!(second.velocity, Vec3::ZERO);

    // The server is busy now, which is no reason to stop.
    client.steer(&forward, 0.1);
    client.send_move().unwrap();
    assert!(sent.try_recv().is_err());
}

/// Sends what there is, and returns it.
fn moves(client: &mut Client, sent: &Receiver<ClientMsg>) -> Vec<MoveInput> {
    client.send_move().unwrap();
    let moved = |msg| match msg {
        ClientMsg::Move(input) => Some(input),
        _ => None,
    };
    sent.try_iter().filter_map(moved).collect()
}

#[test]
fn the_server_decides_about_flying_and_may_put_a_flight_elsewhere() {
    let mut screen = Screen::default();
    let (mut client, sent, server) = scripted(100);
    server.send(welcome(DVec3::new(1.0, 2.0, 3.0))).unwrap();
    client.receive(&mut screen, None).unwrap();
    let first = moves(&mut client, &sent)[0];

    let position = DVec3::new(5.0, 6.0, 7.0);
    let correction = ServerMsg::CorrectPosition {
        seq: first.seq,
        position,
        velocity: Vec3::ZERO,
    };
    server.send(correction).unwrap();
    client.receive(&mut screen, None).unwrap();
    assert_eq!(client.corrections(), 1);
    assert!(client.player.is_flying());
    let told = moves(&mut client, &sent);
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].position, told[0].seq), (position, first.seq + 1));

    server
        .send(ServerMsg::GameModeChanged(GameMode::Survival))
        .unwrap();
    client.receive(&mut screen, None).unwrap();
    assert!(!client.player.is_flying());
    let mut toggle = ActionState::default();
    toggle.press(Action::ToggleFlying);
    client.steer(&toggle, TICK_SECONDS);
    assert!(!client.player.is_flying());
    assert!(moves(&mut client, &sent).iter().all(|m| !m.flying));

    server
        .send(ServerMsg::GameModeChanged(GameMode::Creative))
        .unwrap();
    client.receive(&mut screen, None).unwrap();
    client.steer(&toggle, TICK_SECONDS);
    assert!(client.player.is_flying());
}

#[test]
fn a_world_without_flying_is_joined_on_foot() {
    let mut screen = Screen::default();
    let (mut client, sent, server) = scripted(100);
    let mut survival = welcome(DVec3::new(1.0, 2.0, 3.0));
    if let ServerMsg::Welcome { game_mode, .. } = &mut survival {
        *game_mode = GameMode::Survival;
    }
    server.send(survival).unwrap();
    client.receive(&mut screen, None).unwrap();
    assert!(!client.player.is_flying());
    client.steer(&ActionState::default(), TICK_SECONDS);
    let told = moves(&mut client, &sent);
    assert!(!told.is_empty() && told.iter().all(|m| !m.flying));
}

#[test]
fn who_was_flying_takes_off_again() {
    let mut screen = Screen::default();
    let (mut client, sent, server) = scripted(100);
    // As the window starts it.
    client.player.set_flying(false);
    let position = DVec3::new(1.0, 200.0, 3.0);
    server.send(welcome(position)).unwrap();
    server.send(ServerMsg::SetFlying(true)).unwrap();
    client.receive(&mut screen, None).unwrap();
    assert!(client.player.is_flying());
    client.steer(&ActionState::default(), TICK_SECONDS);
    let told = moves(&mut client, &sent);
    assert!(
        told.iter().all(|m| m.flying && m.position == position),
        "{told:?}"
    );
}

#[test]
fn a_position_that_is_no_number_ends_the_connection() {
    let correction = |position, velocity| ServerMsg::CorrectPosition {
        seq: 1,
        position,
        velocity,
    };
    let falling = |position, moved| {
        let state = BlockState::AIR;
        ServerMsg::FallingBlocks(Arc::new(vec![FallingBlock {
            state,
            position,
            moved,
        }]))
    };
    let mut askew = welcome(DVec3::ZERO);
    if let ServerMsg::Welcome { yaw, .. } = &mut askew {
        *yaw = f32::NAN;
    }
    for (joined, msg) in [
        (false, welcome(DVec3::new(f64::NAN, 0.0, 0.0))),
        (false, askew),
        (true, correction(DVec3::splat(f64::INFINITY), Vec3::ZERO)),
        (true, correction(DVec3::ZERO, Vec3::new(0.0, f32::NAN, 0.0))),
        (true, falling(DVec3::new(0.0, f64::NAN, 0.0), Vec3::ZERO)),
        (true, falling(DVec3::ZERO, Vec3::splat(f32::INFINITY))),
    ] {
        let mut screen = Screen::default();
        let (mut client, sent, server) = scripted(100);
        if joined {
            server.send(welcome(DVec3::ZERO)).unwrap();
            client.receive(&mut screen, None).unwrap();
        }
        server.send(msg).unwrap();
        assert!(matches!(
            client.receive(&mut screen, None),
            Err(Error::Decode(_))
        ));
        assert!(moves(&mut client, &sent).len() <= 1);
    }
}

#[test]
fn messages_beyond_the_budget_wait_for_the_next_frame() {
    let (mut client, _sent, server) = scripted(9);
    let mut screen = Screen::default();
    for x in 0..5 {
        let column = Arc::new(Column::empty(ColumnPos::new(x, 0)));
        server.send(ServerMsg::ColumnLoaded(column)).unwrap();
    }
    client.receive(&mut screen, Some(Duration::ZERO)).unwrap();
    // One goes always, or a slow machine would never get anywhere.
    assert_eq!(client.world.stats().columns, 1);
    client.receive(&mut screen, None).unwrap();
    assert_eq!(client.world.stats().columns, 5);
}

#[test]
fn the_end_of_the_connection_is_an_error() {
    let mut screen = Screen::default();
    let (mut client, sent, server) = scripted(9);
    let reason = "the server stopped".to_owned();
    server.send(welcome(DVec3::ZERO)).unwrap();
    client.receive(&mut screen, None).unwrap();
    server.send(ServerMsg::Disconnect { reason }).unwrap();
    drop((server, sent));
    client.send_move().unwrap();
    assert_eq!(client.farewell(), None, "not read yet");
    assert!(client.receive(&mut screen, None).is_err());
    assert_eq!(client.farewell(), Some("the server stopped"));

    let (mut client, _sent, server) = scripted(9);
    drop(server);
    assert!(client.receive(&mut screen, None).is_err());
}

#[test]
fn edits_from_the_server_reach_the_world() {
    let (mut client, _sent, server) = scripted(9);
    let mut screen = Screen::default();
    let content = content();
    let place = BlockPos::new(7, 70, 9);
    let column = Arc::new(Column::empty(place.column()));
    server
        .send(ServerMsg::ColumnLoaded(Arc::clone(&column)))
        .unwrap();
    let blocks = vec![(place.local(), solid(&content))];
    let section = place.section();
    server
        .send(ServerMsg::BlocksChanged { section, blocks })
        .unwrap();
    client.receive(&mut screen, None).unwrap();
    assert_eq!(client.world.block(place), Some(solid(&content)));
    // The server's own copy is not touched.
    assert!(column.get(place).is_air());
    server
        .send(ServerMsg::ColumnUnloaded(place.column()))
        .unwrap();
    client.receive(&mut screen, None).unwrap();
    assert_eq!(client.world.block(place), None);
}
