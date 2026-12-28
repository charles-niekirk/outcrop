//! `outcrop --bench`: fixed scenes that say how fast the game is. `cargo xtask bench` runs them
//! and judges the results; see `docs/BUDGETS.md`.
//!
//! Times come from a live game, which is how the game is played. Counts come from a stepped one,
//! which does the same in every run.

#[cfg(feature = "count-allocations")]
mod counting;
#[path = "../../../benches/format.rs"]
mod format;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use clap::ValueEnum;
use glam::{DVec3, Vec3};
use outcrop_client::{Action, ActionState, Axis, ViewDistance};
use outcrop_content::{BiomeTints, BlockRegistry, Content};
use outcrop_jobs::JobPool;
use outcrop_mesh::{Neighbourhood, Quad, QuadFields, Scratch, SectionMesh, layout, mesh_section};
use outcrop_protocol::{
    ClientMsg, ClientTransport, ColumnGenerator, MoveInput, PROTOCOL_VERSION, ServerMsg,
};
use outcrop_render::{Gpu, Offscreen, wgpu};
use outcrop_sim::{ServerConfig, Sim, TransportKind};
use outcrop_types::{BlockPos, ColumnPos, SECTIONS_PER_COLUMN};
use outcrop_world::{Column, Light, light_column};
use outcrop_worldgen::TerrainGenerator;

use crate::{
    game::{FrameReport, Game, Setup},
    host::Timing,
    script::NOON,
};
use format::{FORMAT, Record};

#[cfg(feature = "count-allocations")]
#[global_allocator]
static ALLOCATOR: counting::Counting = counting::Counting;

/// Allocations of this thread so far, where the build counts them.
fn allocations() -> Option<u64> {
    #[cfg(feature = "count-allocations")]
    return Some(counting::allocations());
    #[cfg(not(feature = "count-allocations"))]
    None
}

/// CPU time this thread has used so far, where the system tells without unsafe code of ours.
fn thread_cpu_time() -> Option<Duration> {
    #[cfg(unix)]
    {
        use rustix::time::{ClockId, clock_gettime};
        let time = clock_gettime(ClockId::ThreadCPUTime);
        Some(Duration::new(
            time.tv_sec.try_into().ok()?,
            time.tv_nsec.try_into().ok()?,
        ))
    }
    #[cfg(not(unix))]
    None
}

const SEED: u64 = 1;
const VIEW: u8 = 16;
const SIZE: (u32, u32) = (2560, 1440);
/// Frames per second of the flight. Its time is made of frames, so that every run draws the same.
const RATE: u32 = 120;
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / RATE as u64);
/// The height at which the flight starts.
const HEIGHT: f64 = 200.0;
/// Waiting this long for the world is a failure.
const PATIENCE: Duration = Duration::from_secs(60);
const STILL_FRAMES: usize = 2 * RATE as usize;

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Bench {
    /// A flight of 40 s at view distance 16, 2560x1440, off screen.
    Flythrough,
    /// A small scene, counts only.
    Counters,
    /// Ticks of the server at view distance 16.
    Tick,
}

/// Which half of the flythrough.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Half {
    Times,
    Counts,
}

#[derive(Debug, clap::Args)]
pub struct Options {
    /// Run a benchmark instead of the game.
    #[arg(
        long,
        value_name = "NAME",
        value_enum,
        requires = "out",
        conflicts_with_all = ["headless", "frames", "seed", "view_distance", "transport"]
    )]
    pub bench: Option<Bench>,
    /// Where the results of the benchmark go.
    #[arg(long, value_name = "FILE", requires = "bench")]
    out: Option<PathBuf>,
    /// Only the times or only the counts of the flythrough, so that each has its own process.
    #[arg(long, value_enum, requires = "bench")]
    half: Option<Half>,
    /// Mobs in the tick benchmark.
    #[arg(long, value_name = "N", default_value_t = 0, requires = "bench")]
    mobs: u32,
}

pub fn run(options: &Options, packs: Vec<PathBuf>) -> Result<()> {
    let (Some(bench), Some(out)) = (options.bench, &options.out) else {
        bail!("--bench needs --out");
    };
    let mut record = Record {
        format: FORMAT,
        ..Record::default()
    };
    match bench {
        Bench::Flythrough => {
            record.bench = "flythrough".into();
            if options.half != Some(Half::Counts) {
                flight_times(&packs, &mut record)?;
            }
            if options.half != Some(Half::Times) {
                flight_counts(&packs, &mut record)?;
            }
        }
        Bench::Counters => {
            record.bench = "counters".into();
            small_counts(&packs, &mut record)?;
        }
        Bench::Tick => {
            record.bench = "tick".into();
            ticks(&packs, options.mobs, &mut record)?;
        }
    }
    let text = ron::ser::to_string_pretty(&record, ron::ser::PrettyConfig::default())?;
    std::fs::write(out, text + "\n")
        .with_context(|| format!("cannot write the results to {}", out.display()))
}

/// A stretch of the flight.
struct Leg {
    seconds: u32,
    /// Degrees at its start.
    yaw: f32,
    /// Degrees per second.
    turn: f32,
    pitch: f32,
    climb: f32,
    sprint: bool,
}

const fn leg(seconds: u32, yaw: f32, turn: f32, pitch: f32, climb: f32, sprint: bool) -> Leg {
    Leg {
        seconds,
        yaw,
        turn,
        pitch,
        climb,
        sprint,
    }
}

