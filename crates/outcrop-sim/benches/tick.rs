//! Tick times on real terrain at view radius 16, and how long loading and stopping take.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{Criterion, SamplingMode, criterion_group, criterion_main};
use glam::{DVec3, Vec3};
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{
    ClientMsg, ClientTransport, ColumnGenerator, MoveInput, PROTOCOL_VERSION, ServerMsg,
};
use outcrop_sim::{Server, ServerConfig, Sim, TransportKind};
use outcrop_types::{BlockPos, BlockState, ColumnPos};
use outcrop_world::{Column, ColumnStage, Section};
use outcrop_worldgen::TerrainGenerator;

const RADIUS: u8 = 16;
/// Columns within the radius.
const COLUMNS: usize = 797;
const TRANSPORTS: [(&str, TransportKind); 2] = [
    ("local", TransportKind::Local),
    ("serialized", TransportKind::Serialized),
];

fn config(transport: TransportKind) -> ServerConfig {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
    let content = Content::load(&[pack]).expect("the base pack loads");
    let generator = TerrainGenerator::new(1, Arc::clone(&content)).expect("has all blocks");
    let jobs = JobPool::new(JobPool::default_threads()).expect("threads can be started");
    let mut config = ServerConfig::new(1, content, Arc::new(generator), Arc::new(jobs));
    config.transport = transport;
    config
}

fn hello(client: &mut dyn ClientTransport) {
    let hello = ClientMsg::Hello {
        protocol: PROTOCOL_VERSION,
        name: "bench".into(),
        view_distance: RADIUS,
    };
    client.send(hello).expect("connected");
}

/// Reads everything there is, and counts the columns.
fn drain(client: &mut dyn ClientTransport) -> usize {
    let mut columns = 0;
    while let Some(msg) = client.try_recv().expect("connected") {
        columns += usize::from(matches!(msg, ServerMsg::ColumnLoaded(_)));
    }
    columns
}

/// Ticks until the client has `count` more columns.
fn settle(sim: &mut Sim, client: &mut dyn ClientTransport, mut count: usize) {
    while count > 0 {
        sim.tick();
        count -= drain(client);
    }
}

fn ticks(c: &mut Criterion) {
    let mut group = c.benchmark_group("tick");
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));
    for (name, transport) in TRANSPORTS {
        let mut sim = Sim::new(config(transport)).expect("starts");
        let mut client = sim.connect();
        hello(&mut *client);
        settle(&mut sim, &mut *client, COLUMNS);

        group.bench_function(format!("idle/{name}"), |b| b.iter(|| sim.tick()));

        // Every tick crosses a column border, twelve times as fast as anyone flies. The new
        // columns arrive in the ticks measured, a few ticks late.
        let mut x = 0;
        group.bench_function(format!("a border every tick/{name}"), |b| {
            b.iter_custom(|iterations| {
                let mut time = Duration::ZERO;
                for _ in 0..iterations {
                    x += 1;
                    let input = MoveInput {
                        seq: x,
                        position: DVec3::new(f64::from(x) * 32.0, 100.0, 0.0),
                        velocity: Vec3::ZERO,
                        yaw: 0.0,
                        pitch: 0.0,
                        on_ground: false,
                        sneaking: false,
                        flying: true,
                    };
                    client.send(ClientMsg::Move(input)).expect("connected");
                    let start = Instant::now();
                    sim.tick();
                    time += start.elapsed();
                    drain(&mut *client);
                    // Leaves the workers time to finish, so that the ticks really have
                    // something to take in.
                    std::thread::sleep(Duration::from_millis(2));
                }
                time
            });
        });
    }
}

/// Rock with a lake of 32×32 blocks in it, 4 deep, and a cave of 48×48 blocks under that, 24 high.
/// They lie across the borders of four columns.
struct Lake {
    stone: BlockState,
    water: BlockState,
}

const LAKE: Range<i32> = -16..16;
const BED: i32 = 80;

impl ColumnGenerator for Lake {
    fn generate(&self, pos: ColumnPos) -> Column {
        let mut column = Column::empty(pos);
        let rock = Arc::new(Section::uniform(self.stone));
        column.sections[..7].fill(rock);
        let origin = pos.section(0).origin();
        for z in origin.z..origin.z + 32 {
            for x in origin.x..origin.x + 32 {
                for y in BED + 1..BED + 16 {
                    let block = if !LAKE.contains(&x) || !LAKE.contains(&z) {
                        break;
                    } else if y <= BED + 4 {
                        self.water
                    } else {
                        BlockState::AIR
                    };
                    column.set(BlockPos::new(x, y, z), block);
                }
                if x.abs() < 24 && z.abs() < 24 {
                    for y in BED - 24..BED {
                        column.set(BlockPos::new(x, y, z), BlockState::AIR);
                    }
                }
            }
        }
        column.recompute_heights(|state| !state.is_air());
        column.stage = ColumnStage::Features;
        column
    }

