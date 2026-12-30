//! The Outcrop game.

mod assets;
mod bench;
mod game;
mod host;
mod overlay;
mod report;
mod script;
mod shell;
mod window;
mod worker;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, ensure};
use clap::{Parser, ValueEnum, builder::RangedI64ValueParser};
use outcrop_audio::AudioEngine;
use outcrop_client::{MAX_VIEW_DISTANCE, MIN_VIEW_DISTANCE, ViewDistance};
use outcrop_content::Content;
use outcrop_render::Gpu;
use outcrop_sim::TransportKind;
use tracing_subscriber::EnvFilter;

use game::Setup;
use script::{Pace, Player, Step};
use shell::{Options, Start};
use worker::Folders;

/// How far a world that is named on the command line is seen where there are no settings, as in
/// headless runs.
const VIEW_DISTANCE: u8 = 16;

#[derive(Debug, Parser)]
#[command(version, about)]
struct Args {
    /// What the terrain is made from. The same number always gives the same world. A world that
    /// is there already keeps its own; a new one gets 1.
    #[arg(long)]
    seed: Option<u64>,
    /// The folder of the world to play, which is made if it is not there. With neither this nor
    /// --seed, the window begins with the menu, and runs that are headless or end by themselves
    /// keep nothing.
    #[arg(long, value_name = "DIR", conflicts_with = "bench")]
    world: Option<PathBuf>,
    /// How far to see, in columns of 32 blocks. In a window this stands in for the setting.
    #[arg(long, value_name = "COLUMNS", value_parser = view_distances())]
    view_distance: Option<u8>,
    /// How the client and the server in this process talk.
    #[arg(long, value_enum, default_value_t = Transport::Local)]
    transport: Transport,
    /// The folder that holds the content pack `base`.
    #[arg(long, value_name = "DIR")]
    assets: Option<PathBuf>,

    /// Run without a window: take one picture, or play a script.
    #[arg(long, conflicts_with = "frames")]
    headless: bool,
    /// Play this script, a RON list of steps such as those in `demos`.
    #[arg(long, value_name = "FILE", requires = "headless")]
    script: Option<PathBuf>,
    /// Where pictures go: a PNG file for the view from the starting point, or with --script the
    /// folder for its pictures.
    #[arg(long, value_name = "PATH", requires = "headless")]
    screenshot: Option<PathBuf>,
    /// Play the script by the clock on the wall instead of its own, and log what the frames
    /// cost. Runs then no longer repeat exactly.
    #[arg(long, requires = "script")]
    realtime: bool,
    /// Image size for --headless.
    #[arg(long, value_name = "WxH", default_value = "1280x720", value_parser = parse_size)]
    size: (u32, u32),
    /// Show the developer overlay in pictures too. It shows times, which differ between runs.
    #[arg(long)]
    overlay: bool,

    /// A folder for worlds, settings and deleted worlds, in place of the system's.
    #[arg(long, value_name = "DIR", conflicts_with_all = ["headless", "bench"])]
    data: Option<PathBuf>,
    /// Begin with the menu even with --frames. Without --data, everything goes to a folder that
    /// is gone afterwards.
    #[arg(long, conflicts_with_all = ["headless", "world", "seed", "bench"])]
    menu: bool,

    /// Close the window after this many frames. For smoke tests.
    #[arg(long, value_name = "N")]
    frames: Option<u32>,

    #[command(flatten)]
    bench: bench::Options,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Transport {
    /// Share memory.
    Local,
    /// Encode every message, as for a network.
    Serialized,
}

fn view_distances() -> RangedI64ValueParser<u8> {
    RangedI64ValueParser::new().range(i64::from(MIN_VIEW_DISTANCE)..=i64::from(MAX_VIEW_DISTANCE))
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    s.split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .filter(|(w, h)| (1..=8192).contains(w) && (1..=8192).contains(h))
        .ok_or_else(|| "expected a size such as 1280x720, at most 8192x8192".into())
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            // egui complains that the overlay brings its own glyphs and draws to an sRGB target.
            EnvFilter::new(
                "info,wgpu_core=warn,wgpu_hal=warn,naga=warn,egui_wgpu=error,epaint::text=off",
            )
        }))
        .init();
    let args = Args::parse();
    if args.bench.bench.is_some() {
        return bench::run(&args.bench, assets::packs(args.assets.as_deref())?);
    }
    let packs = assets::packs(args.assets.as_deref())?;
    let transport = match args.transport {
        Transport::Local => TransportKind::Local,
        Transport::Serialized => TransportKind::Serialized,
    };
    if args.headless {
        let mut setup = setup(&args, packs)?;
        setup.transport = transport;
        return headless(&args, setup);
    }

    // Gone when this function returns.
    let temporary;
    let folders = match &args.data {
        Some(data) => Some(Folders::below(data)),
        // What only runs for a while leaves the player's own things alone.
        None if args.frames.is_some() && args.menu => {
            temporary = tempfile::tempdir().context("cannot make a temporary folder")?;
            Some(Folders::below(temporary.path()))
        }
        None if args.frames.is_some() => None,
        None if starts_at_title(&args) => Some(Folders::of_the_system()?),
        // A world that was named can be played without them.
        None => Folders::of_the_system().ok(),
    };
    let (content, start) = if starts_at_title(&args) {
        (Content::load(&packs)?, Start::Title)
    } else {
        let mut setup = setup(&args, packs.clone())?;
        setup.transport = transport;
        (Arc::clone(&setup.content), Start::World(Box::new(setup)))
    };
    let options = Options {
        packs,
        content,
        folders,
        transport,
        view: args.view_distance.map(ViewDistance::new),
        audio: AudioEngine::silent(),
    };
    window::run(options, start, args.frames)
}

