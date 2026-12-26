//! What the server believes of the moves of a player, in both transports.

mod common;

use std::sync::Arc;

use common::{BOTH, TestClient, config, settle};
use glam::{DVec3, Vec3};
use outcrop_protocol::{ClientMsg, ColumnGenerator, MoveInput, ServerMsg, WorldMeta, WorldStore};
use outcrop_sim::{Sim, TransportKind};
use outcrop_types::{BlockPos, BlockState, ColumnPos, GameMode, Result, WorldTime};
use outcrop_world::{Column, ColumnStage};

/// The top of the floor.
const FLOOR: i32 = 64;

/// A flat floor, with a wall two blocks high from north to south at `x = 8` of every column.
struct Walled;

impl ColumnGenerator for Walled {
    fn generate(&self, pos: ColumnPos) -> Column {
        let mut column = Column::empty(pos);
        let stone = common::content().blocks.state("stone").unwrap();
        let origin = pos.section(0).origin();
        for z in origin.z..origin.z + 32 {
            for x in origin.x..origin.x + 32 {
                column.set(BlockPos::new(x, FLOOR - 1, z), stone);
            }
            for y in FLOOR..FLOOR + 2 {
                column.set(BlockPos::new(origin.x + 8, y, z), stone);
            }
        }
        column.stage = ColumnStage::Features;
        assert_ne!(stone, BlockState::AIR);
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(4, FLOOR, 4)
    }

    fn version(&self) -> u32 {
        1
    }
}

fn joined(transport: TransportKind) -> (Sim, TestClient) {
    let mut sim = Sim::new(config(Walled, transport)).unwrap();
    let mut client = TestClient::join(&mut sim, 2);
    settle(&mut sim, &mut client);
    client.other.clear();
    (sim, client)
}

fn walk(client: &mut TestClient, seq: u32, position: DVec3) {
    client.send(ClientMsg::Move(MoveInput {
        seq,
        position,
        velocity: Vec3::ZERO,
        yaw: 0.0,
        pitch: 0.0,
        on_ground: true,
        sneaking: false,
        flying: false,
    }));
}

/// Where the server says the player is, if it disagreed since last asked.
fn corrected(sim: &mut Sim, client: &mut TestClient) -> Option<(u32, DVec3)> {
    sim.tick();
    client.read();
    let found = client.other.iter().rev().find_map(|msg| match msg {
        ServerMsg::CorrectPosition { seq, position, .. } => Some((*seq, *position)),
        _ => None,
    });
    client.other.clear();
    found
}

/// Where the player starts.
fn start() -> DVec3 {
    DVec3::new(4.5, f64::from(FLOOR), 4.5)
}

#[test]
fn steps_are_believed_and_walls_are_not_walked_through() {
    for transport in BOTH {
        let (mut sim, mut client) = joined(transport);
        let mut at = start();
        let mut seq = 0;
        // Up to the wall, whose west face is at 8. The box reaches 0.3 further than the feet.
        while at.x + 0.25 <= 7.7 {
            at.x += 0.25;
            seq += 1;
            walk(&mut client, seq, at);
            assert_eq!(corrected(&mut sim, &mut client), None, "{at}");
        }
        for beyond in [7.8, 8.0, 9.3] {
            seq += 1;
            walk(&mut client, seq, DVec3::new(beyond, at.y, at.z));
            assert_eq!(
                corrected(&mut sim, &mut client),
                Some((seq, at)),
                "{beyond}"
            );
        }
        // Nor leapt over, nor gone down into the ground, nor far in one step.
        for far in [
            at + DVec3::new(0.2, 2.1, 0.0),
            at - DVec3::Y * 0.2,
            at - DVec3::X * 2.0,
        ] {
            seq += 1;
            walk(&mut client, seq, far);
            assert_eq!(corrected(&mut sim, &mut client), Some((seq, at)), "{far}");
        }
        // A creative player may fly there, and walk on from there.
        let over = DVec3::new(12.5, at.y, at.z);
        client.move_to(over);
        walk(&mut client, seq + 1, over + DVec3::X * 0.25);
        assert_eq!(corrected(&mut sim, &mut client), None);
    }
}

/// Sends `count` steps south at once, from where the server has the player, and says how many of
/// them it believed.
fn rush(sim: &mut Sim, client: &mut TestClient, at: &mut DVec3, seq: &mut u32, count: u32) -> u32 {
    const LONG: f64 = 0.2;
    let from = *at;
    for i in 1..=count {
        *seq += 1;
        walk(client, *seq, from + DVec3::Z * LONG * f64::from(i));
    }
    *at = match corrected(sim, client) {
        Some((_, position)) => position,
        None => from + DVec3::Z * LONG * f64::from(count),
    };
    ((at.z - from.z) / LONG).round() as u32
}

#[test]
fn steps_come_no_faster_than_the_clock_allows() {
    let (mut sim, mut client) = joined(TransportKind::Local);
    let (mut at, mut seq) = (start(), 0);
    // Two seconds of steps may come at once, after a stall.
    assert_eq!(rush(&mut sim, &mut client, &mut at, &mut seq, 40), 40);
    // But not for ever. Somebody who goes on to send three times as many as there is time for
    // gets no more than one and a quarter of them a tick.
    let mut believed = 0;
    for _ in 0..40 {
        believed += rush(&mut sim, &mut client, &mut at, &mut seq, 3);
    }
    assert!((40..=51).contains(&believed), "{believed}");
    // Time that the server lost is worth as much as time that it ticked, and no more.
    sim.lose_ticks(8);
    let believed = rush(&mut sim, &mut client, &mut at, &mut seq, 30);
    assert!((11..=13).contains(&believed), "{believed}");
}

/// A world that was made before, as far as the server can tell.
struct Stored(WorldMeta);

impl WorldStore for Stored {
    fn load_meta(&mut self) -> Result<Option<WorldMeta>> {
        Ok(Some(self.0.clone()))
    }

    fn save_meta(&mut self, _: &WorldMeta) -> Result<()> {
        Ok(())
    }

    fn load_column(&mut self, _: ColumnPos) -> Result<Option<Column>> {
        Ok(None)
    }

    fn save_columns(&mut self, _: &[Arc<Column>]) -> Result<()> {
        Ok(())
    }
}

#[test]
fn a_flight_is_not_believed_where_flying_is_not_allowed() {
    for transport in BOTH {
        let mut config = config(Walled, transport);
        config.store = Some(Box::new(Stored(WorldMeta {
            name: "Home".into(),
            seed: 1,
            time: WorldTime(0),
            spawn: start(),
            game_mode: GameMode::Survival,
            generator_version: 1,
        })));
        let mut sim = Sim::new(config).unwrap();
        let mut client = TestClient::join(&mut sim, 2);
        settle(&mut sim, &mut client);
        client.other.clear();

        let seq = client.move_to(start() + DVec3::Y * 5.0);
        assert_eq!(corrected(&mut sim, &mut client), Some((seq, start())));
        walk(&mut client, seq + 1, start() + DVec3::X * 0.2);
        assert_eq!(corrected(&mut sim, &mut client), None);
    }
}
