//! Which edits the server believes, and what it says about them, in both transports.

mod common;

use std::sync::Arc;

use common::{BOTH, TestClient, config, content, settle};
use glam::DVec3;
use outcrop_protocol::{ClientMsg, ColumnGenerator, ServerMsg};
use outcrop_sim::{Sim, TransportKind};
use outcrop_types::{BlockPos, BlockState, ColumnPos, Direction, MAX_Y, MIN_Y};
use outcrop_world::{Column, ColumnStage};

/// The highest block of the ground.
const TOP: i32 = 63;

/// Bedrock at the bottom of the world, and three layers of stone with a pond of water in them.
struct Ground;

fn state(name: &str) -> BlockState {
    content().blocks.state(name).unwrap()
}

const POND: BlockPos = BlockPos::new(6, TOP, 4);

impl ColumnGenerator for Ground {
    fn generate(&self, pos: ColumnPos) -> Column {
        let (stone, bedrock) = (state("stone"), state("bedrock"));
        let mut column = Column::empty(pos);
        let origin = pos.section(0).origin();
        for z in origin.z..origin.z + 32 {
            for x in origin.x..origin.x + 32 {
                column.set(BlockPos::new(x, MIN_Y, z), bedrock);
                for y in TOP - 2..=TOP {
                    column.set(BlockPos::new(x, y, z), stone);
                }
            }
        }
        if POND.column() == pos {
            column.set(POND, state("water"));
        }
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(4, TOP + 1, 4)
    }

    fn version(&self) -> u32 {
        1
    }
}

/// A player who stands where they start, and has seen everything.
fn joined(transport: TransportKind) -> (Sim, TestClient) {
    let mut sim = Sim::new(config(Ground, transport)).unwrap();
    let mut client = TestClient::join(&mut sim, 2);
    settle(&mut sim, &mut client);
    client.move_to(DVec3::new(4.5, 64.0, 4.5));
    sim.tick();
    client.read();
    client.other.clear();
    (sim, client)
}

fn dig(seq: u32, pos: BlockPos) -> ClientMsg {
    ClientMsg::BreakBlock { seq, pos }
}

fn put(seq: u32, against: BlockPos, face: Direction, state: BlockState) -> ClientMsg {
    ClientMsg::PlaceBlock {
        seq,
        against,
        face,
        state,
    }
}

/// Takes the messages of a client into its columns, and returns the answers to its edits.
fn answers(client: &mut TestClient) -> Vec<(u32, bool)> {
    client.read();
    take_in(client)
}

/// The same with the messages that were read before.
fn take_in(client: &mut TestClient) -> Vec<(u32, bool)> {
    let mut answers = Vec::new();
    for msg in client.other.drain(..) {
        match msg {
            ServerMsg::BlocksChanged { section, blocks } => {
                let column = client.columns.get_mut(&section.column());
                let column = Arc::make_mut(column.expect("only what the client has"));
                for (local, state) in blocks {
                    column.set(section.block(local), state);
                }
            }
            ServerMsg::LightChanged { section, light } => {
                let column = client.columns.get_mut(&section.column()).unwrap();
                Arc::make_mut(column).light[section.index_in_column().unwrap()] = light;
            }
            ServerMsg::EditResult { seq, accepted } => answers.push((seq, accepted)),
            _ => {}
        }
    }
    answers
}

fn seen(client: &TestClient, pos: BlockPos) -> BlockState {
    client.columns[&pos.column()].get(pos)
}

/// One edit in a tick of its own. Returns whether it was accepted.
fn ask(sim: &mut Sim, client: &mut TestClient, msg: ClientMsg) -> bool {
    client.send(msg);
    sim.tick();
    let answers = answers(client);
    assert_eq!(answers.len(), 1, "every edit has one answer");
    answers[0].1
}

