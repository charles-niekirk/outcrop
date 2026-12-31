//! The simulation without a thread of its own.

use std::sync::Arc;
use std::time::Instant;

use bevy_ecs::prelude::*;
use crossbeam_channel::{Receiver, RecvError};
use glam::DVec3;
use outcrop_jobs::JobPool;
use outcrop_protocol::{ClientTransport, ColumnGenerator, PlayerVitals, WorldMeta};
use outcrop_types::{BlockPos, BlockState, Error, ItemId, ItemStack, Result, SEA_LEVEL, WorldTime};

use crate::chunks::{Chunks, generate_kind};
use crate::clock::{TickStats, TickTimes};
use crate::inventory::{Carrier, Container, ContainerKey, Containers, Inventory, Viewing};
use crate::light::Lighting;
use crate::mining::Elapsed;
use crate::persistence::{Due, Storage, Unsaved, WorldInfo};
use crate::server::ServerConfig;
use crate::session::{Client, LastPlayer, Player, Pose};
use crate::survival::{self, DamageSource, Harm, Living};
use crate::transport::{ServerEnd, TransportKind, pair};
use crate::{player_move, schedule};

/// The server, to be ticked by hand. [`Server`](crate::Server) does it 20 times a second.
pub struct Sim {
    pub(crate) world: World,
    schedule: Schedule,
    transport: TransportKind,
    times: TickTimes,
}

impl Sim {
    /// Reads the world's metadata, or looks for a place to start in a new world. Waits for both,
    /// so call it where that does not hurt.
    pub fn new(config: ServerConfig) -> Result<Self> {
        let opened = Self::open(config, |found| Some(found.recv()))?;
        // Only happens if waiting is given up, which is not done here.
        opened.ok_or(Error::Disconnected)
    }

    /// Like [`new`](Self::new), but leaves waiting for the place to start to `wait`. If that
    /// returns `None`, the search is cancelled, the store is closed and there is no `Sim`.
    pub(crate) fn open(config: ServerConfig, wait: impl WaitForSpawn) -> Result<Option<Self>> {
        let ServerConfig {
            seed,
            content,
            generator,
            store,
            jobs,
            transport,
            new_world_time,
            new_world_name,
            new_world_mode,
        } = config;
        let (storage, found) = Storage::open(store)?;
        let meta = match found.meta {
            Some(meta) if meta.seed != seed => {
                return Err(Error::Storage(format!(
                    "the world has seed {}, but its terrain would be made with seed {seed}",
                    meta.seed
                )));
            }
            Some(meta) if !player_move::is_possible(meta.spawn) => {
                return Err(Error::CorruptSave(format!(
                    "players cannot start at {}",
                    meta.spawn
                )));
            }
            Some(meta) => {
                if meta.generator_version != generator.version() {
                    tracing::warn!(
                        world = meta.generator_version,
                        now = generator.version(),
                        "terrain generation has changed since this world was created"
                    );
                }
                meta
            }
            None => {
                let Some(spawn) = find_spawn(&generator, &jobs, wait) else {
                    return storage.close().map(|()| None);
                };
                let meta = WorldMeta {
                    name: new_world_name,
                    seed,
                    time: new_world_time,
                    spawn,
                    game_mode: new_world_mode,
                    generator_version: generator.version(),
                };
                storage.save_meta(&meta);
                meta
            }
        };

        let mut world = World::new();
        // The same world taken up at the same time drops the same.
        let luck = meta.seed ^ meta.time.0;
        world.insert_resource(WorldInfo(meta));
        world.insert_resource(LastPlayer::default());
        world.insert_resource(player_move::Blocks(Arc::clone(&content)));
        world.insert_resource(player_move::Lost::default());
        world.insert_resource(Elapsed::default());
        world.insert_resource(Containers::default());
        world.insert_resource(Harm::default());
        world.insert_resource(storage);
        let unsaved = Unsaved::new(found.columns);
        let mut chunks = Chunks::new(Arc::clone(&jobs), generator, unsaved);
        chunks.updates.items.seed(luck);
        world.insert_resource(chunks);
        world.insert_resource(Lighting::new(jobs, content));
        Ok(Some(Self {
            world,
            schedule: schedule::build(),
            transport,
            times: TickTimes::new(),
        }))
    }

    /// Adds a client. It joins with its first message, in the next tick.
    pub fn connect(&mut self) -> Box<dyn ClientTransport> {
        let (client, server) = pair(self.transport);
        self.attach(server);
        client
    }

    pub(crate) fn attach(&mut self, transport: ServerEnd) {
        self.world.spawn(Client::new(transport));
    }

    /// Advances the world by one twentieth of a second. Never waits for anything.
    pub fn tick(&mut self) {
        let start = Instant::now();
        self.schedule.run(&mut self.world);
        self.times.record(start.elapsed());
    }