    fn spawn_point(&self) -> BlockPos {
        BlockPos::new(0, BED + 20, 0)
    }

    fn version(&self) -> u32 {
        1
    }
}

/// How long the ticks take after the bed of the lake is gone at once, until all is still.
fn flood(transport: TransportKind) -> Vec<Duration> {
    let mut config = config(transport);
    let state = |name| config.content.blocks.state(name).expect("in the base pack");
    let (stone, water) = (state("stone"), state("water"));
    config.generator = Arc::new(Lake { stone, water });
    let mut sim = Sim::new(config).expect("starts");
    let mut client = sim.connect();
    hello(&mut *client);
    settle(&mut sim, &mut *client, COLUMNS);
    for (x, z) in LAKE.flat_map(|x| LAKE.map(move |z| (x, z))) {
        let bed = sim.set_block(BlockPos::new(x, BED, z), BlockState::AIR);
        assert_eq!(bed, Some(stone));
    }
    let mut times = Vec::new();
    let mut still = 0;
    while still < 20 {
        let start = Instant::now();
        sim.tick();
        times.push(start.elapsed());
        let mut changed = false;
        while let Some(msg) = client.try_recv().expect("connected") {
            changed |= matches!(msg, ServerMsg::BlocksChanged { .. });
        }
        still = if changed { 0 } else { still + 1 };
    }
    times
}

/// The 99th percentile of the ticks of a flood. Criterion shows it as the time of one iteration.
fn floods(c: &mut Criterion) {
    let mut group = c.benchmark_group("flood");
    group.sampling_mode(SamplingMode::Flat);
    group
        .sample_size(10)
        .warm_up_time(Duration::from_millis(100));
    for (name, transport) in TRANSPORTS {
        let mut said = false;
        group.bench_function(format!("p99 tick/{name}"), |b| {
            b.iter_custom(|iterations| {
                let mut time = Duration::ZERO;
                for _ in 0..iterations {
                    let mut times = flood(transport);
                    times.sort_unstable();
                    let at = |share: usize| times[(times.len() - 1) * share / 100];
                    if !std::mem::replace(&mut said, true) {
                        eprintln!(
                            "{} ticks: p50 {:?}, p90 {:?}, p99 {:?}, longest {:?}",
                            times.len(),
                            at(50),
                            at(90),
                            at(99),
                            at(100)
                        );
                    }
                    time += at(99);
                }
                time
            });
        });
    }
}

/// With the real server thread: from starting it until the client has everything, and from
/// `stop` in the middle of generating until it returns.
fn start_and_stop(c: &mut Criterion) {
    let mut group = c.benchmark_group("server");
    // One start per sample: each takes most of a second.
    group.sampling_mode(SamplingMode::Flat);
    group.sample_size(10).warm_up_time(Duration::from_secs(1));
    for (name, transport) in TRANSPORTS {
        group.bench_function(format!("full view/{name}"), |b| {
            b.iter_custom(|iterations| {
                let mut time = Duration::ZERO;
                for _ in 0..iterations {
                    let config = config(transport);
                    let start = Instant::now();
                    let server = Server::start(config).expect("starts");
                    let mut client = server.connect();
                    hello(&mut *client);
                    let mut columns = 0;
                    while columns < COLUMNS {
                        columns += drain(&mut *client);
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    time += start.elapsed();
                }
                time
            });
        });
    }
    group.bench_function("stop while generating", |b| {
        b.iter_custom(|iterations| {
            let mut time = Duration::ZERO;
            for _ in 0..iterations {
                let server = Server::start(config(TransportKind::Local)).expect("starts");
                let mut client = server.connect();
                hello(&mut *client);
                // The first columns are there, hundreds are still in the queue.
                while drain(&mut *client) == 0 {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let start = Instant::now();
                server.stop().expect("stops");
                time += start.elapsed();
            }
            time
        });
    });
}

criterion_group!(benches, ticks, floods, start_and_stop);
criterion_main!(benches);
