//! Plays a script without a window.
//!
//! A script is a RON list of [`Step`]s. Time in it is made up: a frame is a sixtieth of a second,
//! however long it takes, and server, workers and frames wait for each other. The same script
//! therefore gives the same pictures each time. [`Pace::RealTime`] gives that up to measure how
//! the game runs.

use std::{
    collections::HashSet,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use glam::DVec3;
use outcrop_client::{Action, ActionState, Axis, ViewDistance};
use outcrop_render::{Gpu, Offscreen, wgpu};
use outcrop_sim::TransportKind;
use outcrop_types::{BlockPos, DAY_TICKS, TICKS_PER_SECOND, WorldTime};
use serde::Deserialize;

use crate::{
    game::{Game, Setup},
    host::Timing,
    report::Report,
};

const FRAMES_PER_SECOND: u32 = 60;
/// Frames start this far apart in real time, as on a 120 Hz screen.
const REAL_FRAME: Duration = Duration::from_nanos(8_333_333);
/// Give up on loading when nothing has changed for this long.
const STUCK: Duration = Duration::from_secs(60);
/// More than this is a mistake in the script.
const LONGEST: f64 = 3600.0;
/// Longer than any block takes to dig, in seconds.
const LONGEST_DIG: f64 = 120.0;
/// Where a new world starts in a script, unless it asks otherwise with [`Step::SetTime`], so
/// that pictures are taken by daylight and by the same light every time.
pub const NOON: WorldTime = WorldTime(DAY_TICKS / 4);
/// The server may have ticked a few times before its answer is read.
const TIME_SLACK: u64 = 100;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum Step {
    /// Puts the player's feet at x, y, z, flying.
    Teleport(f64, f64, f64),
    /// Degrees. Yaw 0 looks north and 90 east, positive pitch looks up.
    Look {
        yaw: f32,
        pitch: f32,
    },
    /// Flies to where the player looks, but level, and stops dead at the end. `climb` goes from
    /// -1, straight down, to 1, straight up.
    Fly {
        seconds: f64,
        #[serde(default)]
        sprint: bool,
        #[serde(default)]
        climb: f32,
    },
    /// Walks where the player looks, on foot, and stays on foot. Without `forward`, only the
    /// other keys are held.
    Walk {
        seconds: f64,
        #[serde(default = "yes")]
        forward: bool,
        #[serde(default)]
        sprint: bool,
        #[serde(default)]
        sneak: bool,
        #[serde(default)]
        jump: bool,
    },
    /// Takes the item of this name in the hand, to be placed. In survival it has to be there.
    Take(String),
    /// Breaks the block that the player looks at. The picture shows what they point at from here
    /// on, as the window does.
    Break,
    /// Holds the button until the block that the player looks at is gone, which in survival
    /// takes as long as digging it does.
    Mine,
    /// Places the block in the hand against the one that the player looks at.
    Place,
    /// Until everything within the view distance is on the screen.
    WaitLoaded,
    WaitTicks(u32),
    /// Jumps to this time of the world in ticks: 0 is sunrise, 6000 noon, 12000 sunset and 18000
    /// midnight, plus 24000 for each day, by which the moon changes. Time goes on from there.
    SetTime(WorldTime),
    /// Waits like `WaitLoaded`, then saves the picture under this name, without `.png`.
    Screenshot(String),
    /// Quits, which saves the world, and opens it again. The hand holds what it did. Needs
    /// a world that is kept, see [`reloads`].
    Reload,
    /// Fails the script unless this holds.
    Expect(Expectation),
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum Expectation {
    /// At least this many columns are here.
    Columns(usize),
    /// At least this many quads are on the GPU.
    Quads(u64),
    /// The player's feet are at most `within` blocks from this place.
    Near { x: f64, y: f64, z: f64, within: f64 },
    /// At most this often, the server has put the player somewhere else.
    Corrections(u32),
    /// The player sees this block state there, such as `log[axis=x]`. Properties that are left out
    /// have their first value.
    Block { x: i32, y: i32, z: i32, is: String },
    /// At most this many edits have been refused, and none waits for its answer.
    Refused(u32),
}

/// Reads and checks a script.
pub fn load(path: &Path) -> Result<Vec<Step>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read the script {}", path.display()))?;
    parse(&text).with_context(|| format!("in the script {}", path.display()))
}

fn parse(text: &str) -> Result<Vec<Step>> {
    let steps: Vec<Step> = ron::from_str(text)?;
    let mut names = HashSet::new();
    for step in &steps {
        match step {
            Step::Teleport(x, y, z) => {
                ensure!([x, y, z].iter().all(|v| v.is_finite()), "{step:?}");
            }
            Step::Look { yaw, pitch } => {
                ensure!(yaw.is_finite() && pitch.is_finite(), "{step:?}");
            }
            Step::Fly { seconds, climb, .. } => ensure!(
                (0.0..=LONGEST).contains(seconds) && (-1.0..=1.0).contains(climb),
                "{step:?}: at most {LONGEST} seconds, and climb between -1 and 1"
            ),
            Step::Screenshot(name) => {
                let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
                ensure!(
                    !name.is_empty() && name.chars().all(plain),
                    "{name:?} is no name for a picture: use letters, digits, - and _"
                );
                ensure!(
                    names.insert(name.to_ascii_lowercase()),
                    "two pictures are called {name:?}"
                );
            }
            Step::Walk { seconds, .. } => ensure!(
                (0.0..=LONGEST).contains(seconds),
                "{step:?}: at most {LONGEST} seconds"
            ),
            Step::WaitTicks(ticks) => ensure!(
                seconds(*ticks) <= LONGEST,
                "{step:?}: at most {LONGEST} seconds"
            ),
            Step::Take(_)
            | Step::Break
            | Step::Mine
            | Step::Place
            | Step::SetTime(_)
            | Step::WaitLoaded
            | Step::Reload
            | Step::Expect(_) => {}
        }
    }
    Ok(steps)
}

fn seconds(ticks: u32) -> f64 {
    f64::from(ticks) / f64::from(TICKS_PER_SECOND)
}

pub fn takes_pictures(steps: &[Step]) -> bool {
    (steps.iter()).any(|step| matches!(step, Step::Screenshot(_)))
}

/// Whether the world has to be kept somewhere for these steps.
pub fn reloads(steps: &[Step]) -> bool {
    steps.contains(&Step::Reload)
}

/// Whose clock a script goes by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// Its own.
    Simulated,
    /// The one on the wall, at 120 frames per second, with the server on its own thread as in
    /// the window. Logs what the frames cost.
    RealTime,
}

