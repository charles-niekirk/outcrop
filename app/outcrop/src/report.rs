//! What the frames of a real-time run cost.

use std::time::{Duration, Instant};

use crate::{
    game::{FrameReport, Game},
    overlay::memory,
};

/// Between two looks at the memory and at the edge of the world.
const INTERVAL: Duration = Duration::from_secs(10);
/// What the main thread may take per frame, see the roadmap.
const BUDGET: Duration = Duration::from_millis(3);

/// Collects the costs of each frame, and logs the memory now and then.
pub struct Report {
    started: Instant,
    cpu: Vec<Duration>,
    gpu: Vec<Duration>,
    /// The longest frame, when it was, and what it uploaded.
    longest: Option<(FrameReport, Duration, u64)>,
    next_look: Duration,
    peak_memory: usize,
    /// Of the fog, where the world ended closest: 1 hides everything.
    thinnest_fog: f32,
    /// The edge counts from when the view was full for the first time.
    full: bool,
}

impl Report {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            cpu: Vec::new(),
            gpu: Vec::new(),
            longest: None,
            next_look: Duration::ZERO,
            peak_memory: 0,
            thinnest_fog: 1.0,
            full: false,
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Call after each frame.
    pub fn add(&mut self, game: &mut Game, frame: &FrameReport) {
        let at = self.started.elapsed();
        let stats = game.terrain_stats();
        tracing::trace!(
            "{:.3} s: messages {:.2}, meshing {:.2}, rendering {:.2} with {} KB",
            at.as_secs_f64(),
            ms(frame.messages),
            ms(frame.meshing),
            ms(frame.render.cpu),
            stats.uploaded >> 10,
        );
        self.cpu.push(frame.cpu);
        self.gpu.extend(frame.render.gpu);
        if (self.longest.as_ref()).is_none_or(|(longest, ..)| frame.cpu > longest.cpu) {
            self.longest = Some((frame.clone(), at, stats.uploaded));
        }
        self.full |= game.is_loaded();
        if self.full {
            let fog = game.client().view().fog();
            let amount = (game.client().edge() as f32 - fog.start) / (fog.end - fog.start);
            self.thinnest_fog = self.thinnest_fog.min(amount);
        }
        if at >= self.next_look {
            self.next_look += INTERVAL;
            let memory = memory().unwrap_or_default();
            self.peak_memory = self.peak_memory.max(memory);
            tracing::info!(
                "{:4.0} s: {} MB resident, {} columns, {} k quads in {} MB of buffers, x {:.0} z {:.0}",
                at.as_secs_f32(),
                memory >> 20,
                game.client().world.stats().columns,
                stats.quads / 1000,
                stats.buffer_bytes >> 20,
                game.client().player.position.x,
                game.client().player.position.z,
            );
        }
    }

    pub fn log(mut self) {
        let over = self.cpu.iter().filter(|time| **time > BUDGET).count();
        tracing::info!(
            "{} frames. Main thread: {}, {over} over {BUDGET:?}. GPU: {}",
            self.cpu.len(),
            spread(&mut self.cpu),
            spread(&mut self.gpu),
        );
        if let Some((frame, at, uploaded)) = self.longest {
            tracing::info!(
                "longest frame on the main thread: {:.2} ms at {:.1} s: messages {:.2}, \
                 meshing {:.2}, rendering {:.2} with {} KB uploaded",
                ms(frame.cpu),
                at.as_secs_f32(),
                ms(frame.messages),
                ms(frame.meshing),
                ms(frame.render.cpu),
                uploaded >> 10,
            );
        }
        tracing::info!(
            "at most {} MB resident. Where the world ended, fog hid at least {:.0}%",
            self.peak_memory >> 20,
            self.thinnest_fog.clamp(0.0, 1.0) * 100.0,
        );
    }
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1.0e3
}

fn spread(times: &mut [Duration]) -> String {
    times.sort_unstable();
    let at = |share: f64| {
        let index = (times.len() as f64 * share) as usize;
        let time = times.get(index.min(times.len().saturating_sub(1)));
        ms(time.copied().unwrap_or_default())
    };
    format!(
        "p50 {:.2}, p99 {:.2}, longest {:.2} ms",
        at(0.5),
        at(0.99),
        at(1.0)
    )
}