/// Whether the window begins with the menu: unless it was told which world to play, or only runs
/// for a while.
fn starts_at_title(args: &Args) -> bool {
    args.menu || (args.world.is_none() && args.seed.is_none() && args.frames.is_none())
}

/// The world that the command line names.
fn setup(args: &Args, packs: Vec<PathBuf>) -> Result<Setup> {
    let mut setup = Setup::new(
        packs,
        args.seed.unwrap_or(1),
        ViewDistance::new(args.view_distance.unwrap_or(VIEW_DISTANCE)),
    )?;
    let default = || match &args.data {
        Some(data) => Some(Folders::below(data).worlds.join("world")),
        None => outcrop_save::default_world_dir(),
    };
    if let Some(dir) = world_dir(args, default)? {
        setup.keep_in(&dir, args.seed)?;
    }
    Ok(setup)
}

/// Where the world is kept, if anywhere.
fn world_dir(args: &Args, default: impl FnOnce() -> Option<PathBuf>) -> Result<Option<PathBuf>> {
    if let Some(dir) = &args.world {
        return Ok(Some(dir.clone()));
    }
    // Scripts, pictures and smoke tests leave no trace.
    if args.headless || args.frames.is_some() {
        return Ok(None);
    }
    // Not keeping it without saying so would lose what the player does.
    let dir = default().context("the system does not say where to keep worlds: give --world DIR");
    dir.map(Some)
}

fn headless(args: &Args, mut setup: Setup) -> Result<()> {
    let steps = args.script.as_deref().map(script::load).transpose()?;
    let pictures = args.screenshot.as_deref();
    if let Some(steps) = &steps
        && script::takes_pictures(steps)
    {
        ensure!(
            pictures.is_some(),
            "the script takes pictures: say where they go with --screenshot DIR"
        );
    }
    // Gone when this function returns.
    let temporary = (steps.as_deref())
        .is_some_and(|steps| script::reloads(steps) && setup.store.is_none())
        .then(tempfile::tempdir)
        .transpose()
        .context("cannot make a folder for a world to reload")?;
    if let Some(folder) = &temporary {
        setup.keep_in(folder.path(), args.seed)?;
    }
    let pace = if args.realtime {
        Pace::RealTime
    } else {
        Pace::Simulated
    };
    let gpu = Gpu::headless()?;
    let mut player = Player::new(&gpu, args.size, setup, pace)?;
    player.show_overlay(args.overlay);
    match steps {
        Some(steps) => {
            if let Some(folder) = pictures {
                script::make_folder(folder)?;
            }
            player.play(&steps, pictures)?;
        }
        None => {
            let file = pictures.context("say where the picture goes with --screenshot FILE")?;
            // The start faces north. Off the axes there is more to see.
            let look = Step::Look {
                yaw: 30.0,
                pitch: -10.0,
            };
            player.play(&[look], None)?;
            player.screenshot(Path::new(file))?;
        }
    }
    player.close()
}

#[cfg(test)]
mod tests {
    use outcrop_render::testing;

    use super::*;

    fn parse(line: &str) -> Result<Args, clap::Error> {
        Args::try_parse_from(["outcrop"].into_iter().chain(line.split_whitespace()))
    }

