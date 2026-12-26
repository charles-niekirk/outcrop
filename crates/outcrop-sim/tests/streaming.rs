//! Clients get the columns around them, in both transports. Ticks are driven by hand.

mod common;

use std::sync::Arc;

use common::{
    BOTH, Markers, TestClient, circle, config, lit, settle, sim, sorted, with_neighbours,
};
use glam::DVec3;
use outcrop_protocol::{ClientMsg, ColumnGenerator, PROTOCOL_VERSION, ServerMsg};
use outcrop_sim::{COLUMNS_PER_TICK, MAX_VIEW_DISTANCE, Sim, TransportKind, UNLOAD_MARGIN};
use outcrop_types::{BlockPos, ColumnPos, GameMode, PlayerId};
use outcrop_world::Column;

/// Where [`Markers`] lets players start.
const START: ColumnPos = ColumnPos::new(-2, 0);

#[test]
fn a_client_gets_the_columns_around_it_and_new_ones_when_it_moves() {
    for transport in BOTH {
        let mut sim = sim(transport);
        let mut client = TestClient::join(&mut sim, 6);
        settle(&mut sim, &mut client);
        let ServerMsg::Welcome {
            protocol,
            player,
            position,
            game_mode,
            ..
        } = client.other[0]
        else {
            panic!("no welcome");
        };
        assert_eq!((protocol, player), (PROTOCOL_VERSION, PlayerId(1)));
        assert_eq!(position, DVec3::new(-39.5, 70.0, 8.5));
        assert_eq!(game_mode, GameMode::Creative);

        assert_eq!(sorted(client.columns.keys().copied()), circle(START, 6));
        assert!(client.unloaded.is_empty());
        for (&pos, column) in &client.columns {
            assert_eq!(**column, lit(&Markers, pos));
        }

        // Far enough to lose some columns, near enough to keep others.
        let there = START.offset(5, -3);
        client.loaded.clear();
        client.move_to_column(there);
        settle(&mut sim, &mut client);
        let kept = circle(there, 6 + UNLOAD_MARGIN);
        let (stay, go): (Vec<_>, Vec<_>) = circle(START, 6)
            .into_iter()
            .partition(|pos| kept.contains(pos));
        assert!(!stay.is_empty() && !go.is_empty());
        assert_eq!(sorted(client.unloaded.iter().copied()), go);
        let mut new = circle(there, 6);
        new.retain(|pos| !stay.contains(pos));
        assert_eq!(sorted(client.loaded.iter().copied()), new);
        // The server keeps no more than the client, and their neighbours.
        let all = with_neighbours(circle(START, 6).into_iter().chain(circle(there, 6)));
        let mut near = with_neighbours(kept);
        near.retain(|pos| all.contains(pos));
        assert_eq!(sim.columns(), (near.len(), 0));

        // Nothing is left of the first place after a long jump.
        let far = ColumnPos::new(-5000, 7000);
        client.move_to_column(far);
        settle(&mut sim, &mut client);
        assert_eq!(sorted(client.columns.keys().copied()), circle(far, 6));
        assert_eq!(sim.columns(), (with_neighbours(circle(far, 6)).len(), 0));
    }
}

#[test]
fn walking_to_and_fro_across_a_border_loads_nothing_twice() {
    let mut sim = sim(TransportKind::Local);
    let mut client = TestClient::join(&mut sim, 4);
    settle(&mut sim, &mut client);
    for _ in 0..3 {
        for step in [1, 0] {
            client.move_to_column(START.offset(step, 0));
            settle(&mut sim, &mut client);
        }
    }
    // The first circle, and once the edge that the step to the side brought into range.
    let mut seen = circle(START, 4);
    seen.extend(circle(START.offset(1, 0), 4));
    let mut seen = sorted(seen);
    seen.dedup();
    assert_eq!(sorted(client.loaded.iter().copied()), seen);
    assert!(client.unloaded.is_empty());
}

#[test]
fn columns_come_nearest_first_and_a_few_per_tick() {
    for transport in BOTH {
        let mut sim = sim(transport);
        let mut first = TestClient::join(&mut sim, 8);
        settle(&mut sim, &mut first);
        // All columns are ready for the second client, so only the limit holds them back.
        let mut second = TestClient::join(&mut sim, 8);
        for tick in 1..=3 {
            sim.tick();
            second.read();
            assert_eq!(second.loaded.len(), tick * COLUMNS_PER_TICK);
        }
        settle(&mut sim, &mut second);
        let distance = |pos: &ColumnPos| pos.distance_squared(START);
        assert!(second.loaded.is_sorted_by_key(distance));
        assert_eq!(second.loaded.len(), circle(START, 8).len());

        // Both see the same column, and in process it is the same memory.
        let shared = Arc::ptr_eq(&first.columns[&START], &second.columns[&START]);
        assert_eq!(shared, transport == TransportKind::Local);
        // One player leaving takes nothing from the other.
        drop(first);
        settle(&mut sim, &mut second);
        assert!(second.unloaded.is_empty());
        let needed = with_neighbours(second.columns.keys().copied());
        assert_eq!(sim.columns().0, needed.len());
    }
}