/// 40 s with seed 1: along the coast to the mountains in the west, up between the peaks, once
/// round at walking pace, south and down over the lowlands, and east looking down. Sea, rock and
/// plain are all in it, and the camera stays above the ground. Changing it makes earlier results
/// incomparable.
const PATH: [Leg; 5] = [
    leg(11, -65.0, 0.0, -10.0, 0.0, true),
    leg(7, -60.0, 0.0, -15.0, 0.1, true),
    leg(4, -60.0, 90.0, -12.0, 0.0, false),
    leg(10, 180.0, 0.0, -8.0, -0.1, true),
    leg(8, 100.0, 0.0, -25.0, 0.0, true),
];

/// The game, its picture and the actions of whoever flies.
struct Run<'a> {
    gpu: &'a Gpu,
    target: Offscreen,
    game: Game,
    actions: ActionState,
    /// With live timing, when the next frame is due: frames then start [`FRAME`] apart.
    due: Option<Instant>,
}

/// What one frame took.
struct Frame {
    report: FrameReport,
    /// From the start of [`Game::frame`] until the GPU has finished.
    whole: Duration,
    /// What the main thread ran during [`Game::frame`]. Its wall time is in `report`.
    cpu_time: Option<Duration>,
    allocations: Option<u64>,
}

impl<'a> Run<'a> {
    fn open(
        gpu: &'a Gpu,
        packs: &[PathBuf],
        view: u8,
        size: (u32, u32),
        timing: Timing,
    ) -> Result<Self> {
        let mut setup = Setup::new(packs.to_vec(), SEED, ViewDistance::new(view))?;
        setup.timing = timing;
        // By day, as before there was a sky.
        setup.start_time = Some(NOON);
        Ok(Self {
            gpu,
            target: Offscreen::new(gpu, size.0, size.1),
            game: Game::open(gpu, Offscreen::FORMAT, size, setup)?,
            actions: ActionState::default(),
            due: (timing == Timing::Live).then(Instant::now),
        })
    }

    fn frame(&mut self) -> Result<Frame> {
        if let Some(due) = &mut self.due {
            let now = Instant::now();
            std::thread::sleep(due.saturating_duration_since(now));
            // By a schedule, so that sleeping too long does not add up. A late frame moves it.
            *due = (*due).max(now - FRAME) + FRAME;
        }
        let before = allocations();
        let cpu_before = thread_cpu_time();
        let started = Instant::now();
        let dt = 1.0 / f64::from(RATE);
        let report = (self.game).frame(self.target.view(), &self.actions, dt, 1.0)?;
        let cpu_after = thread_cpu_time();
        let cpu_time = (cpu_after.zip(cpu_before)).map(|(after, before)| after - before);
        let allocations = allocations()
            .zip(before)
            .map(|(after, before)| after - before);
        // Nothing else holds back frames that go to no screen.
        (self.gpu.device)
            .poll(wgpu::PollType::wait_indefinitely())
            .context("the GPU does not finish")?;
        let whole = started.elapsed();
        self.actions.end_frame();
        let failed = self.game.client().world.stats().failed;
        ensure!(failed == 0, "{failed} sections could not be meshed");
        // A moved player would fly another path.
        let corrections = self.game.client().corrections();
        ensure!(
            corrections == 0,
            "the server moved the player {corrections} times"
        );
        Ok(Frame {
            report,
            whole,
            cpu_time,
            allocations,
        })
    }

    /// Draws until everything in view is there, and returns what went to the GPU on the way.
    fn wait_loaded(&mut self) -> Result<u64> {
        let started = Instant::now();
        let mut uploaded = 0;
        loop {
            self.frame()?;
            uploaded += self.game.terrain_stats().uploaded;
            if self.game.is_loaded() {
                return Ok(uploaded);
            }
            ensure!(
                started.elapsed() < PATIENCE,
                "the world is not there after {PATIENCE:?}: {:?}",
                self.game.client().world.stats()
            );
        }
    }

    fn teleport(&mut self, to: DVec3, yaw: f32, pitch: f32) {
        let player = &mut self.game.client_mut().player;
        player.teleport(to);
        player.look(yaw.to_radians(), pitch.to_radians());
    }

    /// Loads the world where it starts, and goes up to where the flight begins.
    fn start_flight(&mut self) -> Result<()> {
        self.wait_loaded()?;
        let mut from = self.game.client().player.position;
        from.y = HEIGHT;
        self.teleport(from, PATH[0].yaw, PATH[0].pitch);
        self.wait_loaded()?;
        Ok(())
    }

    /// Flies the path and calls `each` after every frame with its number.
    fn fly(&mut self, mut each: impl FnMut(&mut Game, Frame, usize)) -> Result<()> {
        let mut n = 0;
        for leg in &PATH {
            self.actions = ActionState::default();
            self.actions.set_axis(Axis::Advance, 1.0);
            self.actions.set_axis(Axis::Climb, leg.climb);
            if leg.sprint {
                self.actions.press(Action::Sprint);
            }
            for i in 0..leg.seconds * RATE {
                let yaw = leg.yaw + leg.turn * i as f32 / RATE as f32;
                let player = &mut self.game.client_mut().player;
                player.look(yaw.to_radians(), leg.pitch.to_radians());
                let frame = self.frame()?;
                each(&mut self.game, frame, n);
                n += 1;
            }
        }
        self.actions = ActionState::default();
        self.game.client_mut().player.velocity = DVec3::ZERO;
        Ok(())
    }

    fn close(self) -> Result<()> {
        self.game.close()
    }
}

fn flight_frames() -> usize {
    PATH.iter().map(|leg| (leg.seconds * RATE) as usize).sum()
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1.0e3
}

