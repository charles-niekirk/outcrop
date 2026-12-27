//! The running game: server, client and renderer, advanced one frame at a time.
//!
//! The window, scripts and benchmarks all call [`Game::frame`], so they all measure and show the
//! same thing. The game never asks what time it is: the caller says how much has passed.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Error, Result, ensure};
use glam::Vec3;
use outcrop_client::{Action, ActionState, Client, Player, ViewDistance};
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_protocol::{ColumnGenerator, WorldStore};
use outcrop_render::{
    Camera, CullingView, Fog, FrameInput, FrameStats, Gpu, OverlayInput, Renderer, Sky, SkyInput,
    Terrain, TerrainStats, wgpu,
};
use outcrop_save::RedbStore;
use outcrop_sim::{ServerConfig, TransportKind};
use outcrop_types::{DAY_TICKS, TICK_SECONDS, WorldTime};
use outcrop_worldgen::TerrainGenerator;

use crate::{
    host::{Host, Timing},
    overlay::Overlay,
};

const FOV_Y: f32 = 70.0;

/// How long a frame may take in what the server has sent. A column takes some 5 µs, or 60 µs if
/// it has to be decoded.
const MESSAGE_BUDGET: Duration = Duration::from_micros(500);

/// Bytes of quads for the GPU per frame. Twice what any frame of a fast flight at view distance
/// 16 had to upload, so it only ever limits a burst.
const UPLOAD_BUDGET: u64 = 1 << 20;

/// What the screen shows until the server has said what time it is: a dark grey, in linear RGB.
const UNKNOWN_SKY: Vec3 = Vec3::splat(0.012);

/// What to play.
pub struct Setup {
    pub packs: Vec<PathBuf>,
    pub content: Arc<Content>,
    pub seed: u64,
    /// Made with `seed`.
    pub generator: Arc<dyn ColumnGenerator>,
    pub view: ViewDistance,
    pub transport: TransportKind,
    pub timing: Timing,
    /// What time a new world starts at. `None` for sunrise.
    pub start_time: Option<WorldTime>,
    /// `None` keeps nothing. See [`Setup::keep_in`].
    pub store: Option<Box<dyn WorldStore>>,
}

impl Setup {
    /// A live game with the local transport, in a world that is not kept.
    pub fn new(packs: Vec<PathBuf>, seed: u64, view: ViewDistance) -> Result<Self> {
        let content = Content::load(&packs)?;
        Ok(Self {
            generator: Arc::new(TerrainGenerator::new(seed, Arc::clone(&content))?),
            packs,
            content,
            seed,
            view,
            transport: TransportKind::Local,
            timing: Timing::Live,
            start_time: None,
            store: None,
        })
    }

    /// Keeps the world in the folder `dir`. A world that is there already is taken up again,
    /// with its own seed, which `asked` has to agree with if a seed was asked for. A new one is
    /// made with `asked`, or with the seed of this setup.
    pub fn keep_in(&mut self, dir: &Path, asked: Option<u64>) -> Result<()> {
        let cannot = || format!("cannot open the world in {}", dir.display());
        let mut store = RedbStore::open(dir, &self.content).with_context(cannot)?;
        let stored = store
            .load_meta()
            .with_context(cannot)?
            .map(|meta| meta.seed);
        if let (Some(stored), Some(asked)) = (stored, asked) {
            ensure!(
                stored == asked,
                "the world in {} has seed {stored}: leave out --seed, or give another folder \
                 with --world",
                dir.display()
            );
        }
        let seed = stored.or(asked).unwrap_or(self.seed);
        if seed != self.seed {
            self.seed = seed;
            self.generator = Arc::new(TerrainGenerator::new(seed, Arc::clone(&self.content))?);
        }
        tracing::info!(folder = %dir.display(), "the world is kept");
        self.store = Some(Box::new(store));
        Ok(())
    }
}

/// Dropping it does the same as [`Self::close`], but only logs errors.
pub struct Game {
    // In the order in which they have to go: the pool waits for its jobs, so those who own jobs
    // cancel them first.
    client: Client,
    host: Host,
    jobs: Arc<JobPool>,
    renderer: Renderer,
    timing: Timing,
    /// Seconds until the next tick.
    until_tick: f64,
    fog: Fog,
    overlay: Overlay,
}

/// What a frame cost.
#[derive(Clone, Debug)]
pub struct FrameReport {
    /// Time on this thread from taking input to handing the frame to the GPU.
    pub cpu: Duration,
    /// Of that, reading what the server has sent, and in a [`Timing::Stepped`] game the server.
    pub messages: Duration,
    /// Taking in finished meshes and starting new ones.
    pub meshing: Duration,
    /// Its `cpu` is the rest, but for a little.
    pub render: FrameStats,
}