    /// Says that time has passed in which no tick was run, `ticks` long. The world stands still
    /// for that, but the players did not, and the next tick believes what they did meanwhile.
    pub fn lose_ticks(&mut self, ticks: u64) {
        self.world.resource_mut::<player_move::Lost>().0 += ticks;
    }

    /// Says that `ticks` more follow the next one without a wait, as their time is over already.
    /// Players said things in all that time, which the next tick reads, so it counts that time
    /// for what they dig.
    pub fn catch_up(&mut self, ticks: u64) {
        self.world.resource_mut::<Elapsed>().ahead = ticks;
    }

    /// Changes a block as if someone had done it at the end of the last tick, whether or not a
    /// player could, and returns the one that was there. `None` if its column is not loaded or
    /// there is no such place. For those who drive a `Sim` by hand.
    pub fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
        self.world.resource_mut::<Chunks>().set_block(pos, state)
    }

    /// Puts a container into the world, to be [opened](Self::open_container). For those who drive
    /// a `Sim` by hand.
    pub fn add_container(&mut self, container: Box<dyn Container>) -> ContainerKey {
        self.world.resource_mut::<Containers>().add(container)
    }

    /// Takes a container out of the world, with all that is in it.
    pub fn remove_container(&mut self, key: ContainerKey) -> Option<Box<dyn Container>> {
        self.world.resource_mut::<Containers>().remove(key)
    }

    /// Lets the player of this name look into a container. Returns false if there is no such
    /// player.
    pub fn open_container(&mut self, name: &str, key: ContainerKey) -> bool {
        let mut players = self.world.query::<(&Player, &mut Viewing)>();
        let mut players = players.iter_mut(&mut self.world);
        let found = players.find(|(player, _)| player.name == name);
        found.map(|(_, mut viewing)| viewing.open(key)).is_some()
    }

    /// What the player of this name carries, `None` if there is no such player.
    pub fn inventory(&mut self, name: &str) -> Option<Inventory> {
        let mut players = self.world.query::<(&Player, &Carrier)>();
        let mut players = players.iter(&self.world);
        let found = players.find(|(player, _)| player.name == name);
        found.map(|(_, carrier)| carrier.inventory)
    }

    /// Gives something to the player of this name and returns what they have no room for. For
    /// those who drive a `Sim` by hand.
    pub fn give(&mut self, name: &str, stack: ItemStack) -> Option<ItemStack> {
        let content = Arc::clone(&self.world.resource::<player_move::Blocks>().0);
        let mut players = self.world.query::<(&Player, &mut Carrier)>();
        let mut players = players.iter_mut(&mut self.world);
        match players.find(|(player, _)| player.name == name) {
            Some((_, mut carrier)) => carrier.inventory.add(stack, &content.items),
            None => Some(stack),
        }
    }

    /// The body of the player of this name as it would be saved, `None` if there is no such
    /// player.
    pub fn vitals(&mut self, name: &str) -> Option<PlayerVitals> {
        let mut players = self.world.query::<(&Player, &Pose, Living)>();
        let mut players = players.iter(&self.world);
        let found = players.find(|(player, ..)| player.name == name);
        found.map(|(_, pose, body)| survival::saved(body, pose))
    }

    /// Hurts the player of this name, at the next tick, as anything in the world would. Returns
    /// false if there is no such player. For those who drive a `Sim` by hand.
    pub fn damage(&mut self, name: &str, amount: u8, source: DamageSource) -> bool {
        let mut players = self.world.query::<(Entity, &Player)>();
        let mut players = players.iter(&self.world);
        let found = players.find(|(_, player)| player.name == name);
        let Some((entity, _)) = found else {
            return false;
        };
        self.world
            .resource_mut::<Harm>()
            .damage(entity, amount, source);
        true
    }

    /// How many items of this kind lie on the ground of the loaded world.
    pub fn count_dropped(&self, item: ItemId) -> u64 {
        let chunks = self.world.resource::<Chunks>();
        chunks.updates.items.count(|stack| stack.item == item)
    }

    /// Everything that lies on the ground of the loaded world.
    pub fn dropped(&self) -> Vec<ItemStack> {
        let chunks = self.world.resource::<Chunks>();
        chunks.updates.items.stacks().collect()
    }

    /// The world's time.
    pub fn time(&self) -> WorldTime {
        self.world.resource::<WorldInfo>().0.time
    }

    pub fn stats(&mut self) -> TickStats {
        self.times.stats()
    }

    /// How many players have joined.
    pub fn players(&mut self) -> usize {
        let mut players = self.world.query::<&Player>();
        players.iter(&self.world).count()
    }

    /// How many columns are in memory, and how many are being made or lit. A column that is being
    /// lit is in memory already and counts in both.
    pub fn columns(&self) -> (usize, usize) {
        let (loaded, loading) = self.world.resource::<Chunks>().counts();
        (loaded, loading + self.lighting())
    }

    /// How many columns are being lit.
    pub fn lighting(&self) -> usize {
        self.world.resource::<Lighting>().count()
    }

    /// Whether jobs of this server are waiting or running. Once they are not, the next tick takes
    /// in everything that was asked for up to the last one. For those who drive a `Sim` by hand
    /// and need every run to be the same: any new kind of job of the server belongs in here.
    pub fn is_working(&self) -> bool {
        self.world.resource::<Chunks>().is_working()
            || self.world.resource::<Lighting>().is_working()
            || self.world.resource::<Storage>().is_working()
    }

    /// Whether jobs are waiting or running, or a tick has yet to take in what they made. Only
    /// ticks end this, so whoever waits without them asks [`is_working`](Self::is_working).
    pub fn is_busy(&self) -> bool {
        // The I/O thread first, as some of its answers wait in `Chunks`.
        self.world.resource::<Storage>().is_busy()
            || self.world.resource::<Chunks>().is_busy()
            || self.world.resource::<Lighting>().is_busy()
    }

    #[cfg(test)]
    pub(crate) fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Takes in what the clients have said, says goodbye to them, saves, and waits until
    /// everything is written.
    pub fn stop(mut self) -> Result<()> {
        // Their last moves and edits.
        self.tick();
        let mut clients = self.world.query::<&mut Client>();
        for mut client in clients.iter_mut(&mut self.world) {
            client.dismiss(STOPPED);
        }
        let mut players = self.world.query::<(&Player, &Pose, &Carrier, Living)>();
        let mut storage = self.world.remove_resource::<Storage>().unwrap_or_default();
        if let Some(mut chunks) = self.world.remove_resource::<Chunks>() {
            let meta = &self.world.resource::<WorldInfo>().0;
            let players = players
                .iter(&self.world)
                .map(|(player, pose, carrier, body)| {
                    (player, pose, carrier, survival::saved(body, pose))
                });
            storage.save_all(Due::Everything, meta, players, &mut chunks);
        }
        // `chunks` and this cancel what is still being made, before waiting for the disk.
        drop(self.world);
        storage.close()
    }
}

