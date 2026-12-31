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
use glam::{DVec3, Vec3};
use outcrop_audio::AudioEngine;
use outcrop_client::{Action, ActionState, Client, Controls, Player, Soundscape, ViewDistance};
use outcrop_content::Content;
use outcrop_jobs::JobPool;
use outcrop_physics::{FULL, outline_of};
use outcrop_protocol::{ColumnGenerator, WorldStore};
use outcrop_render::{
    Camera, Cracks, CullingView, Fog, FrameInput, FrameStats, Gpu, Icons, Items, MovingBlocks,
    Outline, OutlineBox, OverlayInput, Renderer, Sky, SkyInput, Terrain, TerrainStats, UiPass,
    wgpu,
};
use outcrop_save::RedbStore;
use outcrop_sim::{ServerConfig, TransportKind};
use outcrop_types::{DAY_TICKS, GameMode, TICK_SECONDS, WorldTime};
use outcrop_ui::{Art, DrawList};
use outcrop_worldgen::TerrainGenerator;

use crate::{
    host::{Host, Timing},
    overlay::Overlay,
};

/// The height of the view in degrees, until [`Game::set_fov`] says otherwise.
const FOV_Y: f32 = 70.0;

/// What a world that is new is called, if nobody says.
pub const NEW_WORLD: &str = "New World";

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
    /// What a new world is called and how it is played. A world that is there keeps its own.
    pub name: String,
    pub mode: GameMode,
    pub view: ViewDistance,
    pub transport: TransportKind,
    pub timing: Timing,
    /// What time a new world starts at. `None` for sunrise.
    pub start_time: Option<WorldTime>,
    /// `None` keeps nothing. See [`Setup::keep_in`].
    pub store: Option<Box<dyn WorldStore>>,
    /// Where `store` keeps the world.
    pub folder: Option<PathBuf>,
}

impl Setup {
    /// A live game with the local transport, in a world that is not kept.
    pub fn new(packs: Vec<PathBuf>, seed: u64, view: ViewDistance) -> Result<Self> {
        let content = Content::load(&packs)?;
        Self::with_content(packs, content, seed, view)
    }