#[test]
fn only_what_is_possible_is_done() {
    for transport in BOTH {
        let (mut sim, mut client) = joined(transport);
        let (stone, planks) = (state("stone"), state("planks"));
        let floor = BlockPos::new(3, TOP, 3);
        let up = Direction::Up;
        let last = BlockState(content().blocks.len() as u16 - 1);
        let refused = [
            // Out of reach, and at places that no arithmetic must fail on.
            dig(1, BlockPos::new(14, TOP, 4)),
            put(1, BlockPos::new(14, TOP, 4), up, stone),
            dig(1, BlockPos::new(i32::MAX, i32::MIN, i32::MAX)),
            put(1, BlockPos::new(i32::MAX, i32::MAX, i32::MIN), up, stone),
            dig(1, BlockPos::new(5000, TOP, 5000)),
            // Nothing to break, or to place against.
            dig(1, floor.step(up)),
            dig(1, POND),
            put(1, POND, up, stone),
            put(1, floor.step(up), up, stone),
            // Something is there already.
            put(1, floor, Direction::Down, stone),
            put(1, floor, Direction::East, stone),
            // What no item places, or is no block at all.
            put(1, floor, up, BlockState::AIR),
            put(1, floor, up, state("unknown")),
            put(1, floor, up, BlockState(last.0 + 1)),
            put(1, floor, up, BlockState(u16::MAX)),
            // Into the player.
            put(1, BlockPos::new(4, TOP, 4), up, stone),
        ];
        for msg in refused {
            // The rate at which edits are taken is another test.
            sim.tick();
            assert!(!ask(&mut sim, &mut client, msg.clone()), "{msg:?}");
        }
        assert!(ask(&mut sim, &mut client, dig(2, floor)));
        assert_eq!(seen(&client, floor), BlockState::AIR);
        let north = floor.step(Direction::North);
        let back = put(3, north, Direction::South, planks);
        assert!(ask(&mut sim, &mut client, back));
        assert_eq!(seen(&client, floor), planks);
        // Into the water, which gives way.
        let bank = POND.step(Direction::West);
        let bridge = put(4, bank, Direction::East, planks);
        assert!(ask(&mut sim, &mut client, bridge));
        assert_eq!(seen(&client, POND), planks);
    }
}

#[test]
fn the_ends_of_the_world_hold() {
    for transport in BOTH {
        let (mut sim, mut client) = joined(transport);
        let bottom = BlockPos::new(4, MIN_Y, 4);
        client.move_to(DVec3::new(6.5, f64::from(MIN_Y) + 1.0, 6.5));
        assert!(!ask(&mut sim, &mut client, dig(1, bottom)), "bedrock");
        let stone = state("stone");
        let below = put(2, bottom, Direction::Down, stone);
        assert!(!ask(&mut sim, &mut client, below));

        // A tower up to the last block, with the builder next to it.
        client.move_to(DVec3::new(6.5, 64.0, 6.5));
        for y in TOP..MAX_Y {
            client.move_to(DVec3::new(6.5, f64::from(y), 6.5));
            let msg = put(3, BlockPos::new(4, y, 4), Direction::Up, stone);
            assert_eq!(ask(&mut sim, &mut client, msg), y < MAX_Y - 1, "on {y}");
        }
    }
}

#[test]
fn nobody_is_built_in_by_somebody_else() {
    for transport in BOTH {
        let (mut sim, mut client) = joined(transport);
        let mut other = TestClient::join(&mut sim, 2);
        settle(&mut sim, &mut other);
        other.move_to(DVec3::new(2.5, 64.0, 2.5));
        sim.tick();
        answers(&mut client);
        let under = BlockPos::new(2, TOP, 2);
        let into = |seq| put(seq, under, Direction::Up, state("stone"));
        assert!(!ask(&mut sim, &mut client, into(1)));
        // They are told all the same what is there, since they may have shown something else.
        assert_eq!(seen(&client, under.step(Direction::Up)), BlockState::AIR);
        other.move_to(DVec3::new(2.5, 64.0, 7.5));
        // Within a tick, players come one after the other.
        sim.tick();
        assert!(ask(&mut sim, &mut client, into(2)));
        // Both see it.
        answers(&mut other);
        for client in [&client, &other] {
            assert_eq!(seen(client, under.step(Direction::Up)), state("stone"));
        }
    }
}

/// All moves of a tick are taken in before its edits, and may lead far away.
#[test]
fn the_last_edit_before_a_long_way_counts() {
    for transport in BOTH {
        let (mut sim, mut client) = joined(transport);
        client.send(dig(1, BlockPos::new(3, TOP, 3)));
        client.move_to_column(ColumnPos::new(500, 500));
        sim.tick();
        assert_eq!(answers(&mut client), [(1, true)]);
        settle(&mut sim, &mut client);
    }
}