/// A game without a window, and somebody who plays it.
pub struct Player<'a> {
    gpu: &'a Gpu,
    size: (u32, u32),
    target: Offscreen,
    game: Running,
    /// How to open the same game again.
    again: Again,
    overlay: bool,
    actions: ActionState,
    /// With [`Pace::RealTime`]: when the last frame began, and what they all cost.
    live: Option<(Instant, Report)>,
}

/// What a [`Setup`] has apart from the world itself.
struct Again {
    packs: Vec<PathBuf>,
    seed: u64,
    view: ViewDistance,
    transport: TransportKind,
    timing: Timing,
    folder: Option<PathBuf>,
}

/// The game, which is only gone while [`Step::Reload`] is at it: the old one has to have let go
/// of the world before the next can open it.
struct Running(Option<Game>);

impl Deref for Running {
    type Target = Game;

    fn deref(&self) -> &Game {
        self.0.as_ref().expect("a failed reload ends the script")
    }
}

impl DerefMut for Running {
    fn deref_mut(&mut self) -> &mut Game {
        self.0.as_mut().expect("a failed reload ends the script")
    }
}

impl<'a> Player<'a> {
    pub fn new(gpu: &'a Gpu, size: (u32, u32), mut setup: Setup, pace: Pace) -> Result<Self> {
        setup.start_time.get_or_insert(NOON);
        setup.timing = match pace {
            Pace::Simulated => Timing::Stepped,
            Pace::RealTime => Timing::Live,
        };
        let live = (pace == Pace::RealTime).then(|| (Instant::now(), Report::new()));
        let again = Again {
            packs: setup.packs.clone(),
            seed: setup.seed,
            view: setup.view,
            transport: setup.transport,
            timing: setup.timing,
            folder: setup.folder.clone(),
        };
        let mut game = Game::open(gpu, Offscreen::FORMAT, size, setup)?;
        game.time_gpu(live.is_some());
        Ok(Self {
            gpu,
            size,
            target: Offscreen::new(gpu, size.0, size.1),
            game: Running(Some(game)),
            again,
            overlay: false,
            actions: ActionState::default(),
            live,
        })
    }