/// What clients are told when the server stops.
pub(crate) const STOPPED: &str = "the server stopped";

/// Waits for the place to start. The channel closes without one if the search panicked. `None`
/// gives up.
pub(crate) trait WaitForSpawn:
    FnOnce(&Receiver<BlockPos>) -> Option<Result<BlockPos, RecvError>>
{
}

impl<F> WaitForSpawn for F where
    F: FnOnce(&Receiver<BlockPos>) -> Option<Result<BlockPos, RecvError>>
{
}

/// The search may take a while, so it runs on the job pool like all generation. A panic there
/// must not keep the world from opening.
fn find_spawn(
    generator: &Arc<dyn ColumnGenerator>,
    jobs: &JobPool,
    wait: impl WaitForSpawn,
) -> Option<DVec3> {
    let (sender, found) = crossbeam_channel::bounded(1);
    let generator = Arc::clone(generator);
    let job = jobs.spawn(generate_kind(jobs), i64::MIN, move |_| {
        let _ = sender.send(generator.spawn_point());
    });
    let Some(found) = wait(&found) else {
        jobs.cancel(job);
        return None;
    };
    let block = found.unwrap_or_else(|_| {
        tracing::error!("no place to start was found");
        BlockPos::new(0, SEA_LEVEL + 1, 0)
    });
    Some(block.min_corner() + DVec3::new(0.5, 0.0, 0.5))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use outcrop_content::Content;
    use outcrop_protocol::{ClientMsg, PROTOCOL_VERSION, ServerMsg};
    use outcrop_types::ColumnPos;
    use outcrop_world::{Column, ColumnStage};

    use crate::transport::raw_pair;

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

    /// The other tests cannot send bytes, so this one is here.
    #[test]
    fn a_client_that_sends_garbage_is_dismissed() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let jobs = Arc::new(JobPool::new(1).unwrap());
        let mut sim = Sim::new(ServerConfig::new(1, content, Arc::new(Empty), jobs)).unwrap();
        let hello = postcard::to_stdvec(&ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            name: "tester".into(),
            view_distance: 1,
        });
        let hello = hello.unwrap();
        // Before joining, and as a player.
        for start in [None, Some(&hello)] {
            let (client, server) = raw_pair();
            sim.attach(server);
            if let Some(hello) = start {
                client.send_bytes(hello);
                sim.tick();
                assert_eq!(sim.players(), 1);
            }
            client.send_bytes(&[0xFF; 100]);
            sim.tick();
            assert_eq!(sim.players(), 0);
            let mut last = None;
            let end = loop {
                match client.recv_msg() {
                    Ok(Some(msg)) => last = Some(msg),
                    Ok(None) => panic!("the connection is still open"),
                    Err(error) => break error,
                }
            };
            assert!(matches!(end, Error::Disconnected));
            let Some(ServerMsg::Disconnect { reason }) = last else {
                panic!("not told why, but {last:?}");
            };
            assert!(reason.contains("decode"), "{reason}");
        }
    }
}