/// An answer means that the client may believe what it was told, so it comes after the blocks.
/// Their light comes after that.
#[test]
fn blocks_come_before_the_answer_and_light_after_it() {
    for transport in BOTH {
        let (mut sim, mut client) = joined(transport);
        let pos = BlockPos::new(3, TOP, 3);
        // One is accepted and one refused.
        client.send(dig(1, pos));
        client.send(dig(2, pos));
        client.send(dig(3, pos.step(Direction::Down)));
        client.send(dig(4, pos.step(Direction::Down).step(Direction::Down)));
        sim.tick();
        client.read();
        let mut kinds: Vec<_> = (client.other.iter())
            .filter_map(|msg| match msg {
                ServerMsg::BlocksChanged { blocks, .. } => {
                    assert!(blocks.iter().all(|(_, state)| state.is_air()));
                    Some("blocks")
                }
                ServerMsg::EditResult { seq, accepted } => {
                    assert_eq!(*accepted, *seq != 2);
                    Some("answer")
                }
                ServerMsg::LightChanged { .. } => Some("light"),
                _ => None,
            })
            .collect();
        assert_eq!(kinds.iter().filter(|kind| **kind == "answer").count(), 4);
        kinds.dedup();
        assert_eq!(kinds, ["blocks", "answer", "light"]);
    }
}

#[test]
fn nobody_edits_faster_than_anyone_could_click() {
    for transport in BOTH {
        let (mut sim, mut client) = joined(transport);
        for _ in 0..50 {
            sim.tick();
        }
        // A layer in reach, all at once: some of it is refused, and every edit has its answer.
        let blocks: Vec<_> = (1..8)
            .flat_map(|x| (1..8).map(move |z| BlockPos::new(x, TOP, z)))
            .filter(|pos| *pos != POND)
            .collect();
        for (seq, pos) in (1..).zip(&blocks) {
            client.send(dig(seq, *pos));
        }
        sim.tick();
        let answers = answers(&mut client);
        assert_eq!(answers.len(), blocks.len());
        for (i, ((seq, accepted), pos)) in answers.iter().zip(&blocks).enumerate() {
            assert_eq!((*seq, *accepted), (i as u32 + 1, i < 40));
            assert_eq!(seen(&client, *pos).is_air(), *accepted);
        }
        // Slowly it goes on.
        for (seq, pos) in (100..).zip(&blocks[40..]) {
            assert!(ask(&mut sim, &mut client, dig(seq, *pos)));
        }
    }
}

/// More changes than the channel holds, for somebody who does not read them. When they do, all
/// is as it should be, with every answer after the blocks it is about.
#[test]
fn a_client_that_does_not_read_gets_the_latest_blocks_in_the_end() {
    for transport in BOTH {
        let (mut sim, mut client) = joined(transport);
        let mut builder = TestClient::join(&mut sim, 2);
        settle(&mut sim, &mut builder);
        builder.move_to(DVec3::new(6.5, 64.0, 6.5));
        let pos = BlockPos::new(5, TOP, 5);
        let north = pos.step(Direction::North);
        for i in 0..1400 {
            builder.send(match i % 2 {
                0 => dig(i, pos),
                _ => put(i, north, Direction::South, state("planks")),
            });
            // The sleeper goes on clicking for a while.
            if i < 300 {
                client.send(match i % 2 {
                    0 => dig(i, BlockPos::new(2, TOP, 2)),
                    _ => put(
                        i,
                        BlockPos::new(2, TOP, 1),
                        Direction::South,
                        state("glass"),
                    ),
                });
            }
            sim.tick();
            let answers = answers(&mut builder);
            assert_eq!(answers, [(i, true)]);
        }
        builder.send(dig(2000, pos));
        // A column that is sent again as a whole takes the place of the old one.
        let mut last = None;
        for _ in 0..200 {
            sim.tick();
            answers(&mut builder);
            while let Some(msg) = client.transport.try_recv().unwrap() {
                match msg {
                    ServerMsg::ColumnLoaded(column) => {
                        client.columns.insert(column.pos, column);
                    }
                    ServerMsg::EditResult { seq, .. } => last = Some(seq),
                    msg => client.other.push(msg),
                }
                take_in(&mut client);
            }
        }
        assert_eq!(last, Some(299), "the last answer settles all");
        for (pos, theirs) in &builder.columns {
            let ours = &client.columns[pos];
            assert!(ours.sections == theirs.sections, "blocks at {pos:?}");
            assert!(ours.light == theirs.light, "light at {pos:?}");
        }
        assert!(seen(&client, pos).is_air());
        assert_eq!(seen(&client, BlockPos::new(2, TOP, 2)), state("glass"));
    }
}
