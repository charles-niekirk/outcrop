//! `cargo xtask bench`: builds the game, runs one of its benchmarks and judges the result. See
//! `docs/BUDGETS.md`.

mod budgets;
#[path = "../../../benches/format.rs"]
mod format;
mod machine;
mod results;

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use format::Record;

/// The longest the whole flythrough should take, without the build.
const LONGEST: Duration = Duration::from_secs(90);

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    bench: Bench,
}

#[derive(Debug, clap::Subcommand)]
enum Bench {
    /// A scripted flight at view distance 16 in 2560x1440, judged by the budgets.
    Flythrough(Files),
    /// Ticks of the server.
    Tick {
        #[command(flatten)]
        files: Files,
        /// Mobs around the player, once there are any (PR-501).
        #[arg(long, value_name = "N", default_value_t = 0)]
        mobs: u32,
    },
    /// The counts of a small scene, which must be as committed. No timings. For CI.
    Counters {
        /// Write what is counted now as the expected counts.
        #[arg(long)]
        update: bool,
    },
}

#[derive(Debug, clap::Args)]
struct Files {
    /// Keep the result as benches/results/NAME.ron.
    #[arg(long, value_name = "NAME")]
    save: Option<String>,
    /// Show how the result differs from benches/results/NAME.ron.
    #[arg(long, value_name = "NAME")]
    compare: Option<String>,
}

pub fn run(args: &Args) -> Result<()> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    // The workspace, without a `..` in what is printed.
    let root = manifest.parent().unwrap_or(manifest).to_owned();
    match &args.bench {
        Bench::Flythrough(files) => timed(&root, "flythrough", 0, files),
        Bench::Tick { files, mobs } => timed(&root, "tick", *mobs, files),
        Bench::Counters { update } => counters(&root, *update),
    }
}

fn timed(root: &Path, bench: &str, mobs: u32, files: &Files) -> Result<()> {
    let folder = root.join("benches/results");
    // Before the minutes of work that a wrong name would waste.
    let save = (files.save.as_deref())
        .map(|name| results::to_save(&folder, name))
        .transpose()?;
    let old = (files.compare.as_deref())
        .map(|name| results::load(&results::saved(&folder, name)?))
        .transpose()?;
    let budgets = budgets::parse(
        &std::fs::read_to_string(root.join("benches/budgets.ron"))
            .context("cannot read benches/budgets.ron")?,
    )?;

    let load = machine::load();
    println!("{}", machine::describe_load(load));
    let program = build(root, true)?;
    let compilers = machine::compilers();
    if let Some(warning) = machine::warning(load, &compilers) {
        println!("\nWARNING: {warning}\nTimes measured now cannot be trusted.\n");
    } else {
        println!("No compiler is running.");
    }

    let work = work_folder(&program)?;
    let started = Instant::now();
    let record = match bench {
        "flythrough" => {
            let memory = work.join("memory.txt");
            println!("flying: times, about 45 s");
            let mut record = play(&program, bench, &["--half", "times"], &work, Some(&memory))?;
            println!("flying: counts");
            let counts = play(&program, bench, &["--half", "counts"], &work, None)?;
            merge(&mut record, counts)?;
            if let Some((gigabytes, measure)) = machine::peak_memory(&memory)? {
                record.values.insert("memory_gb".into(), gigabytes);
                record.info.insert("memory".into(), measure.into());
            }
            record
        }
        _ => play(&program, bench, &["--mobs", &mobs.to_string()], &work, None)?,
    };
    let took = started.elapsed();
    // A build may have started while we were measuring.
    let mut compilers = compilers;
    let later = machine::compilers();
    if let Some(warning) = machine::warning(None, &later) {
        println!("\nWARNING: after the run, {warning}\nThese times cannot be trusted.");
    }
    compilers.extend(later);
    compilers.sort_unstable();
    compilers.dedup();

    let mut record = record;
    machine::describe(root, &mut record.info);
    record
        .info
        .insert("load before the build".into(), machine::describe_load(load));
    record.info.insert(
        "compilers running".into(),
        if compilers.is_empty() {
            "none seen".into()
        } else {
            compilers.join(", ")
        },
    );

    let (table, failed) = budgets::table(&budgets, &record);
    print(&record);
    println!("\n{table}");
    println!("the run took {:.0} s without the build", took.as_secs_f64());
    if bench == "flythrough" && took > LONGEST {
        println!(
            "WARNING: that is over the {} s it may take",
            LONGEST.as_secs()
        );
    }
    if let Some(old) = old {
        println!(
            "\ncompared with the saved result:\n{}",
            results::compare(&old, &record)?
        );
    }
    // Also when a budget is missed: results are kept as measured.
    if let Some(path) = save {
        let replaced = path.exists();
        results::write(&path, &record)?;
        println!(
            "saved as {}{}",
            path.display(),
            if replaced {
                ", replacing what was there"
            } else {
                ""
            }
        );
    }
    ensure!(failed.is_empty(), "budgets not met: {}", failed.join("; "));
    Ok(())
}

fn print(record: &Record) {
    println!();
    for (name, text) in &record.info {
        println!("{name}: {text}");
    }
    println!("\nmeasured");
    for (name, value) in &record.values {
        println!("  {name:<32} {value:>14.3}");
    }
    println!("counted");
    for (name, value) in &record.counters {
        println!("  {name:<32} {value:>14}");
    }
    for note in &record.notes {
        println!("  {note}");
    }
}