    #[test]
    fn options_that_make_no_sense_together_are_refused() {
        for good in [
            "",
            "--frames 5 --seed 9 --view-distance 30 --transport serialized",
            "--headless --screenshot out/a.png --size 64x64",
            "--headless --script a.ron --screenshot out",
            "--headless --script a.ron --realtime",
            "--headless --script a.ron --world w --seed 3",
            "--data d --menu",
            "--menu --frames 5",
            "--data d --world w",
            "--bench flythrough --out a.ron --half times",
        ] {
            assert!(parse(good).is_ok(), "{good}");
        }
        for bad in [
            "--screenshot a.png",
            "--script a.ron",
            "--headless --screenshot a.png --realtime",
            "--headless --screenshot a.png --frames 3",
            "--headless --screenshot a.png --size 0x7",
            "--view-distance 1",
            "--view-distance 31",
            "--transport pigeon",
            "--bench flythrough",
            "--bench tick --out a.ron --headless",
            "--bench tick --out a.ron --seed 2",
            "--bench tick --out a.ron --world w",
            "--out a.ron",
            "--menu --world w",
            "--menu --seed 3",
            "--menu --headless --screenshot a.png",
            "--data d --headless --screenshot a.png",
            "--data d --bench tick --out a.ron",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_window_begins_with_the_menu_unless_told_what_to_do() {
        let title = |line| starts_at_title(&parse(line).unwrap());
        for line in ["", "--data d", "--view-distance 8", "--menu --frames 5"] {
            assert!(title(line), "{line}");
        }
        for line in ["--world w", "--seed 3", "--frames 5"] {
            assert!(!title(line), "{line}");
        }
    }

    #[test]
    fn only_a_window_to_play_in_has_a_world_of_its_own() {
        let dir = |line| {
            let default = || Some(PathBuf::from("default"));
            world_dir(&parse(line).unwrap(), default).unwrap()
        };
        assert_eq!(dir(""), Some("default".into()));
        assert_eq!(dir("--world w"), Some("w".into()));
        assert_eq!(dir("--frames 5"), None);
        assert_eq!(dir("--headless --screenshot a.png"), None);
        assert_eq!(dir("--headless --script a.ron --world w"), Some("w".into()));
        assert!(world_dir(&parse("").unwrap(), || None).is_err());
    }

    /// Runs of a script one after the other in the same folder, which is a temporary one.
    #[test]
    fn a_script_finds_the_world_as_it_was_left() {
        let Some(gpu) = testing::gpu() else { return };
        let folder = tempfile::tempdir().unwrap();
        for transport in [TransportKind::Local, TransportKind::Serialized] {
            let dir = folder.path().join(format!("{transport:?}"));
            let open = |seed| {
                let packs = assets::packs(None).unwrap();
                let mut setup = Setup::new(packs, 1, ViewDistance::new(2)).unwrap();
                setup.transport = transport;
                setup.keep_in(&dir, seed).map(|()| setup)
            };
            let play = |setup, steps: &[Step]| {
                let mut player = Player::new(&gpu, (64, 64), setup, Pace::Simulated).unwrap();
                player.play(steps, None).unwrap();
                player.close().unwrap();
            };
            let steps = [
                Step::Teleport(100.5, 150.0, -40.25),
                Step::Look {
                    yaw: 90.0,
                    pitch: -20.0,
                },
                Step::WaitTicks(3),
            ];
            play(open(Some(7)).unwrap(), &steps);

            let error = open(Some(8)).err().unwrap().to_string();
            assert!(error.contains("seed 7"), "{error}");
            let again = open(None).unwrap();
            assert_eq!(again.seed, 7);
            let near = script::Expectation::Near {
                x: 100.5,
                y: 150.0,
                z: -40.25,
                within: 0.001,
            };
            play(again, &[Step::Expect(near)]);
        }
    }

    /// What a player digs and builds is there again, also what they did right before leaving.
    #[test]
    fn what_was_broken_and_placed_is_still_so_after_a_restart() {
        let Some(gpu) = testing::gpu() else { return };
        let folder = tempfile::tempdir().unwrap();
        // A tick is three frames long, and the last click may come in any of them.
        let both = [TransportKind::Local, TransportKind::Serialized];
        for (transport, phase) in both.into_iter().flat_map(|t| (0..3).map(move |i| (t, i))) {
            let dir = folder.path().join(format!("{transport:?}-{phase}"));
            let play = |steps: &[Step]| {
                let packs = assets::packs(None).unwrap();
                let mut setup = Setup::new(packs, 1, ViewDistance::new(2)).unwrap();
                setup.transport = transport;
                setup.keep_in(&dir, None).unwrap();
                let mut player = Player::new(&gpu, (64, 64), setup, Pace::Simulated).unwrap();
                player.play(steps, None).unwrap();
                player.close().unwrap();
            };
            let look = |yaw, pitch| Step::Look { yaw, pitch };
            let block = |x, y, z, is: &str| {
                let is = is.to_owned();
                Step::Expect(script::Expectation::Block { x, y, z, is })
            };
            // A plant and the ground below it, a log that stands and one that lies against it.
            let there = |[plant, ground, standing, lying]: [&str; 4]| {
                [
                    block(1, 68, 0, plant),
                    block(1, 67, 0, ground),
                    block(2, 68, 1, standing),
                    block(1, 68, 1, lying),
                ]
            };
            let built = there(["air", "air", "log[axis=y]", "log[axis=x]"]);

            let mut steps = vec![Step::WaitLoaded];
            steps.extend(there(["grass_tuft", "grass_block", "air", "air"]));
            steps.extend([
                Step::Teleport(1.5, 69.0, 1.5),
                look(0.0, -65.0),
                Step::Break,
                Step::Break,
                Step::Take("log".into()),
                look(90.0, -65.0),
                Step::Place,
                Step::WaitTicks(2),
                look(90.0, -76.7),
            ]);
            // Each draws one frame, since all is there.
            steps.extend((0..phase).map(|_| Step::WaitLoaded));
            steps.push(Step::Place);
            steps.extend(built.clone());
            play(&steps);

            // Twice, since the first time also writes what it has read.
            for _ in 0..2 {
                let mut steps = vec![Step::WaitLoaded];
                steps.extend(built.clone());
                play(&steps);
            }
        }
    }
}