impl Game {
    /// Opens a new world, which then appears over the next frames. `format` and `size` are those
    /// of the targets to draw to.
    pub fn open(
        gpu: &Gpu,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        setup: Setup,
    ) -> Result<Self> {
        let Setup {
            packs,
            content,
            seed,
            generator,
            view,
            transport,
            timing,
            start_time,
            store,
        } = setup;
        let mut renderer = Renderer::new(gpu, format, size);
        let mut terrain = Terrain::new(&renderer.setup(), &content, &packs)?;
        terrain.set_upload_budget(UPLOAD_BUDGET);
        let translucent = terrain.translucent(&renderer.setup());
        renderer.add(terrain);
        renderer.add(translucent);
        renderer.add(Sky::new(&renderer.setup()));

        let jobs = Arc::new(JobPool::new(JobPool::default_threads())?);
        let config = ServerConfig {
            transport,
            store,
            new_world_time: start_time.unwrap_or_default(),
            ..ServerConfig::new(seed, Arc::clone(&content), generator, Arc::clone(&jobs))
        };
        let mut host = Host::start(config, timing)?;
        let client = Client::join(host.connect(), content, Arc::clone(&jobs), view)?;
        Ok(Self {
            client,
            host,
            jobs,
            renderer,
            timing,
            until_tick: 0.0,
            fog: view.fog(),
            overlay: Overlay::new(view),
        })
    }

    pub fn resize(&mut self, size: (u32, u32)) {
        self.renderer.resize(size);
    }

    /// Advances the game by `dt` seconds and draws it to `target`. Never waits for the server or
    /// the workers, unless the game is [`Timing::Stepped`]. `scale` is that of the window, for
    /// the overlay.
    ///
    /// # Errors
    /// If the server is gone, with its reason if it gave one.
    pub fn frame(
        &mut self,
        target: &wgpu::TextureView,
        actions: &ActionState,
        dt: f64,
        scale: f32,
    ) -> Result<FrameReport> {
        let started = Instant::now();
        if actions.pressed(Action::ToggleOverlay) {
            self.overlay.visible ^= true;
            if !self.overlay.visible {
                // A view that hides most of the world must not stay on with nothing to say so.
                terrain(&mut self.renderer).set_culling_view(CullingView::On);
            }
        }
        // Only while the overlay says what it does, so that one stray press changes nothing.
        if self.overlay.visible && actions.pressed(Action::CullingView) {
            let terrain = terrain(&mut self.renderer);
            terrain.set_culling_view(terrain.culling_view().next());
        }
        if self.overlay.visible && actions.pressed(Action::NextTimeOfDay) {
            self.skip_to_next_quarter_of_the_day();
        }
        self.client.steer(actions, dt);
        self.client.advance_time(dt);
        self.until_tick -= dt;
        // Not zero, because three frames of a sixtieth do not quite add up to a twentieth.
        while self.until_tick < 1.0e-6 {
            self.until_tick += TICK_SECONDS;
            self.client.send_move()?;
            self.host.tick();
        }

        let aspect = self.renderer.aspect();
        let terrain = terrain(&mut self.renderer);
        let budget = (self.timing == Timing::Live).then_some(MESSAGE_BUDGET);
        self.client.receive(terrain, budget).map_err(|error| {
            let error = Error::new(error);
            match self.client.farewell() {
                Some(reason) => error.context(reason.to_owned()),
                None => error,
            }
        })?;
        let received = Instant::now();
        let camera = camera(&self.client.player, aspect);
        match self.timing {
            Timing::Live => self.client.mesh(&camera, terrain),
            Timing::Stepped => {
                self.client.world.start_meshes(&camera);
                self.client.world.wait_for_meshes(terrain);
            }
        }

        terrain.set_eye_in_rock(self.client.world.eye_in_rock(&camera));
        let meshed = Instant::now();
        let mut input = FrameInput {
            fog: self.fog,
            fluid: self.client.world.fluid_around(&camera),
            ..FrameInput::new(camera)
        };
        let time =
            (self.client.has_joined()).then(|| (self.client.day_fraction(), self.client.time()));
        show_time(&mut input, time);
        if self.overlay.visible {
            let terrain = terrain.stats();
            let text = (self.overlay).describe(&self.client, &terrain, self.host.stats(), dt);
            input.overlay = Some(OverlayInput { scale, text });
        }
        let render = self.renderer.render(target, &input);
        Ok(FrameReport {
            cpu: started.elapsed(),
            messages: received - started,
            meshing: meshed - received,
            render,
        })
    }