/// The smallest value that at least this share of all stayed within. Sorts them.
fn percentile(values: &mut [f64], percent: usize) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    let rank = (values.len() * percent).div_ceil(100);
    values
        .get(rank.saturating_sub(1))
        .copied()
        .unwrap_or(f64::NAN)
}

struct Sample {
    whole: Duration,
    /// Wall time on the main thread.
    cpu: Duration,
    cpu_time: Option<Duration>,
    messages: Duration,
    meshing: Duration,
    render: Duration,
    gpu: Option<Duration>,
    uploaded: u64,
    allocations: Option<u64>,
    drawn_quads: u64,
}

fn flight_times(packs: &[PathBuf], record: &mut Record) -> Result<()> {
    let gpu = Gpu::headless()?;
    record.info.insert("gpu".into(), gpu.describe());
    record.info.insert(
        "frame".into(),
        "from taking input until the GPU has finished, one after the other, without waiting for \
         the next frame and without presenting"
            .into(),
    );
    record.info.insert(
        "gpu timing".into(),
        "on, which is part of what is measured: it adds allocations and main-thread time".into(),
    );
    let mut samples = Vec::with_capacity(flight_frames());

    let opened = Instant::now();
    let mut run = Run::open(&gpu, packs, VIEW, SIZE, Timing::Live)?;
    run.game.time_gpu(true);
    run.wait_loaded()?;
    record
        .values
        .insert("full_view_s".into(), opened.elapsed().as_secs_f64());
    run.start_flight()?;

    let flight = Instant::now();
    // Where the player was once a second.
    let mut path = Vec::with_capacity(flight_frames() / RATE as usize);
    run.fly(|game, frame, n| {
        let terrain = game.terrain_stats();
        if n % RATE as usize == 0 {
            path.push(BlockPos::containing(game.client().player.position).column());
        }
        samples.push(Sample {
            whole: frame.whole,
            cpu: frame.report.cpu,
            cpu_time: frame.cpu_time,
            messages: frame.report.messages,
            meshing: frame.report.meshing,
            render: frame.report.render.cpu,
            gpu: frame.report.render.gpu,
            uploaded: terrain.uploaded,
            allocations: frame.allocations,
            drawn_quads: terrain.drawn_quads,
        });
    })?;
    record
        .values
        .insert("flight_s".into(), flight.elapsed().as_secs_f64());
    // A world that falls behind would only look faster: compare with the counts of the stepped
    // game, which waits for everything.
    let drawn: u64 = samples.iter().map(|s| s.drawn_quads).sum();
    record.values.insert(
        "live_drawn_quads_per_frame".into(),
        drawn as f64 / samples.len() as f64,
    );
    record.values.insert(
        "live_quads_on_gpu_at_end".into(),
        run.game.terrain_stats().quads as f64,
    );
    summarise(&samples, record);

    // Standing still with everything there: what a frame without news costs.
    run.wait_loaded()?;
    let mut still = Vec::with_capacity(STILL_FRAMES);
    for _ in 0..STILL_FRAMES {
        still.extend(run.frame()?.allocations.map(|n| n as f64));
    }
    if !still.is_empty() {
        let median = percentile(&mut still, 50);
        record.values.insert("allocations_still_p50".into(), median);
    }
    record_peak_memory(record);

    let sections = sample_sections(&run.game);
    time_edits(&mut run, record)?;
    let content = Content::load(packs)?;
    run.close()?;
    time_meshing(&sections, &content.blocks, record);
    time_columns(content, &path, record)
}

/// Edits of each kind of [`time_edits`], one after the other.
const EDITS: usize = 100;
/// How far the player goes for edits in a world that is still on its way, in blocks: out of view
/// of everything that is there.
const AWAY: f64 = 1000.0;

/// Digs and fills up again, first with everything there, then somewhere new while the world
/// around is still coming in, and counts the frames until each edit is on the screen. The frame
/// that takes the click is the first.
fn time_edits(run: &mut Run, record: &mut Record) -> Result<()> {
    let from = run.game.client().player.position;
    stand_above_ground(run, from)?;
    run.wait_loaded()?;
    let mut still = edit_blocks(run)?;
    stand_above_ground(run, from + DVec3::new(0.0, 0.0, AWAY))?;
    let mut loading = edit_blocks(run)?;
    let unfinished = !run.game.is_loaded();
    // The answers to the last.
    for _ in 0..RATE {
        run.frame()?;
    }
    let client = run.game.client();
    let (refused, open) = (client.refused_edits(), client.unanswered_edits());
    ensure!(
        refused == 0 && open == 0,
        "the server refused {refused} edits and has not answered {open}"
    );
    record.info.insert(
        "block edits".into(),
        format!(
            "{EDITS} with everything there and {EDITS} while the world comes in, which it {} at \
             the last; the frame with the click is the first, and the last is the one that draws \
             the new meshes",
            if unfinished {
                "still did"
            } else {
                "no longer did"
            }
        ),
    );
    let mut all = [&still[..], &loading].concat();
    for (name, values) in [
        ("block_edit_frames", &mut all),
        ("block_edit_frames_still", &mut still),
        ("block_edit_frames_loading", &mut loading),
    ] {
        (record.values).insert(name.into(), percentile(values, 100));
        (record.values).insert(format!("{name}_p50"), percentile(values, 50));
    }
    Ok(())
}