    pub fn show_overlay(&mut self, on: bool) {
        self.overlay = on;
        self.game.show_overlay(on);
    }

    /// Plays all steps. Pictures go to `folder`, which has to be there if any are taken.
    pub fn play(&mut self, steps: &[Step], folder: Option<&Path>) -> Result<()> {
        self.join()?;
        for (i, step) in steps.iter().enumerate() {
            tracing::debug!(?step, "script");
            self.step(step, folder)
                .with_context(|| format!("step {} of the script, {step:?}", i + 1))?;
        }
        Ok(())
    }

    /// Steps are about the player, who is nowhere until the server has answered.
    fn join(&mut self) -> Result<()> {
        self.frames_until("the server's answer", |game| game.client().has_joined())
    }

    fn reload(&mut self) -> Result<()> {
        let again = &self.again;
        let folder = (again.folder.as_deref()).context("the world is not kept anywhere")?;
        if let Some(game) = self.game.0.take() {
            game.close()?;
        }
        let mut setup = Setup::new(again.packs.clone(), again.seed, again.view)?;
        setup.transport = again.transport;
        setup.timing = again.timing;
        setup.keep_in(folder, None)?;
        let mut game = Game::open(self.gpu, Offscreen::FORMAT, self.size, setup)?;
        game.time_gpu(self.live.is_some());
        game.show_overlay(self.overlay);
        self.game = Running(Some(game));
        self.actions = ActionState::default();
        self.join()
    }

    fn step(&mut self, step: &Step, folder: Option<&Path>) -> Result<()> {
        match step {
            Step::Teleport(x, y, z) => {
                let player = &mut self.game.client_mut().player;
                // On foot, the server would not believe it.
                player.set_flying(true);
                player.teleport(DVec3::new(*x, *y, *z));
            }
            Step::Look { yaw, pitch } => {
                let player = &mut self.game.client_mut().player;
                player.look(yaw.to_radians(), pitch.to_radians());
            }
            Step::Fly {
                seconds,
                sprint,
                climb,
            } => {
                self.game.client_mut().player.set_flying(true);
                self.actions.set_axis(Axis::Advance, 1.0);
                self.actions.set_axis(Axis::Climb, *climb);
                if *sprint {
                    self.actions.press(Action::Sprint);
                }
                let flown = self.frames_for(*seconds);
                self.actions = ActionState::default();
                self.game.client_mut().player.velocity = DVec3::ZERO;
                flown?;
            }
            Step::Walk {
                seconds,
                forward,
                sprint,
                sneak,
                jump,
            } => {
                self.game.client_mut().player.set_flying(false);
                self.actions
                    .set_axis(Axis::Advance, if *forward { 1.0 } else { 0.0 });
                let keys = [
                    (*sprint, Action::Sprint),
                    (*sneak, Action::Sneak),
                    (*jump, Action::Jump),
                ];
                for (_, action) in keys.into_iter().filter(|(held, _)| *held) {
                    self.actions.press(action);
                }
                let walked = self.frames_for(*seconds);
                self.actions = ActionState::default();
                walked?;
            }
            Step::Take(name) => {
                let client = self.game.client_mut();
                ensure!(client.take(name)?, "no item of that name can be had");
            }
            Step::Break => self.click(Action::Break)?,
            Step::Mine => self.mine()?,
            Step::Place => self.click(Action::Place)?,
            Step::WaitLoaded => self.wait_loaded()?,
            Step::WaitTicks(ticks) => {
                self.frames_for(seconds(*ticks))?;
            }
            Step::SetTime(time) => self.set_time(*time)?,
            Step::Screenshot(name) => {
                let folder = folder.context("there is no folder for pictures")?;
                self.screenshot(&folder.join(name).with_extension("png"))?;
            }
            Step::Reload => self.reload()?,
            Step::Expect(expectation) => self.expect(expectation)?,
        }
        Ok(())
    }