    /// Like [`Self::new`], with content that is loaded already.
    pub fn with_content(
        packs: Vec<PathBuf>,
        content: Arc<Content>,
        seed: u64,
        view: ViewDistance,
    ) -> Result<Self> {
        Ok(Self {
            generator: Arc::new(TerrainGenerator::new(seed, Arc::clone(&content))?),
            name: NEW_WORLD.into(),
            mode: GameMode::Creative,
            packs,
            content,
            seed,
            view,
            transport: TransportKind::Local,
            timing: Timing::Live,
            start_time: None,
            store: None,
            folder: None,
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
        self.folder = Some(dir.to_owned());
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
    /// Seconds that animated textures have run.
    animation: f64,
    fog: Fog,
    overlay: Overlay,
    content: Arc<Content>,
    /// Whether the picture shows what the player points at.
    aim: bool,
    /// Silent until [`Self::set_audio`].
    audio: AudioEngine,
    soundscape: Soundscape,
    /// The height of the view, in degrees.
    fov: f32,
    vantage: Option<Vantage>,
    /// Whether a menu is over the picture.
    covered: bool,
    /// Of items, and the scale of the interface that they are for.
    icons: Option<(u32, Icons)>,
}

/// A view from somewhere above the player, for a picture that nobody plays.
#[derive(Clone, Copy, Debug)]
pub struct Vantage {
    pub rise: f64,
    pub yaw: f32,
    pub pitch: f32,
}

/// What is left of a game that is being left. Closing it takes as long as saving does, so it
/// may be given to another thread.
pub struct Leaving {
    client: Client,
    host: Host,
    jobs: Arc<JobPool>,
}

impl Leaving {
    /// Waits for the server to save, and for jobs that are running, but not for those in the
    /// queue.
    pub fn close(self) -> Result<()> {
        let Self { client, host, jobs } = self;
        client.leave();
        let stopped = host.stop();
        jobs.shutdown();
        stopped
    }
}

/// What a frame cost.
#[derive(Clone, Debug)]
pub struct FrameReport {
    /// Time on this thread from taking input to handing the frame to the GPU.
    pub cpu: Duration,
    /// Of that, reading what the server has sent, and in a [`Timing::Stepped`] game the server.
    pub messages: Duration,
    /// Taking in finished meshes and starting new ones, and what the player does.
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
            name,
            mode,
            view,
            transport,
            timing,
            start_time,
            store,
            folder: _,
        } = setup;
        let mut renderer = Renderer::new(gpu, format, size);
        let mut terrain = Terrain::new(&renderer.setup(), &content, &packs)?;
        terrain.set_upload_budget(UPLOAD_BUDGET);
        let translucent = terrain.translucent(&renderer.setup());
        let moving = terrain.moving(&renderer.setup());
        let items = terrain.items(&renderer.setup(), &content, &packs)?;
        renderer.add(terrain);
        renderer.add(moving);
        renderer.add(items);
        renderer.add(translucent);
        renderer.add(Sky::new(&renderer.setup()));
        let cracks = Cracks::new(&renderer.setup(), Arc::clone(&content), &packs)?;
        renderer.add(cracks);
        let outline = Outline::new(&renderer.setup());
        renderer.add(outline);

        let jobs = Arc::new(JobPool::new(JobPool::default_threads())?);
        let config = ServerConfig {
            transport,
            store,
            new_world_time: start_time.unwrap_or_default(),
            new_world_name: name,
            new_world_mode: mode,
            ..ServerConfig::new(seed, Arc::clone(&content), generator, Arc::clone(&jobs))
        };
        let mut host = Host::start(config, timing)?;
        let client = Client::join(
            host.connect(),
            Arc::clone(&content),
            Arc::clone(&jobs),
            view,
        )?;
        Ok(Self {
            client,
            host,
            jobs,
            renderer,
            timing,
            until_tick: 0.0,
            animation: 0.0,
            fog: view.fog(),
            overlay: Overlay::new(view),
            soundscape: Soundscape::new(Arc::clone(&content)),
            content,
            aim: false,
            audio: AudioEngine::silent(),
            fov: FOV_Y,
            vantage: None,
            covered: false,
            icons: None,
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
        let aspect = self.renderer.aspect();
        let (fov, vantage) = (self.fov, self.vantage);
        let camera = |player: &Player| camera(player, aspect, fov, vantage);
        // Before anything that could make them out of date: an edit of the last frame must not
        // wait for the light that comes after it.
        self.client.world.finish_meshes(terrain(&mut self.renderer));
        self.client.interact(actions, dt)?;
        if self.audio.is_on() {
            (self.soundscape).update(&mut self.client, dt, &mut self.audio);
        } else {
            self.soundscape.rest(&mut self.client);
        }
        if self.timing == Timing::Live && !self.client.world.has_shown_edits() {
            // Now, so that the workers have the rest of the frame to be done in time for it.
            let camera = camera(&self.client.player);
            self.client.world.start_meshes(&camera);
        }
        let acted = Instant::now();
        self.client.advance_time(dt);
        self.until_tick -= dt;
        // Not zero, because three frames of a sixtieth do not quite add up to a twentieth.
        while self.until_tick < 1.0e-6 {
            self.until_tick += TICK_SECONDS;
            self.client.send_move()?;
            self.host.tick();
        }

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
        let camera = camera(&self.client.player);
        match self.timing {
            Timing::Live => self.client.mesh(&camera, terrain),
            Timing::Stepped => {
                self.client.world.start_meshes(&camera);
                self.client.world.wait_for_meshes(terrain);
            }
        }

        terrain.set_eye_in_rock(self.client.world.eye_in_rock(&camera));
        let terrain = terrain.stats();
        let aim = self.aim && !self.covered;
        let target_box = aim.then(|| self.target()).flatten();
        let outline = outline(&mut self.renderer);
        outline.show(target_box);
        outline.show_cross(aim);
        moving(&mut self.renderer).show(self.client.falling());
        items(&mut self.renderer).show(self.client.lying());
        cracks(&mut self.renderer).show(self.client.cracks());
        let meshed = Instant::now();
        self.animation += dt;
        let mut input = FrameInput {
            animation: self.animation,
            fog: self.fog,
            fluid: self.client.world.fluid_around(&camera),
            ..FrameInput::new(camera)
        };
        let time =
            (self.client.has_joined()).then(|| (self.client.day_fraction(), self.client.time()));
        show_time(&mut input, time);
        if self.overlay.visible && !self.covered {
            let text = (self.overlay).describe(&self.client, &terrain, self.host.stats(), dt);
            input.overlay = Some(OverlayInput { scale, text });
        }
        let render = self.renderer.render(target, &input);
        Ok(FrameReport {
            cpu: started.elapsed(),
            messages: received - acted,
            meshing: (acted - started) + (meshed - received),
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

    /// What the player points at.
    fn target(&self) -> Option<OutlineBox> {
        let hit = self.client.target()?;
        let state = self.client.world.block(hit.pos)?;
        let props = self.content.blocks.props(state);
        // What is made of eighths is drawn as they are, and anything else has a box around it.
        let (part, octants) = match props.octants() {
            0 => (outline_of(props), u8::MAX),
            octants => (FULL[0], octants),
        };
        Some(OutlineBox {
            pos: hit.pos,
            min: part.min.as_vec3(),
            size: (part.max - part.min).as_vec3(),
            octants,
        })
    }

    /// Whether everything that the player has changed was on the screen in the last frame. Other
    /// sections may still be on their way.
    pub fn has_shown_edits(&mut self) -> bool {
        self.terrain_stats().hurried == 0 && self.client.world.has_shown_edits()
    }

    pub fn terrain_stats(&mut self) -> TerrainStats {
        terrain(&mut self.renderer).stats()
    }

    /// See [`Terrain::end_rest`].
    pub fn end_culling_rest(&mut self) {
        terrain(&mut self.renderer).end_rest();
    }

    pub fn content(&self) -> &Content {
        &self.content
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn client_mut(&mut self) -> &mut Client {
        &mut self.client
    }

    /// The server of a [`Timing::Stepped`] game.
    #[cfg(test)]
    pub fn sim(&mut self) -> Option<&mut outcrop_sim::Sim> {
        self.host.sim()
    }

    /// Lets the server of a stepped game wait, or go on.
    #[cfg(test)]
    pub fn stall(&mut self, stalled: bool) {
        self.host.stall(stalled);
    }

    /// Trades servers with another game. Closing that one then stops this one's.
    #[cfg(test)]
    pub fn swap_server(&mut self, other: &mut Self) {
        std::mem::swap(&mut self.host, &mut other.host);
    }

    /// Asks for GPU times in [`FrameReport::render`]. Frames with the overlay have them anyway.
    pub fn time_gpu(&mut self, on: bool) {
        self.renderer.set_gpu_timing(on);
    }

    /// Makes the game heard. Only a game in a window is: it opens a device.
    pub fn set_audio(&mut self, audio: AudioEngine) {
        self.audio = audio;
    }

    pub fn show_overlay(&mut self, on: bool) {
        self.overlay.visible = on;
    }

    /// Says in the overlay which keys these are.
    pub fn show_keys(&mut self, controls: &Controls) {
        self.overlay.set_controls(controls);
    }

    /// Shows what the player points at, and a cross in the middle of the picture.
    pub fn show_aim(&mut self, on: bool) {
        self.aim = on;
    }

    /// Makes room for a menu over the picture: nothing that belongs to playing is drawn then.
    pub fn set_covered(&mut self, covered: bool) {
        self.covered = covered;
    }

    /// Sees this far from now on.
    pub fn set_view_distance(&mut self, view: ViewDistance) -> Result<()> {
        self.client.set_view_distance(view)?;
        self.fog = view.fog();
        self.overlay.set_view(view);
        Ok(())
    }

    /// The height of the view in degrees.
    pub fn set_fov(&mut self, degrees: f32) {
        self.fov = degrees;
    }

    /// Looks from above the player instead of through their eyes, or not.
    pub fn set_vantage(&mut self, vantage: Option<Vantage>) {
        self.vantage = vantage;
    }

    /// Lets the game draw an interface over its picture. Once.
    pub fn add_ui(&mut self, art: &Art) {
        let pass = UiPass::new(&self.renderer.setup(), art);
        self.renderer.add(pass);
    }

    /// Where the icons of items are for an interface of this scale. Draws them if it is another
    /// one than before.
    pub fn icons(&mut self, scale: u32) -> Icons {
        if self.icons.is_none_or(|(drawn, _)| drawn != scale) {
            let gpu = self.renderer.setup().gpu.clone();
            let (sheet, icons) = items(&mut self.renderer).icons(&gpu, scale);
            if let Some(pass) = self.renderer.pass_mut::<UiPass>() {
                pass.set_icons(&gpu.device, &sheet);
            }
            self.icons = Some((scale, icons));
        }
        self.icons.map(|(_, icons)| icons).unwrap_or_default()
    }

    /// What is drawn over the picture from the next frame on.
    pub fn show_ui(&mut self, list: &DrawList) {
        if let Some(pass) = self.renderer.pass_mut::<UiPass>() {
            pass.show(list);
        }
    }

    pub fn audio_mut(&mut self) -> &mut AudioEngine {
        &mut self.audio
    }

    /// Leaves the world. Waits for the server to save, and for jobs that are running, but not
    /// for those in the queue.
    pub fn close(self) -> Result<()> {
        let (audio, leaving) = self.leave();
        drop(audio);
        leaving.close()
    }

    /// Lets go of the picture and the sound at once, which belong to this thread, and hands back
    /// the rest to be closed.
    pub fn leave(self) -> (AudioEngine, Leaving) {
        let Self {
            audio,
            client,
            host,
            jobs,
            ..
        } = self;
        // First: the world's sounds must not go on while it is saved and let go.
        audio.hush();
        (audio, Leaving { client, host, jobs })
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

fn camera(player: &Player, aspect: f32, fov: f32, vantage: Option<Vantage>) -> Camera {
    let (position, yaw, pitch) = match vantage {
        Some(Vantage { rise, yaw, pitch }) => (player.eye() + DVec3::Y * rise, yaw, pitch),
        None => (player.eye(), player.yaw, player.pitch),
    };
    Camera {
        position,
        yaw,
        pitch,
        fov_y: fov.to_radians(),
        aspect,
    }
}

fn cracks(renderer: &mut Renderer) -> &mut Cracks {
    renderer.pass_mut().expect("`open` added it")
}

fn outline(renderer: &mut Renderer) -> &mut Outline {
    renderer.pass_mut().expect("`open` added it")
}

fn moving(renderer: &mut Renderer) -> &mut MovingBlocks {
    renderer.pass_mut().expect("`open` added it")
}

fn items(renderer: &mut Renderer) -> &mut Items {
    renderer.pass_mut().expect("`open` added it")
}

fn terrain(renderer: &mut Renderer) -> &mut Terrain {
    renderer.pass_mut().expect("`open` added it")
}

#[cfg(test)]
mod tests {
    use outcrop_render::{Offscreen, testing};
    use outcrop_types::{BlockPos, BlockState, TICKS_PER_SECOND};

    use super::*;
    use crate::assets;

    const SIZE: (u32, u32) = (64, 64);

    #[test]
    fn the_screen_is_dark_until_the_time_is_known() {
        let camera = camera(&Player::default(), 1.0, FOV_Y, None);
        let mut unknown = FrameInput::new(camera);
        show_time(&mut unknown, None);
        assert!(unknown.sky.is_none());
        assert_eq!(unknown.fog.colour, UNKNOWN_SKY);
        let mut known = FrameInput::new(camera);
        show_time(&mut known, Some((0.75, WorldTime(18_000))));
        assert_eq!(known.time_of_day, 0.75);
        assert_eq!(known.sky, Some(SkyInput::at(WorldTime(18_000))));
    }

    /// One frame, and waits until the GPU is done with it. A window holds back frames, but here
    /// nothing else does: they would pile up in memory where the GPU is slower than the loop, each
    /// with buffers of its own, until there is none left.
    fn draw(
        game: &mut Game,
        target: &Offscreen,
        actions: &ActionState,
        dt: f64,
    ) -> Result<FrameReport> {
        let report = game.frame(target.view(), actions, dt, 1.0)?;
        let device = &game.renderer.setup().gpu.device;
        device.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(report)
    }

    /// Frames until one fails.
    fn error(game: &mut Game, target: &Offscreen) -> String {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            match draw(game, target, &ActionState::default(), 0.05) {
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
            draw(&mut game, &target, &actions, 0.0).unwrap();
            terrain(&mut game.renderer).culling_view()
        };
        assert_eq!(press(Action::CullingView), CullingView::On);
        assert_eq!(press(Action::ToggleOverlay), CullingView::On);
        assert_eq!(press(Action::CullingView), CullingView::ShowCulled);
        assert_eq!(press(Action::CullingView), CullingView::Off);
        assert_eq!(press(Action::ToggleOverlay), CullingView::On);
        assert_eq!(press(Action::CullingView), CullingView::On);
    }

    /// How different two pictures are in the middle, summed over all channels.
    fn difference(a: &[u8], b: &[u8]) -> u32 {
        let middle = (SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) as usize * 4;
        let pixels = middle - 8..middle + 8;
        let pairs = a[pixels.clone()].iter().zip(&b[pixels]);
        pairs.map(|(a, b)| u32::from(a.abs_diff(*b))).sum()
    }

    /// When the game says that an edit is on the screen, it is in the picture.
    #[test]
    fn an_edit_is_in_the_picture_when_the_game_says_so() {
        let Some(gpu) = testing::gpu() else { return };
        for timing in [Timing::Stepped, Timing::Live] {
            for transport in [TransportKind::Local, TransportKind::Serialized] {
                let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
                let packs = assets::packs(None).unwrap();
                let mut setup = Setup::new(packs, 1, ViewDistance::new(2)).unwrap();
                (setup.timing, setup.transport) = (timing, transport);
                setup.start_time = Some(crate::script::NOON);
                let mut game = Game::open(&gpu, Offscreen::FORMAT, SIZE, setup).unwrap();
                let frame = |game: &mut Game, actions: &ActionState| {
                    draw(game, &target, actions, 1.0 / 60.0).unwrap();
                };
                let still = ActionState::default();
                let started = Instant::now();
                while !game.is_loaded() {
                    frame(&mut game, &still);
                    assert!(started.elapsed() < Duration::from_secs(30));
                }
                // Down at the block under the feet, from close enough to see nothing else.
                game.client_mut().player.set_flying(true);
                game.client_mut().player.look(0.3, -1.3);
                for _ in 0..10 {
                    frame(&mut game, &still);
                }
                let before = target.read(&gpu).unwrap();
                let hit = game.client().target().unwrap();
                let mut click = ActionState::default();
                click.press(Action::Break);
                click.release(Action::Break);
                frame(&mut game, &click);
                assert_eq!(game.client().world.block(hit.pos), Some(BlockState::AIR));
                if timing == Timing::Stepped {
                    assert!(game.has_shown_edits(), "in the frame of the click");
                }
                while !game.has_shown_edits() {
                    frame(&mut game, &still);
                    assert!(started.elapsed() < Duration::from_secs(30));
                }
                let after = target.read(&gpu).unwrap();
                let changed = difference(&before.rgba, &after.rgba);
                assert!(changed > 40, "{timing:?} {transport:?}: {changed}");
                game.close().unwrap();
            }
        }
    }

    /// A stepped game in which everything in view is there.
    fn loaded(gpu: &Gpu, target: &Offscreen, transport: TransportKind) -> Game {
        let packs = assets::packs(None).unwrap();
        let mut setup = Setup::new(packs, 1, ViewDistance::new(2)).unwrap();
        setup.timing = Timing::Stepped;
        setup.transport = transport;
        let mut game = Game::open(gpu, Offscreen::FORMAT, SIZE, setup).unwrap();
        while !game.is_loaded() {
            draw(&mut game, target, &ActionState::default(), TICK_SECONDS).unwrap();
        }
        game
    }

    /// Room on the GPU for a single section a frame, and a click that changes four in the middle of
    /// a world that is still on its way: the game says that the edit is shown when those four are
    /// there, not before and not when everything else is.
    #[test]
    fn an_edit_waits_for_its_own_sections_and_no_others() {
        let Some(gpu) = testing::gpu() else { return };
        let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
        let still = ActionState::default();
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let mut game = loaded(&gpu, &target, transport);
            // Far from all that is there, above a corner where four columns meet.
            let mut at = DVec3::new(992.5, 200.0, 0.5);
            let column = BlockPos::containing(at).column();
            game.client_mut().player.set_flying(true);
            game.client_mut().player.teleport(at);
            // Straight down.
            game.client_mut().player.look(0.0, -1.55);
            terrain(&mut game.renderer).set_upload_budget(1);
            let started = Instant::now();
            while !game.client().world.is_surrounded(column) {
                draw(&mut game, &target, &still, TICK_SECONDS).unwrap();
                assert!(started.elapsed() < Duration::from_secs(30));
            }
            let world = &game.client().world;
            let is_solid = |pos: &BlockPos| {
                let props = world
                    .block(*pos)
                    .map(|state| game.content.blocks.props(state));
                props.is_some_and(outcrop_physics::is_target)
            };
            // Below the surface, so that there is something to draw in all four.
            let top = BlockPos::containing(at);
            let mut down = (0..200).map(|down| BlockPos::new(top.x, top.y - down, top.z));
            let ground = down.find(is_solid).expect("there is ground");
            at.y = f64::from(ground.y) + 2.0;
            game.client_mut().player.teleport(at);

            // No time passes from here on, so nothing more comes from the server.
            let mut click = ActionState::default();
            click.press(Action::Break);
            click.release(Action::Break);
            draw(&mut game, &target, &click, 0.0).unwrap();
            assert_eq!(game.client().world.block(ground), Some(BlockState::AIR));
            let mut frames = 1;
            while !game.has_shown_edits() {
                let before = game.terrain_stats();
                draw(&mut game, &target, &still, 0.0).unwrap();
                let after = game.terrain_stats();
                assert_eq!(
                    after.hurried + 1,
                    before.hurried,
                    "one a frame, these first"
                );
                frames += 1;
            }
            assert_eq!(
                frames, 4,
                "{transport:?}: a section for each of the columns"
            );
            let rest = game.terrain_stats().waiting;
            assert!(rest > 10, "{transport:?}: only {rest} others were waiting");
            game.close().unwrap();
        }
    }

    /// The light of a new hole is only guessed until the server's comes a tick later. Nobody should
    /// see the difference, by moonlight as little as by day.
    #[test]
    fn the_light_of_an_edit_does_not_flicker() {
        let Some(gpu) = testing::gpu() else { return };
        let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
        let still = ActionState::default();
        for time in [18_000, 6_000] {
            let mut game = loaded(&gpu, &target, TransportKind::Local);
            game.client_mut().set_time(WorldTime(time)).unwrap();
            game.client_mut().player.set_flying(true);
            game.client_mut().player.look(0.3, -1.5);
            let settle = |game: &mut Game| {
                for _ in 0..10 {
                    draw(game, &target, &still, TICK_SECONDS).unwrap();
                }
                target.read(&gpu).unwrap()
            };
            let mut before = settle(&mut game);
            assert!(game.client().time().0.abs_diff(time) < 20);
            // A shaft, each block of it darker at the sides than the one above, and back up.
            for action in [Action::Break, Action::Break, Action::Break, Action::Place] {
                let mut click = ActionState::default();
                click.press(action);
                click.release(action);
                // No time passes, so there is no answer yet.
                draw(&mut game, &target, &click, 0.0).unwrap();
                assert_eq!(game.client().unanswered_edits(), 1);
                let guessed = target.read(&gpu).unwrap();
                let settled = settle(&mut game);
                assert_eq!(game.client().refused_edits(), 0);
                // In a thousand pixels, how many differ by more than anybody would see.
                let differ = |a: &[u8], b: &[u8]| {
                    let pixels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
                    let seen =
                        pixels.filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 6));
                    seen.count() * 1000 / (a.len() / 4)
                };
                let edit = differ(&before.rgba, &guessed.rgba);
                let flicker = differ(&guessed.rgba, &settled.rgba);
                // Not much by moonlight, where there is stone behind stone.
                assert!(edit > 1, "{action:?} at {time} changed {edit}");
                assert!(flicker < 5, "{action:?} at {time} flickers in {flicker}");
                before = settled;
            }
            game.close().unwrap();
        }
    }

    /// A torch lights up the night, and goes out again: every pixel gets brighter or darker once,
    /// while the client guesses and until the server's light is there.
    #[test]
    fn a_torch_by_night_does_not_flicker() {
        let Some(gpu) = testing::gpu() else { return };
        let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
        let still = ActionState::default();
        let mut game = loaded(&gpu, &target, TransportKind::Local);
        game.client_mut().set_time(WorldTime(18_000)).unwrap();
        let from = game.client().player.position + DVec3::Y * 2.0;
        game.client_mut().player.set_flying(true);
        game.client_mut().player.teleport(from);
        game.client_mut().player.look(0.3, -0.9);
        assert!(game.client_mut().take("torch").unwrap());
        for _ in 0..10 {
            draw(&mut game, &target, &still, TICK_SECONDS).unwrap();
        }
        let mut before = target.read(&gpu).unwrap();
        for action in [Action::Place, Action::Break] {
            if action == Action::Break {
                // At the torch, which is on top of what was clicked.
                let hit = torch_in_view(&game).expect("it was placed");
                let way = hit - game.client().player.eye();
                let yaw = way.x.atan2(-way.z) as f32;
                let pitch = way.normalize().y.asin() as f32;
                game.client_mut().player.look(yaw, pitch);
                draw(&mut game, &target, &still, 0.0).unwrap();
                before = target.read(&gpu).unwrap();
            }
            let mut click = ActionState::default();
            click.press(action);
            click.release(action);
            draw(&mut game, &target, &click, 0.0).unwrap();
            assert_eq!(game.client().unanswered_edits(), 1);
            let mut frames = vec![target.read(&gpu).unwrap()];
            for _ in 0..10 {
                draw(&mut game, &target, &still, TICK_SECONDS).unwrap();
                frames.push(target.read(&gpu).unwrap());
            }
            assert_eq!(game.client().refused_edits(), 0);
            let green = |rgba: &[u8], i: usize| i32::from(rgba[4 * i + 1]);
            let last = &frames[frames.len() - 1];
            let pixels = last.rgba.len() / 4;
            let changed =
                (0..pixels).filter(|i| (green(&last.rgba, *i) - green(&before.rgba, *i)).abs() > 6);
            assert!(changed.count() * 20 > pixels, "{action:?} lights nothing");
            // Pixels that go up and down by more than anybody would see.
            let back_and_forth = (0..pixels).filter(|i| {
                let steps = frames
                    .windows(2)
                    .map(|w| green(&w[1].rgba, *i) - green(&w[0].rgba, *i));
                let (up, down) = steps.fold((0, 0), |(up, down), step| {
                    (up + step.max(0), down - step.min(0))
                });
                up.min(down) > 6
            });
            let flicker = back_and_forth.count() * 1000 / pixels;
            assert!(flicker < 5, "{action:?} flickers in {flicker}");
        }
        game.close().unwrap();
    }

    /// The middle of the stick of a torch near the player.
    fn torch_in_view(game: &Game) -> Option<DVec3> {
        let world = &game.client().world;
        let torch = game.content().blocks.state("torch[mount=floor]").unwrap();
        let at = BlockPos::containing(game.client().player.position);
        let range = || -6..=6;
        let mut places = range()
            .flat_map(|y| range().flat_map(move |z| range().map(move |x| (x, y, z))))
            .map(|(x, y, z)| BlockPos::new(at.x + x, at.y + y, at.z + z));
        let place = places.find(|pos| world.block(*pos) == Some(torch))?;
        Some(place.min_corner() + DVec3::new(0.5, 0.3, 0.5))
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
                draw(&mut game, &target, &ActionState::default(), TICK_SECONDS).unwrap();
            }
            let start = game.client.time().0;
            for frame in 0..DAY_TICKS / ticks {
                draw(&mut game, &target, &ActionState::default(), 1.0).unwrap();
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
            draw(&mut game, &target, &state, 0.0).unwrap();
            // The answer comes within a tick.
            for _ in 0..3 {
                draw(&mut game, &target, &ActionState::default(), TICK_SECONDS).unwrap();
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
                draw(&mut game, &target, &ActionState::default(), 0.05).unwrap();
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