    /// To the next of sunrise, noon, sunset and midnight. For looking at them.
    fn skip_to_next_quarter_of_the_day(&mut self) {
        let quarter = DAY_TICKS / 4;
        let next = WorldTime((self.client.time().0 / quarter + 1).saturating_mul(quarter));
        if let Err(error) = self.client.set_time(next) {
            tracing::warn!("the time cannot be set: {error}");
        }
    }

    /// Whether everything within the view distance was on the screen in the last frame.
    pub fn is_loaded(&mut self) -> bool {
        self.terrain_stats().waiting == 0 && self.client.is_loaded()
    }

    pub fn terrain_stats(&mut self) -> TerrainStats {
        terrain(&mut self.renderer).stats()
    }

    /// See [`Terrain::end_rest`].
    pub fn end_culling_rest(&mut self) {
        terrain(&mut self.renderer).end_rest();
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn client_mut(&mut self) -> &mut Client {
        &mut self.client
    }

    /// Asks for GPU times in [`FrameReport::render`]. Frames with the overlay have them anyway.
    pub fn time_gpu(&mut self, on: bool) {
        self.renderer.set_gpu_timing(on);
    }

    pub fn show_overlay(&mut self, on: bool) {
        self.overlay.visible = on;
    }

    /// Leaves the world. Waits for the server to save, and for jobs that are running, but not
    /// for those in the queue.
    pub fn close(self) -> Result<()> {
        let Self {
            client, host, jobs, ..
        } = self;
        client.leave();
        let stopped = host.stop();
        jobs.shutdown();
        stopped
    }
}

/// Puts the sky of this moment into `input`: the fraction of the day and the world's time, as the
/// client has them. Before the server has said, the screen is a neutral dark instead, so that a
/// world that was left at night does not open with a bright blue one.
fn show_time(input: &mut FrameInput<'_>, time: Option<(f32, WorldTime)>) {
    match time {
        Some((fraction, time)) => {
            input.time_of_day = fraction;
            input.sky = Some(SkyInput::at(time));
        }
        None => input.fog.colour = UNKNOWN_SKY,
    }
}

fn camera(player: &Player, aspect: f32) -> Camera {
    Camera {
        position: player.eye(),
        yaw: player.yaw,
        pitch: player.pitch,
        fov_y: FOV_Y.to_radians(),
        aspect,
    }
}

fn terrain(renderer: &mut Renderer) -> &mut Terrain {
    renderer.pass_mut().expect("`open` added it")
}

#[cfg(test)]
mod tests {
    use outcrop_render::{Offscreen, testing};
    use outcrop_types::TICKS_PER_SECOND;

    use super::*;
    use crate::assets;

    const SIZE: (u32, u32) = (64, 64);

    #[test]
    fn the_screen_is_dark_until_the_time_is_known() {
        let camera = camera(&Player::default(), 1.0);
        let mut unknown = FrameInput::new(camera);
        show_time(&mut unknown, None);
        assert!(unknown.sky.is_none());
        assert_eq!(unknown.fog.colour, UNKNOWN_SKY);
        let mut known = FrameInput::new(camera);
        show_time(&mut known, Some((0.75, WorldTime(18_000))));
        assert_eq!(known.time_of_day, 0.75);
        assert_eq!(known.sky, Some(SkyInput::at(WorldTime(18_000))));
    }

    /// Frames until one fails.
    fn error(game: &mut Game, target: &Offscreen) -> String {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            match game.frame(target.view(), &ActionState::default(), 0.05, 1.0) {
                Ok(_) => std::thread::sleep(Duration::from_millis(1)),
                Err(error) => return format!("{error:#}"),
            }
        }
        panic!("the game goes on without a server");
    }

    #[test]
    fn the_culling_view_only_changes_while_the_overlay_says_so() {
        let Some(gpu) = testing::gpu() else { return };
        let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
        let packs = assets::packs(None).unwrap();
        let setup = Setup::new(packs, 1, ViewDistance::new(2)).unwrap();
        let mut game = Game::open(&gpu, Offscreen::FORMAT, SIZE, setup).unwrap();
        let mut press = |action| {
            let mut actions = ActionState::default();
            actions.press(action);
            game.frame(target.view(), &actions, 0.0, 1.0).unwrap();
            terrain(&mut game.renderer).culling_view()
        };
        assert_eq!(press(Action::CullingView), CullingView::On);
        assert_eq!(press(Action::ToggleOverlay), CullingView::On);
        assert_eq!(press(Action::CullingView), CullingView::ShowCulled);
        assert_eq!(press(Action::CullingView), CullingView::Off);
        assert_eq!(press(Action::ToggleOverlay), CullingView::On);
        assert_eq!(press(Action::CullingView), CullingView::On);
    }