/// Puts the player just above the highest block at a place, looking down at it, as soon as its
/// column is there.
fn stand_above_ground(run: &mut Run, mut at: DVec3) -> Result<()> {
    at.y = HEIGHT;
    run.teleport(at, 30.0, -70.0);
    let started = Instant::now();
    let ground = loop {
        run.frame()?;
        let world = &run.game.client().world;
        let blocks = &run.game.content().blocks;
        let top = BlockPos::containing(at);
        let ground = (0..top.y).map(|down| BlockPos::new(top.x, top.y - down, top.z));
        let mut ground = ground.filter(|pos| {
            let props = world.block(*pos).map(|state| blocks.props(state));
            props.is_some_and(outcrop_physics::is_target)
        });
        if world.is_surrounded(top.column())
            && let Some(ground) = ground.next()
        {
            break ground;
        }
        ensure!(started.elapsed() < PATIENCE, "there is no ground at {at}");
    };
    at.y = f64::from(ground.y) + 2.0;
    run.teleport(at, 30.0, -70.0);
    Ok(())
}

/// The frames that each edit took.
fn edit_blocks(run: &mut Run) -> Result<Vec<f64>> {
    let mut took = Vec::with_capacity(EDITS);
    for i in 0..EDITS {
        // Every place between two ticks, which are 6 frames apart, and also the frames in which
        // light and answers arrive. Slower than the server allows.
        for _ in 0..5 + i % 7 {
            run.frame()?;
        }
        let action = [Action::Break, Action::Place][i % 2];
        let hit = run.game.client().target();
        let hit = hit.context("the player looks at nothing")?;
        let pos = match action {
            Action::Break => hit.pos,
            _ => hit.pos.step(hit.face),
        };
        let world = &run.game.client().world;
        // A section without all its neighbours is not drawn, so its edits would count as shown at
        // once.
        ensure!(
            world.is_surrounded(pos.column()),
            "the columns around {pos:?} are not all there"
        );
        let before = world.block(pos);
        run.actions.press(action);
        run.actions.release(action);
        let mut frames = 0;
        loop {
            run.frame()?;
            frames += 1;
            if run.game.has_shown_edits() {
                break;
            }
            ensure!(frames < 10 * RATE, "an edit does not appear");
        }
        let after = run.game.client().world.block(pos);
        ensure!(before != after, "the click at {pos:?} did nothing");
        took.push(f64::from(frames));
    }
    Ok(took)
}

fn summarise(samples: &[Sample], record: &mut Record) {
    let of = |f: &dyn Fn(&Sample) -> Duration| -> Vec<f64> {
        samples.iter().map(|sample| ms(f(sample))).collect()
    };
    for (name, mut times) in [
        ("frame", of(&|s| s.whole)),
        ("main_thread_wall", of(&|s| s.cpu)),
        (
            "main_thread_cpu",
            samples.iter().filter_map(|s| s.cpu_time).map(ms).collect(),
        ),
        (
            "gpu",
            samples.iter().filter_map(|s| s.gpu).map(ms).collect(),
        ),
    ] {
        if times.is_empty() {
            continue;
        }
        for (what, percent) in [("p50", 50), ("p95", 95), ("p99", 99), ("max", 100)] {
            record
                .values
                .insert(format!("{name}_{what}_ms"), percentile(&mut times, percent));
        }
    }
    let over = |limit: f64, f: &dyn Fn(&Sample) -> Duration| {
        samples.iter().filter(|s| ms(f(s)) > limit).count() as f64
    };
    record
        .values
        .insert("main_thread_wall_over_3ms".into(), over(3.0, &|s| s.cpu));
    record
        .values
        .insert("frame_over_8_3ms".into(), over(8.3, &|s| s.whole));
    let mut counts: Vec<f64> = (samples.iter())
        .filter_map(|s| s.allocations.map(|n| n as f64))
        .collect();
    if !counts.is_empty() {
        for (what, percent) in [("p50", 50), ("p99", 99), ("max", 100)] {
            record.values.insert(
                format!("allocations_{what}"),
                percentile(&mut counts, percent),
            );
        }
    }

    let mut longest: Vec<usize> = (0..samples.len()).collect();
    longest.sort_unstable_by_key(|&i| std::cmp::Reverse(samples[i].cpu));
    for &i in longest.iter().take(5) {
        let s = &samples[i];
        let ran = (s.cpu_time).map_or("?".to_owned(), |time| format!("{:.2}", ms(time)));
        record.notes.push(format!(
            "{:6.2} ms of wall time on the main thread, {ran} ms of it on the CPU, at {:5.2} s: \
             messages {:.2}, meshing {:.2}, render {:.2}, {} KB uploaded; whole frame {:.2}",
            ms(s.cpu),
            i as f64 / f64::from(RATE),
            ms(s.messages),
            ms(s.meshing),
            ms(s.render),
            s.uploaded >> 10,
            ms(s.whole),
        ));
    }
    // How much of the long frames the thread did not run at all.
    let off: Vec<f64> = (samples.iter())
        .filter(|s| ms(s.cpu) > 3.0)
        .filter_map(|s| Some(100.0 * (1.0 - ms(s.cpu_time?) / ms(s.cpu))))
        .collect();
    if !off.is_empty() {
        let least = off.iter().copied().fold(f64::INFINITY, f64::min);
        let most = off.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        record.notes.push(format!(
            "in the frames over 3 ms the main thread was off the CPU for {least:.0} to {most:.0} % \
             of the time"
        ));
    }
    let slow = |part: &dyn Fn(&Sample) -> Duration| {
        (samples.iter())
            .filter(|s| ms(s.cpu) > 3.0 && part(s) * 2 > s.cpu)
            .count()
    };
    record.notes.push(format!(
        "of the frames over 3 ms, more than half the time was in messages in {}, in meshing in {}, \
         in render in {}",
        slow(&|s| s.messages),
        slow(&|s| s.meshing),
        slow(&|s| s.render),
    ));
}