fn counters(root: &Path, update: bool) -> Result<()> {
    let expected = results::saved(&root.join("benches/results"), results::EXPECTED_COUNTS)?;
    let old = (!update).then(|| results::load(&expected)).transpose()?;
    let program = build(root, false)?;
    let work = work_folder(&program)?;
    let mut record = play(&program, "counters", &[], &work, None)?;
    // Only counts are committed: the rest differs between machines.
    record.info.clear();
    record.values.clear();
    let Some(old) = old else {
        results::write(&expected, &record)?;
        println!("wrote {}", expected.display());
        return Ok(());
    };
    let differing = results::differing_counters(&old, &record);
    for line in &differing {
        println!("{line}");
    }
    ensure!(
        differing.is_empty(),
        "{} counters of the small scene have changed. If that is meant, run `cargo xtask bench \
         counters --update` and commit {}",
        differing.len(),
        expected.display()
    );
    println!("all {} counters are as expected", record.counters.len());
    Ok(())
}

fn merge(into: &mut Record, more: Record) -> Result<()> {
    ensure!(
        into.bench == more.bench,
        "the two halves do not belong together"
    );
    into.info.extend(more.info);
    into.values.extend(more.values);
    into.counters.extend(more.counters);
    into.notes.extend(more.notes);
    Ok(())
}

/// Where the runs write, next to the game.
fn work_folder(program: &Path) -> Result<PathBuf> {
    let folder = program.with_file_name("bench");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Builds the game, for release with the allocation counter, and says where cargo put it.
/// Guessing that from the environment can miss, and run a binary of an earlier build.
fn build(root: &Path, release: bool) -> Result<PathBuf> {
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo
        .args(["build", "--locked", "--package", "outcrop"])
        .arg("--message-format=json-render-diagnostics")
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit());
    if release {
        cargo.args(["--release", "--features", "count-allocations"]);
    }
    let output = cargo.output().context("could not start cargo")?;
    ensure!(output.status.success(), "the game does not build");
    executable(&String::from_utf8_lossy(&output.stdout))
        .context("cargo did not say where it put the game")
}

/// The path of the game among cargo's messages, one JSON object on each line.
fn executable(messages: &str) -> Option<PathBuf> {
    messages.lines().find_map(|line| {
        let message: serde_json::Value = serde_json::from_str(line).ok()?;
        let target = message.get("target")?;
        let is_game = message.get("reason")? == "compiler-artifact"
            && target.get("name")? == "outcrop"
            && target
                .get("kind")?
                .as_array()?
                .iter()
                .any(|kind| kind == "bin");
        let path = message.get("executable")?.as_str()?;
        is_game.then(|| PathBuf::from(path))
    })
}

/// Runs one benchmark of the game and reads what it wrote. With `memory`, macOS writes there
/// what the process used.
fn play(
    program: &Path,
    bench: &str,
    more: &[&str],
    work: &Path,
    memory: Option<&Path>,
) -> Result<Record> {
    let out = work.join(format!("{bench}.ron"));
    let mut command = match memory.filter(|_| cfg!(target_os = "macos")) {
        Some(memory) => {
            let mut command = Command::new("/usr/bin/time");
            command.arg("-l").arg("-o").arg(memory).arg(program);
            command
        }
        None => Command::new(program),
    };
    command
        .args(["--bench", bench])
        .args(more)
        .arg("--out")
        .arg(&out)
        .env("RUST_LOG", "warn,wgpu_hal=error,egui_wgpu=error")
        .stdin(Stdio::null());
    finish(command, &out, bench)
}

/// Fails if the program fails, or leaves no result of this run behind.
fn finish(mut command: Command, out: &Path, bench: &str) -> Result<Record> {
    match std::fs::remove_file(out) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("cannot remove an old result"),
    }
    let status = command.status().context("could not start the game")?;
    if !status.success() {
        bail!("the benchmark {bench} failed: {status}");
    }
    ensure!(out.is_file(), "the benchmark {bench} wrote no result");
    let record = results::load(out)?;
    ensure!(record.bench == bench, "the result is of {:?}", record.bench);
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This test program stands in for the game.
    fn program(argument: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .arg(argument)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    #[test]
    fn the_game_is_where_cargo_says() {
        let artifact = |name: &str, kind: &str, path: &str| {
            format!(
                r#"{{"reason":"compiler-artifact","target":{{"name":"{name}","kind":["{kind}"]}},"executable":{path}}}"#
            )
        };
        let messages = [
            "not JSON".to_owned(),
            artifact("outcrop", "custom-build", r#""/t/build-script""#),
            artifact("outcrop", "lib", "null"),
            artifact("xtask", "bin", r#""/t/xtask""#),
            artifact("outcrop", "bin", r#""/elsewhere/release/outcrop""#),
            r#"{"reason":"build-finished","success":true}"#.to_owned(),
        ];
        assert_eq!(
            executable(&messages.join("\n")),
            Some(PathBuf::from("/elsewhere/release/outcrop"))
        );
        assert_eq!(executable(&messages[..4].join("\n")), None);
    }

    #[test]
    fn a_crash_and_a_missing_result_are_errors() {
        let folder = tempfile::tempdir().unwrap();
        let out = folder.path().join("tick.ron");
        let error = finish(program("--no-such-option"), &out, "tick").unwrap_err();
        assert!(error.to_string().contains("failed"), "{error:#}");

        // What an earlier run left does not count.
        let old = Record {
            format: format::FORMAT,
            bench: "tick".into(),
            ..Record::default()
        };
        results::write(&out, &old).unwrap();
        let error = finish(program("--list"), &out, "tick").unwrap_err();
        assert!(error.to_string().contains("no result"), "{error:#}");
    }
}