#[test]
fn the_view_distance_can_change_and_has_a_limit() {
    let mut sim = sim(TransportKind::Local);
    let mut client = TestClient::join(&mut sim, 3);
    settle(&mut sim, &mut client);
    for (wish, radius) in [(7, 7), (2, 2), (255, i32::from(MAX_VIEW_DISTANCE))] {
        let before = client.columns.len();
        client.send(ClientMsg::SetViewDistance(wish));
        settle(&mut sim, &mut client);
        if radius == 2 {
            // Within the margin, columns stay.
            let kept = circle(START, 2 + UNLOAD_MARGIN);
            assert_eq!(sorted(client.columns.keys().copied()), kept);
            assert!(kept.len() < before);
        } else {
            let all = circle(START, radius);
            assert_eq!(sorted(client.columns.keys().copied()), all);
        }
    }
    // The limit also holds for what stays behind.
    let there = START.offset(4, 0);
    client.move_to_column(there);
    settle(&mut sim, &mut client);
    let kept = circle(there, i32::from(MAX_VIEW_DISTANCE) + UNLOAD_MARGIN);
    assert!(client.columns.keys().all(|pos| kept.contains(pos)));
}

/// More columns to take back than the channel should hold, and the player returns before the
/// client has read any of it.
#[test]
fn unloading_waits_for_the_client_and_forgets_nothing() {
    for transport in BOTH {
        let mut sim = sim(transport);
        let mut client = TestClient::join(&mut sim, 16);
        settle(&mut sim, &mut client);
        for column in [ColumnPos::new(900, 900), START] {
            client.move_to_column(column);
            for _ in 0..5 {
                sim.tick();
            }
        }
        // Checks that no column is sent twice or taken back twice.
        settle(&mut sim, &mut client);
        let all = circle(START, 16);
        assert_eq!(sorted(client.columns.keys().copied()), all);
        assert!(client.unloaded.len() > 100 && client.unloaded.len() < all.len());
    }
}

#[test]
fn a_client_that_never_reads_costs_little_and_can_catch_up() {
    for transport in BOTH {
        let mut sim = sim(transport);
        let mut client = TestClient::join(&mut sim, 6);
        let limit = with_neighbours(circle(START, 6 + UNLOAD_MARGIN)).len();
        for step in 0..1000 {
            client.move_to_column(START.offset(step, 0));
            sim.tick();
            let (loaded, loading) = sim.columns();
            // Those that are being lit are in both.
            let lighting = sim.lighting();
            assert!(lighting <= loaded && loaded + loading - lighting <= limit);
        }
        // What waits in the channel is the welcome and at most two ticks' worth of columns, and
        // each of those is taken back at most once.
        let mut waiting = 0;
        while let Ok(Some(msg)) = client.transport.try_recv() {
            waiting += 1;
            match msg {
                ServerMsg::ColumnLoaded(column) => {
                    client.columns.insert(column.pos, column);
                }
                ServerMsg::ColumnUnloaded(pos) => {
                    client.columns.remove(&pos).unwrap();
                }
                _ => {}
            }
        }
        assert!(waiting <= 1 + 4 * COLUMNS_PER_TICK, "{waiting}");
        // Nothing was lost: once the client reads again, it gets exactly what is around it.
        settle(&mut sim, &mut client);
        let here = START.offset(999, 0);
        let got = sorted(client.columns.keys().copied());
        assert!(circle(here, 6).iter().all(|pos| got.contains(pos)));
        assert!(got.iter().all(|pos| circle(here, 8).contains(pos)));
    }
}

#[test]
fn players_share_the_columns_where_their_circles_meet() {
    for transport in BOTH {
        let mut sim = sim(transport);
        let mut stays = TestClient::join(&mut sim, 5);
        let mut leaves = TestClient::join(&mut sim, 4);
        let beside = START.offset(6, 0);
        leaves.move_to_column(beside);
        settle(&mut sim, &mut stays);
        settle(&mut sim, &mut leaves);
        let mut both = [circle(START, 5), circle(beside, 4)].concat();
        both = sorted(both);
        let all = both.len();
        both.dedup();
        assert!(both.len() < all, "the circles do not meet");
        let needed = with_neighbours(both);
        assert_eq!(sim.columns(), (needed.len(), 0));

        let far = START.offset(0, 300);
        leaves.move_to_column(far);
        settle(&mut sim, &mut leaves);
        stays.read();
        assert_eq!(sorted(leaves.columns.keys().copied()), circle(far, 4));
        assert_eq!(sorted(stays.columns.keys().copied()), circle(START, 5));
        assert!(stays.unloaded.is_empty());
        // What only the player who left had seen is gone, up to the margin around the other.
        let mut kept = with_neighbours(circle(START, 5 + UNLOAD_MARGIN));
        kept.retain(|pos| needed.contains(pos));
        let there = with_neighbours(leaves.columns.keys().copied());
        assert_eq!(sim.columns(), (kept.len() + there.len(), 0));
    }
}

/// Panics for one column.
struct Broken(ColumnPos);

impl ColumnGenerator for Broken {
    fn generate(&self, pos: ColumnPos) -> Column {
        assert!(pos != self.0, "on purpose");
        Markers.generate(pos)
    }

    fn spawn_point(&self) -> BlockPos {
        panic!("on purpose")
    }

    fn version(&self) -> u32 {
        1
    }
}

#[test]
fn a_column_that_cannot_be_generated_is_left_out() {
    for transport in BOTH {
        let bad = ColumnPos::new(1, 1);
        // Without a place to start, players start at the origin.
        let mut sim = Sim::new(config(Broken(bad), transport)).unwrap();
        let mut client = TestClient::join(&mut sim, 4);
        settle(&mut sim, &mut client);
        let mut expected = circle(ColumnPos::new(0, 0), 4);
        expected.retain(|&pos| pos != bad);
        assert_eq!(sorted(client.columns.keys().copied()), expected);
        // The server goes on.
        let far = ColumnPos::new(100, 0);
        client.move_to_column(far);
        settle(&mut sim, &mut client);
        assert_eq!(sorted(client.columns.keys().copied()), circle(far, 4));
    }
}
