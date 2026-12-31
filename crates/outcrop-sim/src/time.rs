//! The world's time: one more each tick, and told to the players once a second. Their clocks run
//! on by themselves in between.

use bevy_ecs::prelude::*;
use outcrop_protocol::{ClientMsg, ServerMsg};
use outcrop_types::{GameMode, TICKS_PER_SECOND, WorldTime};

use crate::persistence::WorldInfo;
use crate::session::{Client, Player};

/// No time of day is sent while a client has this many unread messages. It is worth nothing by
/// the time it is read, and whoever does not read keeps room for what matters. They are owed one,
/// and get it in the first tick in which they have read enough: what they were told last, maybe
/// minutes ago, is all they have until then.
const UNREAD: usize = 64;

/// Lets a tick pass, unless a player in creative mode asks for another time.
pub(crate) fn advance(mut info: ResMut<WorldInfo>, mut clients: Query<&mut Client, With<Player>>) {
    info.0.time.0 = info.0.time.0.saturating_add(1);
    // If several ask at once, the last one has it.
    let asked = (clients.iter())
        .flat_map(|client| client.inbox.iter().filter_map(requested))
        .last()
        .filter(|_| info.0.game_mode == GameMode::Creative);
    if let Some(time) = asked {
        info.0.time = time;
    }
    let now = info.0.time;
    let second = now.0.is_multiple_of(u64::from(TICKS_PER_SECOND));
    for mut client in &mut clients {
        // Also the one who was refused hears what time it is instead.
        if asked.is_some() || client.inbox.iter().any(|msg| requested(msg).is_some()) {
            client.owed_time = client.send(ServerMsg::TimeSet(now)).is_err();
        } else if second || client.owed_time {
            client.owed_time =
                client.unread() >= UNREAD || client.send(ServerMsg::Time(now)).is_err();
        }
    }
}

fn requested(msg: &ClientMsg) -> Option<WorldTime> {
    match *msg {
        ClientMsg::SetTime(time) => Some(time),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use outcrop_content::Content;
    use outcrop_jobs::JobPool;
    use outcrop_protocol::{ClientTransport, ColumnGenerator, PROTOCOL_VERSION};
    use outcrop_types::{BlockPos, ColumnPos, DAY_TICKS};
    use outcrop_world::{Column, ColumnStage};

    use super::*;
    use crate::{ServerConfig, Sim, TransportKind};

    struct Empty;

    impl ColumnGenerator for Empty {
        fn generate(&self, pos: ColumnPos) -> Column {
            let mut column = Column::empty(pos);
            column.stage = ColumnStage::Features;
            column
        }

        fn spawn_point(&self) -> BlockPos {
            BlockPos::default()
        }

        fn version(&self) -> u32 {
            1
        }
    }

    struct Listener(Box<dyn ClientTransport>);

    impl Listener {
        fn join(sim: &mut Sim, name: &str) -> Self {
            let mut transport = sim.connect();
            transport
                .send(ClientMsg::Hello {
                    protocol: PROTOCOL_VERSION,
                    name: name.into(),
                    view_distance: 1,
                })
                .unwrap();
            Self(transport)
        }

        /// What it has heard since the last call: the time in `Welcome`, `Time` and `TimeSet`.
        fn heard(&mut self) -> Vec<ServerMsg> {
            std::iter::from_fn(|| self.0.try_recv().unwrap())
                .filter(|msg| {
                    matches!(
                        msg,
                        ServerMsg::Welcome { .. } | ServerMsg::Time(_) | ServerMsg::TimeSet(_)
                    )
                })
                .collect()
        }
    }

    fn sim(transport: TransportKind, start: WorldTime) -> Sim {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let jobs = Arc::new(JobPool::new(1).unwrap());
        let mut config = ServerConfig::new(1, content, Arc::new(Empty), jobs);
        config.transport = transport;
        config.new_world_time = start;
        Sim::new(config).unwrap()
    }

    fn times(messages: &[ServerMsg]) -> Vec<u64> {
        messages
            .iter()
            .filter_map(|msg| match msg {
                ServerMsg::Time(time) => Some(time.0),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn time_passes_and_is_told_once_a_second() {
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let mut sim = sim(transport, WorldTime(DAY_TICKS - 30));
            let mut client = Listener::join(&mut sim, "first");
            for _ in 0..100 {
                sim.tick();
            }
            let heard = client.heard();
            assert!(
                matches!(heard[0], ServerMsg::Welcome { time, .. } if time.0 == DAY_TICKS - 30),
                "{:?}",
                heard[0]
            );
            // Ticks 1 to 100, across midnight's end of the day.
            let start = DAY_TICKS - 30;
            let expected: Vec<u64> = (1..=100)
                .map(|tick| start + tick)
                .filter(|time| time % 20 == 0)
                .collect();
            assert_eq!(times(&heard), expected, "{transport:?}");
            assert_eq!(sim.time(), WorldTime(start + 100));
        }
    }

    #[test]
    fn whoever_stops_reading_hears_the_time_as_soon_as_they_read_again() {
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let mut sim = sim(transport, WorldTime(0));
            let mut client = Listener::join(&mut sim, "first");
            sim.tick();
            client.heard();
            // A hundred seconds with nobody reading, as behind a hidden window.
            for _ in 0..2009 {
                sim.tick();
            }
            let stale = times(&client.heard());
            let newest = stale.last().copied().unwrap_or_default();
            assert!(newest + 30 * 20 < sim.time().0, "{transport:?}: {newest}");
            // In the very next tick, not at the next whole second.
            sim.tick();
            assert_ne!(sim.time().0 % 20, 0);
            assert_eq!(times(&client.heard()), [sim.time().0], "{transport:?}");
            // And only once.
            sim.tick();
            assert_eq!(client.heard(), []);
        }
    }

    #[test]
    fn a_player_in_creative_mode_sets_the_time() {
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let mut sim = sim(transport, WorldTime(0));
            let mut first = Listener::join(&mut sim, "first");
            let mut second = Listener::join(&mut sim, "second");
            sim.tick();
            first.heard();
            second.heard();
            let midnight = WorldTime(18_000);
            first.0.send(ClientMsg::SetTime(midnight)).unwrap();
            sim.tick();
            assert_eq!(sim.time(), midnight);
            // Both hear of the jump.
            for client in [&mut first, &mut second] {
                assert_eq!(client.heard(), [ServerMsg::TimeSet(midnight)]);
            }
            sim.tick();
            assert_eq!(sim.time(), WorldTime(18_001));
        }
    }

    #[test]
    fn in_survival_nobody_sets_the_time_but_the_one_who_asks_is_answered() {
        let mut sim = sim(TransportKind::Local, WorldTime(0));
        sim.world_mut().resource_mut::<WorldInfo>().0.game_mode = GameMode::Survival;
        let mut first = Listener::join(&mut sim, "first");
        let mut second = Listener::join(&mut sim, "second");
        sim.tick();
        first.heard();
        second.heard();
        first.0.send(ClientMsg::SetTime(WorldTime(18_000))).unwrap();
        sim.tick();
        assert_eq!(sim.time(), WorldTime(2));
        assert_eq!(first.heard(), [ServerMsg::TimeSet(WorldTime(2))]);
        assert_eq!(second.heard(), []);
    }
}