    /// Presses and lets go within a frame.
    fn click(&mut self, action: Action) -> Result<()> {
        self.game.show_aim(true);
        self.actions.press(action);
        self.actions.release(action);
        self.frame()?;
        Ok(())
    }

    fn mine(&mut self) -> Result<()> {
        self.game.show_aim(true);
        let client = self.game.client();
        let pos = client.target().context("there is nothing to dig")?.pos;
        let before = client.world.block(pos);
        self.actions.press(Action::Break);
        let mut left = LONGEST_DIG;
        while self.game.client().world.block(pos) == before {
            ensure!(
                left > 0.0,
                "the block is still there after {LONGEST_DIG} seconds"
            );
            left -= self.frame()?;
        }
        self.actions.release(Action::Break);
        Ok(())
    }

    fn set_time(&mut self, time: WorldTime) -> Result<()> {
        self.game.client_mut().set_time(time)?;
        self.frames_until("the new time", |game| !game.client().is_setting_time())?;
        let now = self.game.client().time();
        ensure!(
            now.0.abs_diff(time.0) < TIME_SLACK,
            "the server does not allow it: it is {now:?}"
        );
        Ok(())
    }

    fn expect(&mut self, expectation: &Expectation) -> Result<()> {
        let client = self.game.client();
        match *expectation {
            Expectation::Columns(least) => {
                let columns = client.world.stats().columns;
                ensure!(columns >= least, "there are only {columns}");
            }
            Expectation::Quads(least) => {
                let quads = self.game.terrain_stats().quads;
                ensure!(quads >= least, "there are only {quads}");
            }
            Expectation::Near { x, y, z, within } => {
                let position = client.player.position;
                let distance = position.distance(DVec3::new(x, y, z));
                ensure!(distance <= within, "{position} is {distance:.1} away");
            }
            Expectation::Corrections(most) => {
                let corrections = client.corrections();
                ensure!(corrections <= most, "there were {corrections}");
            }
            Expectation::Block { x, y, z, ref is } => {
                let there = client.world.block(BlockPos::new(x, y, z));
                // By state, not by name: a script from before a block got one more property means
                // the first value of it, as a world from then does.
                let blocks = &self.game.content().blocks;
                let wanted = blocks.state(is).context("no block has that state")?;
                let name = there.map(|state| blocks.name(state));
                ensure!(there == Some(wanted), "there is {name:?}");
            }
            Expectation::Refused(most) => {
                let (refused, open) = (client.refused_edits(), client.unanswered_edits());
                ensure!(
                    refused <= most && open == 0,
                    "{refused} were, and {open} places are open"
                );
            }
        }
        Ok(())
    }

    /// Waits until all is there, and saves what the player sees.
    pub fn screenshot(&mut self, path: &Path) -> Result<()> {
        self.wait_loaded()?;
        self.target.read(self.gpu)?.save_png(path)?;
        tracing::info!(path = %path.display(), "screenshot written");
        Ok(())
    }

    /// Draws at least one frame, so that the picture shows the latest step.
    fn wait_loaded(&mut self) -> Result<()> {
        self.frames_until("the world", Game::is_loaded)?;
        if let Some((_, report)) = &self.live {
            tracing::info!("everything in view is there after {:.2?}", report.elapsed());
        }
        Ok(())
    }

    fn frames_until(&mut self, what: &str, done: impl Fn(&mut Game) -> bool) -> Result<()> {
        let mut last = None;
        let mut changed = Instant::now();
        loop {
            self.frame()?;
            if done(&mut self.game) {
                return Ok(());
            }
            let now = (
                self.game.client().world.stats(),
                self.game.terrain_stats().waiting,
            );
            if last.replace(now) != Some(now) {
                changed = Instant::now();
            } else if changed.elapsed() > STUCK {
                bail!("waited for {what}, but nothing has happened for {STUCK:?}: {now:?}");
            }
        }
    }

    fn frames_for(&mut self, seconds: f64) -> Result<()> {
        if self.live.is_some() {
            let mut left = seconds;
            while left > 0.0 {
                left -= self.frame()?;
            }
        } else {
            let frames = (seconds * f64::from(FRAMES_PER_SECOND)).round() as u64;
            for _ in 0..frames {
                self.frame()?;
            }
        }
        Ok(())
    }