    /// A stepped game in which everything in view is there.
    fn loaded(gpu: &Gpu, target: &Offscreen, transport: TransportKind) -> Game {
        let packs = assets::packs(None).unwrap();
        let mut setup = Setup::new(packs, 1, ViewDistance::new(2)).unwrap();
        setup.timing = Timing::Stepped;
        setup.transport = transport;
        let mut game = Game::open(gpu, Offscreen::FORMAT, SIZE, setup).unwrap();
        while !game.is_loaded() {
            game.frame(target.view(), &ActionState::default(), TICK_SECONDS, 1.0)
                .unwrap();
        }
        game
    }

    /// A whole day, a second of it a frame: the sun goes round, and nothing is meshed or sent to
    /// the GPU again.
    #[test]
    fn a_day_passes_without_a_single_new_mesh() {
        let Some(gpu) = testing::gpu() else { return };
        let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
        let ticks = u64::from(TICKS_PER_SECOND);
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let mut game = loaded(&gpu, &target, transport);
            let meshed = game.client.world.stats().meshed;
            let quads = game.terrain_stats().quads;
            assert!(meshed > 0 && quads > 0);
            // The server says the time once a second, so frames of a second have to end where its
            // seconds do. Otherwise the client's clock is behind by however far into one the
            // loading happened to end, which goes by the machine.
            while !game.client.time().0.is_multiple_of(ticks) {
                game.frame(target.view(), &ActionState::default(), TICK_SECONDS, 1.0)
                    .unwrap();
            }
            let start = game.client.time().0;
            for frame in 0..DAY_TICKS / ticks {
                game.frame(target.view(), &ActionState::default(), 1.0, 1.0)
                    .unwrap();
                // As a window or a script would: frames nothing waits for pile up in memory
                // where the GPU is slower than the loop, until there is none left.
                gpu.device
                    .poll(wgpu::PollType::wait_indefinitely())
                    .unwrap();
                let terrain = game.terrain_stats();
                let now = game.client.world.stats().meshed;
                let state = (now, terrain.uploaded, terrain.quads);
                assert_eq!(state, (meshed, 0, quads), "{transport:?}, frame {frame}");
            }
            // The client's clock kept up with the server's.
            let passed = game.client.time().0 - start;
            assert!(passed.abs_diff(DAY_TICKS) < 5, "{passed}");
            game.close().unwrap();
        }
    }

    #[test]
    fn a_key_skips_through_the_day_while_the_overlay_shows() {
        let Some(gpu) = testing::gpu() else { return };
        let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
        let mut game = loaded(&gpu, &target, TransportKind::Local);
        let mut press = |actions: &[Action]| {
            let mut state = ActionState::default();
            for action in actions {
                state.press(*action);
            }
            game.frame(target.view(), &state, 0.0, 1.0).unwrap();
            // The answer comes within a tick.
            for _ in 0..3 {
                game.frame(target.view(), &ActionState::default(), TICK_SECONDS, 1.0)
                    .unwrap();
            }
            game.client.time().tick_of_day()
        };
        // Not without the overlay: only a few ticks have passed since sunrise.
        assert!(press(&[Action::NextTimeOfDay]) < 1000);
        press(&[Action::ToggleOverlay]);
        for quarter in [6_000, 12_000, 18_000, 0, 6_000] {
            let now = press(&[Action::NextTimeOfDay]);
            assert!(
                now.abs_diff(quarter) < 10,
                "{now} instead of just after {quarter}"
            );
        }
        game.close().unwrap();
    }

    #[test]
    fn a_game_whose_server_is_gone_says_why() {
        let Some(gpu) = testing::gpu() else { return };
        let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let open = || {
                let packs = assets::packs(None).unwrap();
                let mut setup = Setup::new(packs, 1, ViewDistance::new(2)).unwrap();
                setup.transport = transport;
                Game::open(&gpu, Offscreen::FORMAT, SIZE, setup).unwrap()
            };
            let (mut game, other) = (open(), open());
            while !game.client.has_joined() {
                game.frame(target.view(), &ActionState::default(), 0.05, 1.0)
                    .unwrap();
            }
            // The server stops while the player is in the middle of the world.
            std::mem::replace(&mut game.host, other.host)
                .stop()
                .unwrap();
            let text = error(&mut game, &target);
            assert!(text.contains("the server stopped"), "{transport:?}: {text}");
            game.close().unwrap();
        }
    }
}