/// The most memory this process has had, where it can tell by itself. `cargo xtask bench` asks
/// macOS, which also counts the memory of the GPU.
fn record_peak_memory(record: &mut Record) {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return;
    };
    let peak = (status.lines())
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<f64>().ok());
    if let Some(kilobytes) = peak {
        record
            .values
            .insert("memory_gb".into(), kilobytes * 1024.0 / 1.0e9);
        record.info.insert(
            "memory".into(),
            "peak resident size (VmHWM), which may leave out memory of the GPU".into(),
        );
    }
}

/// Sections of the world around the player, for timing the mesher on them.
fn sample_sections(game: &Game) -> Vec<Neighbourhood> {
    let center = BlockPos::containing(game.client().player.position).column();
    let near = (-8..=8).flat_map(|dz| (-8..=8).map(move |dx| center.offset(dx, dz)));
    let mut sections = Vec::new();
    for pos in near {
        if let Some(around) = columns_around(game, pos) {
            sections.extend(gather(pos, &around, game.content().biomes.tints()));
        }
    }
    sections
}

/// A column and the 8 around it, in `z`, `x` order.
fn columns_around(game: &Game, pos: ColumnPos) -> Option<[Arc<Column>; 9]> {
    let world = &game.client().world;
    let mut around = Vec::with_capacity(9);
    for i in 0..9 {
        around.push(Arc::clone(world.column(pos.offset(i % 3 - 1, i / 3 - 1))?));
    }
    around.try_into().ok()
}

/// All sections of the middle column, each with its neighbours.
fn gather(
    middle: ColumnPos,
    around: &[Arc<Column>; 9],
    tints: &Arc<BiomeTints>,
) -> impl Iterator<Item = Neighbourhood> {
    (0..SECTIONS_PER_COLUMN).map(move |i| {
        Neighbourhood::gather(middle.section(i), |at| {
            let i = at.index_in_column()?;
            let pos = at.column();
            let column = &around[((pos.z - middle.z + 1) * 3 + pos.x - middle.x + 1) as usize];
            Some((
                Arc::clone(&column.sections[i]),
                Arc::clone(&column.light[i]),
            ))
        })
        .with_biomes(
            std::array::from_fn(|i| Arc::clone(around[i].biomes())),
            Arc::clone(tints),
        )
    })
}

/// The median over all sections that have faces, one at a time on this thread.
fn time_meshing(sections: &[Neighbourhood], blocks: &BlockRegistry, record: &mut Record) {
    let mut scratch = Scratch::default();
    let mut mesh = SectionMesh::default();
    let mut times = Vec::with_capacity(sections.len());
    // The first round only warms up.
    for round in 0..2 {
        for around in sections {
            let started = Instant::now();
            mesh_section(around, blocks, &mut scratch, &mut mesh);
            let took = started.elapsed();
            if round == 1 && !mesh.is_empty() {
                times.push(took.as_secs_f64() * 1.0e6);
            }
        }
    }
    if !times.is_empty() {
        record
            .info
            .insert("meshed sections timed".into(), times.len().to_string());
        record
            .values
            .insert("mesh_section_median_us".into(), percentile(&mut times, 50));
    }
}

/// The median of making and lighting the columns along the flight, each once and one at a time:
/// those next to each place in `path`, so that sea, mountains and plains are all in it.
fn time_columns(content: Arc<Content>, path: &[ColumnPos], record: &mut Record) -> Result<()> {
    let generator = TerrainGenerator::new(SEED, Arc::clone(&content))?;
    let around = |center: ColumnPos| (0..9).map(move |i| center.offset(i % 3 - 1, i / 3 - 1));
    let mut made = HashMap::new();
    let mut generating = Vec::new();
    for pos in path.iter().copied().flat_map(around) {
        if made.contains_key(&pos) {
            continue;
        }
        let started = Instant::now();
        let column = generator.generate(pos);
        generating.push((pos, ms(started.elapsed())));
        made.insert(pos, column);
    }

    let mut lighting = Vec::with_capacity(generating.len());
    let mut whole = Vec::with_capacity(generating.len());
    for (pos, generated) in generating {
        // Neighbours that are not next to the flight. The generator would have to make them for
        // their own sake.
        for pos in around(pos) {
            made.entry(pos).or_insert_with(|| generator.generate(pos));
        }
        let columns: Vec<_> = around(pos).map(|pos| &made[&pos]).collect();
        let columns = columns.try_into().expect("there are nine");
        let started = Instant::now();
        std::hint::black_box(light_column(&columns, &content.blocks));
        let lit = ms(started.elapsed());
        lighting.push(lit);
        whole.push(generated + lit);
    }
    record.info.insert(
        "columns".into(),
        format!("{} along the flight; preliminary: no features", whole.len()),
    );
    for (name, value) in [
        ("column_median_ms", percentile(&mut whole, 50)),
        ("light_column_median_ms", percentile(&mut lighting, 50)),
        ("light_column_max_ms", percentile(&mut lighting, 100)),
    ] {
        record.values.insert(name.into(), value);
    }
    Ok(())
}

/// Quads of real terrain, as meshed and with what AO and light cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Merging {
    /// As the mesher made them.
    meshed: u64,
    /// Split into faces and merged again, with AO and light.
    full: u64,
    /// The same without either.
    plain: u64,
    /// With light but without AO.
    light_only: u64,
    /// With AO but without light.
    ao_only: u64,
}

