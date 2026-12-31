//! Joining, leaving and breaking the rules, in both transports.

mod common;

use common::{BOTH, Markers, TestClient, config, content, settle, sim};
use glam::{DVec3, Vec3};
use outcrop_protocol::{ClientMsg, PROTOCOL_VERSION, ServerMsg};
use outcrop_save::RedbStore;
use outcrop_sim::Sim;
use outcrop_types::ItemStack;

#[test]
fn a_player_leaves_with_or_without_a_goodbye() {
    for transport in BOTH {
        let mut sim = sim(transport);
        let mut polite = TestClient::join(&mut sim, 3);
        let mut rude = TestClient::join(&mut sim, 3);
        settle(&mut sim, &mut polite);
        assert_eq!(sim.players(), 2);

        polite.send(ClientMsg::Goodbye);
        sim.tick();
        polite.read();
        assert!(polite.gone);
        assert_eq!(sim.players(), 1);

        // The columns go with the last player.
        rude.move_to(DVec3::ZERO);
        drop(rude);
        assert!(sim.columns().0 > 0);
        sim.tick();
        assert_eq!(sim.players(), 0);
        assert_eq!(sim.columns(), (0, 0));
    }
}

#[test]
fn rule_breakers_are_told_why_and_dismissed() {
    let hello = |protocol| ClientMsg::Hello {
        protocol,
        name: "tester".into(),
        view_distance: 2,
    };
    let cases = [
        (vec![ClientMsg::SetViewDistance(3)], "hello first"),
        (vec![hello(PROTOCOL_VERSION + 1)], "protocol"),
        (vec![hello(PROTOCOL_VERSION); 2], "hello twice"),
    ];
    for transport in BOTH {
        let mut sim = sim(transport);
        for (messages, reason) in &cases {
            let mut client = TestClient::new(sim.connect());
            for msg in messages {
                client.send(msg.clone());
            }
            sim.tick();
            client.read();
            assert!(client.dismissal().contains(reason));
            assert_eq!(sim.players(), 0);
        }
        // Others are not affected.
        let mut client = TestClient::join(&mut sim, 2);
        settle(&mut sim, &mut client);
        assert!(!client.gone);
        client.hello(2);
        sim.tick();
        client.read();
        assert!(client.dismissal().contains("hello twice"));
    }
}

#[test]
fn impossible_positions_are_corrected() {
    for transport in BOTH {
        let mut sim = sim(transport);
        let mut client = TestClient::join(&mut sim, 2);
        settle(&mut sim, &mut client);
        let good = DVec3::new(100.0, 80.0, -7.5);
        client.move_to(good);
        settle(&mut sim, &mut client);
        assert_eq!(client.other.len(), 1);

        for bad in [
            DVec3::new(f64::NAN, 80.0, 0.0),
            DVec3::new(0.0, 80.0, f64::NAN),
            DVec3::new(0.0, f64::INFINITY, 0.0),
            DVec3::new(-1.0e9, 80.0, 0.0),
        ] {
            client.columns.clear();
            let seq = client.move_to(bad);
            sim.tick();
            client.read();
            let expected = ServerMsg::CorrectPosition {
                seq,
                position: good,
                velocity: Vec3::ZERO,
            };
            assert_eq!(client.other.last(), Some(&expected));
            assert!(client.columns.is_empty());
        }
    }
}

#[test]
fn a_flood_of_messages_is_read_over_several_ticks() {
    let mut sim = sim(outcrop_sim::TransportKind::Local);
    let mut client = TestClient::join(&mut sim, 1);
    let mut sent = 1;
    while client.transport.send(ClientMsg::SetViewDistance(1)).is_ok() {
        sent += 1;
    }
    sim.tick();
    let mut room = 0;
    while client.transport.send(ClientMsg::SetViewDistance(1)).is_ok() {
        room += 1;
    }
    assert!(room > 0 && room < sent, "{room} of {sent}");
}

#[test]
fn who_comes_back_in_the_tick_they_leave_finds_their_name_free() {
    for transport in BOTH {
        for (kept, joined) in [(false, true), (true, true), (true, false)] {
            let folder = tempfile::tempdir().unwrap();
            let mut config = config(Markers, transport);
            if kept {
                let store = RedbStore::open(folder.path(), &content()).unwrap();
                config.store = Some(Box::new(store));
            }
            let mut sim = Sim::new(config).unwrap();
            let mut first = TestClient::join(&mut sim, 1);
            if joined {
                settle(&mut sim, &mut first);
            } else {
                // Still waits for what was saved of them.
                sim.tick();
                assert_eq!(sim.players(), 0);
            }
            let stone = ItemStack::new(content().items.id("stone").unwrap(), 7).unwrap();
            assert_eq!(sim.give(&first.name, stone).is_none(), joined);
            first.send(ClientMsg::Goodbye);
            let mut second = TestClient::new(sim.connect());
            second.name.clone_from(&first.name);
            second.hello(1);
            settle(&mut sim, &mut second);
            assert!(!second.gone);
            assert_eq!(sim.players(), 1);
            if kept && joined {
                let own = sim.inventory(&second.name).unwrap();
                assert_eq!(own.held(), Some(stone));
            }
        }
    }
}