    /// Returns the seconds that passed in the game.
    fn frame(&mut self) -> Result<f64> {
        let dt = match &mut self.live {
            None => 1.0 / f64::from(FRAMES_PER_SECOND),
            Some((last, _)) => {
                let due = *last + REAL_FRAME;
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                let now = Instant::now();
                (now - std::mem::replace(last, now)).as_secs_f64()
            }
        };
        let frame = (self.game).frame(self.target.view(), &self.actions, dt, 1.0)?;
        self.actions.end_frame();
        // Nothing else holds back frames that go to no screen.
        (self.gpu.device)
            .poll(wgpu::PollType::wait_indefinitely())
            .context("the GPU does not finish")?;
        if let Some((_, report)) = &mut self.live {
            report.add(&mut self.game, &frame);
        }
        Ok(dt)
    }

    pub fn close(self) -> Result<()> {
        if let Some((_, report)) = self.live {
            report.log();
        }
        self.game.0.map_or(Ok(()), Game::close)
    }
}

/// Makes the folder for pictures, unless it is there.
pub fn make_folder(folder: &Path) -> Result<()> {
    std::fs::create_dir_all(folder)
        .with_context(|| format!("cannot make the folder {}", folder.display()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use outcrop_protocol::{ColumnGenerator, WorldStore};
    use outcrop_render::testing;
    use outcrop_save::RedbStore;
    use outcrop_types::{BiomeId, ColumnPos};
    use outcrop_world::Column;

    use super::*;
    use crate::assets;

    const SIZE: (u32, u32) = (320, 180);

    fn setup() -> Setup {
        let packs = assets::packs(None).unwrap();
        Setup::new(packs, 1, ViewDistance::new(4)).unwrap()
    }

    #[test]
    fn scripts_are_checked_before_they_run() {
        let steps = parse(
            r#"[
                Teleport(1.0, 2.0, 3.0),
                Look(yaw: 90.0, pitch: -5.0),
                Fly(seconds: 2.0),
                Fly(seconds: 2.0, sprint: true, climb: -1.0),
                WaitLoaded,
                WaitTicks(3),
                SetTime(18000),
                Screenshot("a-1_B"),
                Expect(Near(x: 0.0, y: 0.0, z: 0.0, within: 3.0)),
                Expect(Columns(4)),
                Take("planks"),
                Break,
                Place,
                Expect(Block(x: 1, y: -2, z: 3, is: "log[axis=x]")),
                Expect(Refused(0)),
            ]"#,
        );
        let steps = steps.unwrap();
        assert_eq!(steps.len(), 15);
        assert_eq!(steps[6], Step::SetTime(WorldTime(18_000)));
        let plain = Step::Fly {
            seconds: 2.0,
            sprint: false,
            climb: 0.0,
        };
        assert_eq!(steps[2], plain);
        assert!(takes_pictures(&steps) && !takes_pictures(&steps[..7]));

        for bad in [
            r#"[Screenshot("../a")]"#,
            r#"[Screenshot("")]"#,
            // One file on systems that do not tell them apart.
            r#"[Screenshot("a"), Screenshot("A")]"#,
            "[Fly(seconds: -1.0)]",
            "[Fly(seconds: inf)]",
            "[Fly(seconds: 1.0, climb: 2.0)]",
            "[WaitTicks(4294967295)]",
            "[Teleport(NaN, 0.0, 0.0)]",
            "[Look(yaw: inf, pitch: 0.0)]",
            "[Jump]",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_demos_are_good_scripts() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demos");
        let mut count = 0;
        for entry in std::fs::read_dir(folder).unwrap() {
            assert!(takes_pictures(&load(&entry.unwrap().path()).unwrap()));
            count += 1;
        }
        assert!(count > 0);
    }

    /// Also with all workers in a hurry, and whatever way the messages take.
    #[test]
    fn a_script_gives_the_same_pictures_every_time() {
        let Some(gpu) = testing::gpu() else { return };
        let steps = parse(
            r#"[
                Look(yaw: 35.0, pitch: -10.0),
                Screenshot("start"),
                Fly(seconds: 3.0, sprint: true, climb: 0.3),
                Expect(Near(x: 152.2, y: 146.8, z: -213.7, within: 0.5)),
                Expect(Columns(100)),
                Expect(Quads(1000)),
                Expect(Corrections(0)),
                Screenshot("later"),
            ]"#,
        );
        let steps = steps.unwrap();
        let folder = tempfile::tempdir().unwrap();
        let mut first = None;
        for (i, transport) in [
            TransportKind::Local,
            TransportKind::Local,
            TransportKind::Serialized,
        ]
        .into_iter()
        .enumerate()
        {
            let folder = folder.path().join(i.to_string());
            let mut setup = setup();
            setup.transport = transport;
            let mut player = Player::new(&gpu, SIZE, setup, Pace::Simulated).unwrap();
            player.play(&steps, Some(&folder)).unwrap();
            // Not only what is seen: also what it took.
            let stats = player.game.terrain_stats();
            player.close().unwrap();
            let read = |name| std::fs::read(folder.join(name)).unwrap();
            let run = (read("start.png"), read("later.png"), stats);
            assert!(run.0 != run.1);
            match &first {
                None => first = Some(run),
                Some(first) => assert!(*first == run, "run {i}, {transport:?}"),
            }
        }
    }

    /// On foot: over hills, sneaking, into the sea, and off a great height. The server, which
    /// checks every step, agrees with all of it.
    #[test]
    fn a_walk_is_not_corrected_in_either_transport() {
        let Some(gpu) = testing::gpu() else { return };
        let steps = parse(
            r#"[
                WaitLoaded,
                Walk(seconds: 1.0, forward: false),
                Look(yaw: 30.0, pitch: -10.0),
                Walk(seconds: 5.0),
                Look(yaw: 120.0, pitch: -10.0),
                Walk(seconds: 4.0, sprint: true, jump: true),
                Look(yaw: 210.0, pitch: -10.0),
                Walk(seconds: 2.0, sneak: true),
                Look(yaw: 300.0, pitch: -10.0),
                Walk(seconds: 8.0, jump: true),
                Fly(seconds: 1.0, sprint: true, climb: 1.0),
                Walk(seconds: 2.0),
                Teleport(10.5, 250.0, 10.5),
                WaitLoaded,
                Walk(seconds: 5.0, forward: false),
                Walk(seconds: 1.0),
                Expect(Corrections(0)),
            ]"#,
        );
        let steps = steps.unwrap();
        let mut ends = Vec::new();
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let mut setup = setup();
            setup.transport = transport;
            // Nobody looks at these frames, and there are many of them.
            setup.view = ViewDistance::new(2);
            let mut player = Player::new(&gpu, (32, 18), setup, Pace::Simulated).unwrap();
            player.play(&steps[..1], None).unwrap();
            let start = player.game.client().player.position;
            player.play(&steps[1..10], None).unwrap();
            let walked = player.game.client().player.position;
            // Far enough to have met something, and still on foot.
            assert!(walked.distance(start) > 20.0, "{start} {walked}");
            assert!(!player.game.client().player.is_flying());
            player.play(&steps[10..], None).unwrap();
            let end = player.game.client().player.position;
            // Down from the sky, onto the ground.
            assert!(end.y < 100.0, "{end}");
            ends.push((walked, end));
            player.close().unwrap();
        }
        assert_eq!(ends[0], ends[1]);
    }

    /// Makes the same world, but takes its time, and never the same.
    struct Moody(Arc<dyn ColumnGenerator>);

    impl ColumnGenerator for Moody {
        fn generate(&self, pos: ColumnPos) -> Column {
            let column = self.0.generate(pos);
            let mood = (pos.x * 7 + pos.z * 13).rem_euclid(5) as u64;
            std::thread::sleep(Duration::from_micros(mood * 700));
            column
        }

        fn fill_biomes(&self, column: &mut Column) {
            self.0.fill_biomes(column);
        }

        fn spawn_point(&self) -> BlockPos {
            self.0.spawn_point()
        }

        fn version(&self) -> u32 {
            self.0.version()
        }
    }

    /// So fast that the first columns are there before the last are asked for.
    struct Nothing;

    impl ColumnGenerator for Nothing {
        fn generate(&self, pos: ColumnPos) -> Column {
            Column::empty(pos)
        }

        fn spawn_point(&self) -> BlockPos {
            BlockPos::default()
        }

        fn version(&self) -> u32 {
            1
        }
    }

    /// Pictures only show the end. This looks at every frame on the way there.
    #[test]
    fn how_fast_the_workers_are_changes_no_frame() {
        let Some(gpu) = testing::gpu() else { return };
        let run = |terrain: bool, moody: bool| {
            let mut setup = setup();
            if !terrain {
                setup.generator = Arc::new(Nothing);
            }
            if moody {
                setup.generator = Arc::new(Moody(setup.generator));
            }
            let mut player = Player::new(&gpu, SIZE, setup, Pace::Simulated).unwrap();
            let mut frames = Vec::new();
            for i in 0..40 {
                if i == 20 {
                    player.game.client_mut().player.position.x += 150.0;
                }
                player.frame().unwrap();
                let world = player.game.client().world.stats();
                assert_eq!(world.meshing, 0, "frame {i}");
                frames.push((world, player.game.terrain_stats()));
            }
            player.close().unwrap();
            frames
        };
        for terrain in [true, false] {
            let quick = run(terrain, false);
            assert_eq!(quick[39].1.quads > 0, terrain);
            for (i, (a, b)) in quick.iter().zip(run(terrain, true)).enumerate() {
                assert_eq!(*a, b, "frame {i}");
            }
        }
    }

    /// Old worlds do not say which biomes they have. The generator does, also from inside of what
    /// is put around it here and for every script.
    #[test]
    fn an_old_world_gets_its_biomes_in_a_script_too() {
        let Some(gpu) = testing::gpu() else { return };
        let pos = ColumnPos::new(0, 0);
        let mark = BlockPos::new(3, 200, 5);
        for moody in [false, true] {
            for transport in [TransportKind::Local, TransportKind::Serialized] {
                let folder = tempfile::tempdir().unwrap();
                let mut setup = setup();
                setup.transport = transport;
                setup.view = ViewDistance::new(2);
                let bricks = setup.content.blocks.state("bricks").unwrap();
                let new = setup.generator.generate(pos);
                assert!(!new.biomes().contains(&BiomeId::UNKNOWN));
                let mut old = new.clone();
                old.set(mark, bricks);
                old.biomes_mut().fill(BiomeId::UNKNOWN);
                let mut store = RedbStore::open(folder.path(), &setup.content).unwrap();
                store.save_columns(&[Arc::new(old)]).unwrap();
                drop(store);

                setup.keep_in(folder.path(), None).unwrap();
                if moody {
                    setup.generator = Arc::new(Moody(setup.generator));
                }
                let mut player = Player::new(&gpu, (32, 18), setup, Pace::Simulated).unwrap();
                player.play(&[Step::WaitLoaded], None).unwrap();
                let world = &player.game.client().world;
                assert_eq!(world.block(mark), Some(bricks), "not the saved column");
                let biomes = world.column(pos).unwrap().biomes();
                assert!(biomes == new.biomes(), "moody: {moody}, {transport:?}");
                player.close().unwrap();
            }
        }
    }

    /// A new world in a script begins at noon, and goes wherever the script sends it.
    #[test]
    fn a_script_sets_the_time() {
        let Some(gpu) = testing::gpu() else { return };
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let mut setup = setup();
            setup.transport = transport;
            setup.view = ViewDistance::new(2);
            let mut player = Player::new(&gpu, (32, 18), setup, Pace::Simulated).unwrap();
            let time = |player: &Player| player.game.client().time().0;
            player.play(&[], None).unwrap();
            assert!(time(&player).abs_diff(NOON.0) < 10, "{}", time(&player));
            // Forwards and backwards, and to another day.
            for to in [18_000, 0, 3 * DAY_TICKS + 12_000] {
                let steps = [Step::SetTime(WorldTime(to)), Step::WaitTicks(40)];
                player.play(&steps, None).unwrap();
                assert!(
                    time(&player).abs_diff(to + 40) < 10,
                    "{} after {to}",
                    time(&player)
                );
            }
            player.close().unwrap();
        }
    }

    /// Sand that is on its way down when the game quits lands after it is opened again, once.
    #[test]
    fn a_script_quits_and_comes_back_to_what_was_going_on() {
        let Some(gpu) = testing::gpu() else { return };
        let steps = parse(
            r#"[
                WaitLoaded,
                Teleport(4.5, 69.0, 1.5),
                Take("bricks"),
                Look(yaw: -90.0, pitch: -52.6), Place, WaitTicks(1),
                Look(yaw: -90.0, pitch: -39.0), Place, WaitTicks(1),
                Look(yaw: -90.0, pitch: -17.2), Place, WaitTicks(1),
                Expect(Block(x: 2, y: 70, z: 1, is: "bricks")),
                Take("sand"),
                Teleport(2.5, 69.0, 4.5),
                Look(yaw: 0.0, pitch: -2.7),
                Place, WaitTicks(4),
                Expect(Block(x: 2, y: 68, z: 2, is: "air")),
                Expect(Block(x: 2, y: 70, z: 2, is: "air")),
                Reload,
                WaitLoaded,
                WaitTicks(40),
                Expect(Block(x: 2, y: 68, z: 2, is: "sand")),
                Expect(Block(x: 2, y: 69, z: 2, is: "air")),
                Expect(Refused(0)),
            ]"#,
        )
        .unwrap();
        assert!(reloads(&steps) && !reloads(&steps[..10]));
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let folder = tempfile::tempdir().unwrap();
            let open = |keep| {
                let mut setup = setup();
                setup.transport = transport;
                setup.view = ViewDistance::new(2);
                if keep {
                    setup.keep_in(folder.path(), None).unwrap();
                }
                Player::new(&gpu, (64, 36), setup, Pace::Simulated).unwrap()
            };
            let mut player = open(true);
            player.play(&steps, None).unwrap();
            player.close().unwrap();
            // Nothing would be there to come back to.
            let error = open(false).play(&[Step::Reload], None).unwrap_err();
            assert!(format!("{error:#}").contains("not kept"), "{error:#}");
        }
    }

    #[test]
    fn a_wrong_expectation_names_its_step() {
        let Some(gpu) = testing::gpu() else { return };
        for wrong in [
            "Columns(5000)",
            "Quads(99000000)",
            "Near(x: 0.0, y: 9000.0, z: 0.0, within: 9.0)",
            r#"Block(x: 0, y: 200, z: 0, is: "stone")"#,
            // Neither a block nor a value that there is.
            r#"Block(x: 0, y: 200, z: 0, is: "no_such_block")"#,
            r#"Block(x: 0, y: 200, z: 0, is: "log[axis=w]")"#,
        ] {
            let steps = parse(&format!("[WaitLoaded, Expect({wrong})]")).unwrap();
            let mut player = Player::new(&gpu, SIZE, setup(), Pace::Simulated).unwrap();
            let error = player.play(&steps, None).unwrap_err();
            assert!(error.to_string().contains("step 2"), "{error:#}");
        }
    }

    /// Terrain that takes long to make.
    struct Slow;

    const EACH: Duration = Duration::from_millis(40);

    impl ColumnGenerator for Slow {
        fn generate(&self, pos: ColumnPos) -> Column {
            std::thread::sleep(EACH);
            Column::empty(pos)
        }

        fn spawn_point(&self) -> BlockPos {
            std::thread::sleep(EACH);
            BlockPos::default()
        }

        fn version(&self) -> u32 {
            1
        }
    }

    /// The way the window closes. At a hundred columns per worker, making them all would take
    /// far longer than allowed.
    #[test]
    fn a_game_closes_at_once_whatever_it_is_doing() {
        let Some(gpu) = testing::gpu() else { return };
        for frames in [0, 1, 6, 30] {
            let mut setup = setup();
            setup.view = ViewDistance::new(30);
            setup.generator = Arc::new(Slow);
            let mut player = Player::new(&gpu, SIZE, setup, Pace::RealTime).unwrap();
            for _ in 0..frames {
                player.frame().unwrap();
            }
            let started = Instant::now();
            player.close().unwrap();
            let took = started.elapsed();
            assert!(
                took < Duration::from_secs(1),
                "{took:?} after {frames} frames"
            );
        }
    }
}