/// The quads that would be left if `simplify` took something out of what must be equal to merge.
/// Splits the mesh into single faces and merges them again, along `u` first. The same way as in
/// `outcrop-mesh/benches/mesh.rs`.
fn remerged(mesh: &SectionMesh, simplify: impl Fn(&mut QuadFields)) -> u64 {
    let layers = [&mesh.opaque, &mesh.cutout, &mesh.translucent];
    let mut slices = HashMap::<_, Vec<Option<Quad>>>::new();
    for (layer, quads) in layers.into_iter().enumerate() {
        for quad in quads.iter().flatten() {
            let Some(mut fields) = quad.fields() else {
                continue;
            };
            let [u, v] = layout::AXES[fields.face.index()].map(|axis| axis as usize);
            let normal = fields.block[fields.face.axis() as usize];
            let first = fields.block[v] as usize * 32 + fields.block[u] as usize;
            let (width, height) = (fields.width as usize, fields.height as usize);
            simplify(&mut fields);
            (fields.block, fields.width, fields.height) = ([0; 3], 1, 1);
            let faces = slices
                .entry((layer, fields.face, normal))
                .or_insert_with(|| vec![None; 32 * 32]);
            for i in 0..height {
                faces[first + i * 32..][..width].fill(Some(Quad::new(&fields)));
            }
        }
    }
    let mut count = 0;
    for faces in slices.values_mut() {
        for i in 0..faces.len() {
            let Some(face) = faces[i] else { continue };
            count += 1;
            let row_end = (i / 32 + 1) * 32;
            let same = |f: &&Option<Quad>| **f == Some(face);
            let width = faces[i..row_end].iter().take_while(same).count();
            let mut start = i;
            while start < faces.len() && faces[start..][..width].iter().all(|f| *f == Some(face)) {
                faces[start..][..width].fill(None);
                start += 32;
            }
        }
    }
    count
}

impl Merging {
    fn add(&mut self, other: Self) {
        self.meshed += other.meshed;
        self.full += other.full;
        self.plain += other.plain;
        self.light_only += other.light_only;
        self.ao_only += other.ao_only;
    }

    fn of(mesh: &SectionMesh) -> Self {
        Self {
            meshed: mesh.quad_count() as u64,
            full: remerged(mesh, |_| ()),
            plain: remerged(mesh, |fields| {
                fields.ao = [3; 4];
                fields.light = [Light::DARK; 4];
            }),
            light_only: remerged(mesh, |fields| fields.ao = [3; 4]),
            ao_only: remerged(mesh, |fields| fields.light = [Light::DARK; 4]),
        }
    }

    /// Meshes the sections on all cores and adds them up.
    fn measure(sections: &[Neighbourhood], blocks: &BlockRegistry) -> Result<Self> {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let share = sections.len().div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            let parts: Vec<_> = (sections.chunks(share))
                .map(|part| {
                    scope.spawn(move || {
                        let mut scratch = Scratch::default();
                        let mut mesh = SectionMesh::default();
                        let mut sum = Self::default();
                        for around in part {
                            mesh_section(around, blocks, &mut scratch, &mut mesh);
                            sum.add(Self::of(&mesh));
                        }
                        sum
                    })
                })
                .collect();
            let mut sum = Self::default();
            for part in parts {
                let Ok(part) = part.join() else {
                    bail!("counting quads failed");
                };
                sum.add(part);
            }
            Ok(sum)
        })
    }

    fn record(self, record: &mut Record) {
        record
            .counters
            .insert("terrain_quads_meshed".into(), self.meshed);
        record
            .counters
            .insert("terrain_quads_with_ao_and_light".into(), self.full);
        record
            .counters
            .insert("terrain_quads_without".into(), self.plain);
        record
            .counters
            .insert("terrain_quads_with_light_only".into(), self.light_only);
        record
            .counters
            .insert("terrain_quads_with_ao_only".into(), self.ao_only);
        if self.plain > 0 {
            let ratio = |quads: u64| quads as f64 / self.plain as f64;
            for (name, quads) in [
                ("quad_ratio", self.full),
                ("quad_ratio_light_only", self.light_only),
                ("quad_ratio_ao_only", self.ao_only),
            ] {
                record.values.insert(name.into(), ratio(quads));
            }
        }
    }
}

/// Every surrounded column seen on the way, once.
#[derive(Default)]
struct Survey {
    seen: HashSet<ColumnPos>,
    waiting: Vec<Neighbourhood>,
    merging: Merging,
}

/// Sections to collect before they are counted, which limits what is kept alive.
const BATCH: usize = 4000;

impl Survey {
    fn look(&mut self, game: &Game) {
        let center = BlockPos::containing(game.client().player.position).column();
        for pos in game.client().view().sent(center) {
            if !self.seen.contains(&pos)
                && let Some(around) = columns_around(game, pos)
            {
                self.seen.insert(pos);
                self.waiting
                    .extend(gather(pos, &around, game.content().biomes.tints()));
            }
        }
    }

    fn count(&mut self, blocks: &BlockRegistry) -> Result<()> {
        self.merging.add(Merging::measure(&self.waiting, blocks)?);
        self.waiting.clear();
        Ok(())
    }
}

/// FNV-1a, to tell whether two runs counted the same in every frame.
struct Digest(u64);

impl Digest {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn add(&mut self, values: &[u64]) {
        for byte in values.iter().flat_map(|value| value.to_le_bytes()) {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

fn flight_counts(packs: &[PathBuf], record: &mut Record) -> Result<()> {
    let gpu = Gpu::headless()?;
    let content = Content::load(packs)?;
    let mut run = Run::open(&gpu, packs, VIEW, SIZE, Timing::Stepped)?;
    run.start_flight()?;

    let mut digest = Digest::new();
    let mut survey = Survey::default();
    survey.look(&run.game);
    let mut sums = [0_u64; 4];
    let mut peaks = [0_u64; 4];
    let mut failed = None;
    run.fly(|game, _, n| {
        let terrain = game.terrain_stats();
        let each = [
            terrain.uploaded,
            terrain.draws as u64,
            terrain.drawn_quads,
            terrain.visible_sections as u64,
        ];
        for ((sum, peak), value) in sums.iter_mut().zip(&mut peaks).zip(each) {
            *sum += value;
            *peak = (*peak).max(value);
        }
        digest.add(&each);
        digest.add(&[
            terrain.quads,
            terrain.sections as u64,
            game.client().world.stats().columns as u64,
        ]);
        if (n + 1) % RATE as usize == 0 {
            survey.look(game);
            if survey.waiting.len() >= BATCH && failed.is_none() {
                failed = survey.count(&content.blocks).err();
            }
        }
    })?;
    if let Some(error) = failed {
        return Err(error);
    }
    survey.count(&content.blocks)?;

    let frames = flight_frames() as u64;
    let end = run.game.terrain_stats();
    let [uploaded, draws, drawn, visible] = sums;
    for (name, value) in [
        ("frames", frames),
        ("every_frame_digest", digest.0),
        ("uploaded_bytes_total", uploaded),
        ("uploaded_bytes_frame_peak", peaks[0]),
        ("draws_total", draws),
        ("draws_frame_peak", peaks[1]),
        ("drawn_quads_total", drawn),
        ("drawn_quads_frame_peak", peaks[2]),
        ("visible_sections_frame_peak", peaks[3]),
        ("visible_sections_total", visible),
        ("quads_on_gpu_at_end", end.quads),
        ("sections_on_gpu_at_end", end.sections as u64),
        ("quad_buffer_bytes", end.buffer_bytes),
        ("surveyed_columns", survey.seen.len() as u64),
    ] {
        record.counters.insert(name.into(), value);
    }
    let frames = frames as f64;
    for (name, sum) in [
        ("uploaded_bytes_per_frame", uploaded),
        ("draws_per_frame", draws),
        ("drawn_quads_per_frame", drawn),
    ] {
        record.values.insert(name.into(), sum as f64 / frames);
    }
    survey.merging.record(record);
    run.close()
}

/// The places of the small scene: eyes on the coast, on bare rock and between walls.
const PLACES: [(f64, f64, f64, f32, f32); 3] = [
    (-20.0, 80.0, -245.0, 35.0, -6.0),
    (-900.0, 150.0, -420.0, -50.0, 2.0),
    (1250.0, 130.0, 1300.0, 300.0, -8.0),
];

/// Counts that depend neither on time nor on the number of cores: all are taken once everything
/// is there. What is still there from the place before depends only on the order of the places.
fn small_counts(packs: &[PathBuf], record: &mut Record) -> Result<()> {
    let gpu = Gpu::headless()?;
    let content = Content::load(packs)?;
    let mut run = Run::open(&gpu, packs, 4, (320, 180), Timing::Stepped)?;
    run.wait_loaded()?;
    let mut merging = Merging::default();
    for (n, &(x, y, z, yaw, pitch)) in PLACES.iter().enumerate() {
        run.teleport(DVec3::new(x, y, z), yaw, pitch);
        let uploaded = run.wait_loaded()?;
        // The counted frame is one that walks. How many frames loading took depends on the number
        // of cores, and so would whether the last of them fell into a rest.
        run.game.end_culling_rest();
        run.frame()?;
        let terrain = run.game.terrain_stats();
        ensure!(
            terrain.walked && run.game.is_loaded(),
            "place {n} is not counted with culling: {terrain:?}"
        );
        let columns = run.game.client().world.stats().columns;
        for (name, value) in [
            ("columns", columns as u64),
            ("sections", terrain.sections as u64),
            ("quads", terrain.quads),
            ("uploaded_bytes", uploaded),
            ("visible_sections", terrain.visible_sections as u64),
            ("draws", terrain.draws as u64),
            ("drawn_quads", terrain.drawn_quads),
        ] {
            record.counters.insert(format!("place{n}_{name}"), value);
        }
        let mut survey = Survey::default();
        survey.look(&run.game);
        survey.count(&content.blocks)?;
        merging.add(survey.merging);
    }
    merging.record(record);
    record.values.clear();
    run.close()
}

/// Ticks measured, per transport and kind.
const IDLE_TICKS: usize = 2000;
const BORDER_TICKS: u32 = 400;

/// Where PR-501 puts its mobs: around the player at `(0, 100, 0)`, all within the view.
fn spawn_mobs(_sim: &mut Sim, count: u32) -> Result<()> {
    ensure!(count == 0, "there are no mobs before PR-501");
    Ok(())
}

fn ticks(packs: &[PathBuf], mobs: u32, record: &mut Record) -> Result<()> {
    let view = ViewDistance::new(VIEW);
    let columns = view.sent(ColumnPos::default()).count();
    for (name, transport) in [
        ("local", TransportKind::Local),
        ("serialized", TransportKind::Serialized),
    ] {
        let content = Content::load(packs)?;
        let generator = TerrainGenerator::new(SEED, Arc::clone(&content))?;
        let jobs = Arc::new(JobPool::new(JobPool::default_threads())?);
        let mut config = ServerConfig::new(SEED, content, Arc::new(generator), jobs);
        config.transport = transport;
        let mut sim = Sim::new(config)?;
        let mut client = sim.connect();
        client.send(ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            name: "bench".into(),
            view_distance: view.requested(),
        })?;
        let started = Instant::now();
        let mut here = 0;
        while here < columns {
            sim.tick();
            here += drain(&mut *client)?;
            ensure!(
                started.elapsed() < PATIENCE,
                "only {here} of {columns} columns"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        spawn_mobs(&mut sim, mobs)?;

        let mut idle = Vec::with_capacity(IDLE_TICKS);
        for _ in 0..IDLE_TICKS {
            let start = Instant::now();
            sim.tick();
            idle.push(start.elapsed().as_secs_f64() * 1.0e6);
            drain(&mut *client)?;
        }
        // A column border every tick, twelve times as fast as anyone flies.
        let mut border = Vec::with_capacity(BORDER_TICKS as usize);
        for seq in 1..=BORDER_TICKS {
            client.send(ClientMsg::Move(MoveInput {
                seq,
                position: DVec3::new(f64::from(seq) * 32.0, 100.0, 0.0),
                velocity: Vec3::ZERO,
                yaw: 0.0,
                pitch: 0.0,
                on_ground: false,
                sneaking: false,
                flying: true,
            }))?;
            let start = Instant::now();
            sim.tick();
            border.push(start.elapsed().as_secs_f64() * 1.0e6);
            drain(&mut *client)?;
            // Leaves the workers time, so that the ticks have columns to take in.
            std::thread::sleep(Duration::from_millis(2));
        }
        sim.stop()?;
        for (kind, mut times) in [("idle", idle), ("border", border)] {
            for (what, percent) in [("p50", 50), ("p99", 99), ("max", 100)] {
                let value = percentile(&mut times, percent);
                record
                    .values
                    .insert(format!("tick_{kind}_{name}_{what}_us"), value);
                // The worst of the four is what the budget is about.
                if mobs > 0 && what == "p99" {
                    let key = format!("tick_{mobs}_mobs_p99_ms");
                    let worst = record.values.entry(key).or_insert(0.0);
                    *worst = worst.max(value / 1.0e3);
                }
            }
        }
        record
            .counters
            .insert(format!("columns_{name}"), here as u64);
    }
    record.counters.insert("mobs".into(), mobs.into());
    Ok(())
}

/// Reads everything there is, and counts the columns.
fn drain(client: &mut dyn ClientTransport) -> Result<usize> {
    let mut columns = 0;
    while let Some(msg) = client.try_recv()? {
        columns += usize::from(matches!(msg, ServerMsg::ColumnLoaded(_)));
    }
    Ok(columns)
}

#[cfg(test)]
mod tests {
    use outcrop_content::TextureId;
    use outcrop_types::Direction;

    use super::*;

    #[test]
    fn percentiles_are_nearest_ranks() {
        let mut values: Vec<f64> = (1..=200).rev().map(f64::from).collect();
        assert_eq!(percentile(&mut values, 50), 100.0);
        assert_eq!(percentile(&mut values, 99), 198.0);
        assert_eq!(percentile(&mut values, 100), 200.0);
        assert_eq!(percentile(&mut [3.0], 1), 3.0);
        assert!(percentile(&mut [], 50).is_nan());
    }

    #[test]
    fn the_path_takes_forty_seconds() {
        assert_eq!(flight_frames(), 40 * RATE as usize);
    }

    /// Two faces side by side merge only if all that they are merged by is equal.
    #[test]
    fn what_keeps_faces_apart_is_counted() {
        let quad = |x, ao: u8, light: Light, texture| {
            Quad::new(&QuadFields {
                face: Direction::Up,
                block: [x, 0, 0],
                width: 1,
                height: 1,
                texture: TextureId(texture),
                tint: 0,
                ao: [ao; 4],
                light: [light; 4],
            })
        };
        let merging = |a, b| {
            let mut mesh = SectionMesh::default();
            mesh.opaque[Direction::Up.index()] = vec![a, b];
            let Merging {
                meshed,
                full,
                plain,
                light_only,
                ao_only,
            } = Merging::of(&mesh);
            assert_eq!(meshed, 2);
            (full, plain, light_only, ao_only)
        };
        let (open, sky, dark) = (3, Light::FULL_SKY, Light::DARK);
        let first = quad(0, open, sky, 1);
        assert_eq!(merging(first, quad(1, open, sky, 1)), (1, 1, 1, 1));
        assert_eq!(merging(first, quad(1, 1, sky, 1)), (2, 1, 1, 2));
        assert_eq!(merging(first, quad(1, open, dark, 1)), (2, 1, 2, 1));
        assert_eq!(merging(first, quad(1, open, sky, 2)), (2, 2, 2, 2));
        // Not side by side.
        assert_eq!(merging(first, quad(2, open, sky, 1)), (2, 2, 2, 2));
    }

    #[test]
    fn every_value_of_a_frame_changes_the_digest() {
        let of = |values: &[u64]| {
            let mut digest = Digest::new();
            digest.add(values);
            digest.0
        };
        assert_eq!(of(&[1, 2]), of(&[1, 2]));
        assert_ne!(of(&[1, 2]), of(&[2, 1]));
        assert_ne!(of(&[1, 2]), of(&[1, 3]));
    }
}
