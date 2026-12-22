use std::{
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail};

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Reformat the code instead of only checking it.
    #[arg(long)]
    fix: bool,
}

struct Step {
    name: &'static str,
    command: Command,
}

struct Report {
    name: &'static str,
    output: Output,
    took: Duration,
}

/// Runs the steps side by side and prints the output of those that failed.
pub fn run(args: &Args) -> Result<()> {
    if args.fix {
        let status = cargo(["fmt", "--all"]).status()?;
        if !status.success() {
            bail!("cargo fmt failed");
        }
    }

    // Two builds run at once, so each gets half the cores unless the user chose a number.
    let cores = thread::available_parallelism().map_or(2, usize::from);
    let jobs = std::env::var("CARGO_BUILD_JOBS").unwrap_or((cores / 2).max(1).to_string());

    // Clippy gets its own target directory: sharing one would make it wait for the tests.
    let mut clippy = cargo(["clippy", "--workspace", "--all-targets", "--locked"]);
    clippy
        .args(["--target-dir", "target/clippy", "--", "-D", "warnings"])
        .env("CARGO_BUILD_JOBS", &jobs);
    let mut test = cargo(["test", "--workspace", "--locked"]);
    test.env("CARGO_BUILD_JOBS", &jobs);

    let mut steps = vec![
        Step {
            name: "fmt",
            command: cargo(["fmt", "--all", "--check"]),
        },
        Step {
            name: "clippy",
            command: clippy,
        },
        Step {
            name: "test",
            command: test,
        },
    ];
    if has_cargo_deny() {
        steps.push(Step {
            name: "deny",
            command: cargo(["deny", "--locked", "--log-level", "error", "check"]),
        });
    } else {
        println!("deny     skipped: cargo-deny is not installed (CI runs it)");
    }

    let reports: Vec<Result<Report>> = thread::scope(|scope| {
        let running: Vec<_> = steps
            .into_iter()
            .map(|step| scope.spawn(|| run_step(step)))
            .collect();
        running
            .into_iter()
            .map(|step| step.join().expect("step panicked"))
            .collect()
    });

    let mut failed = Vec::new();
    for report in reports {
        let report = report?;
        let ok = report.output.status.success();
        if !ok {
            println!("{}", String::from_utf8_lossy(&report.output.stdout));
            println!("{}", String::from_utf8_lossy(&report.output.stderr));
            failed.push(report.name);
        }
        let verdict = if ok { "ok" } else { "FAILED" };
        println!(
            "{:<8} {verdict} ({:.1} s)",
            report.name,
            report.took.as_secs_f32()
        );
    }
    if !failed.is_empty() {
        bail!("failed: {}", failed.join(", "));
    }
    Ok(())
}

fn run_step(mut step: Step) -> Result<Report> {
    let start = Instant::now();
    let output = step
        .command
        .output()
        .with_context(|| format!("could not start {}", step.name))?;
    Ok(Report {
        name: step.name,
        output,
        took: start.elapsed(),
    })
}

fn cargo<const N: usize>(args: [&str; N]) -> Command {
    let mut command = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    command.args(args).current_dir(root).stdin(Stdio::null());
    command
}

fn has_cargo_deny() -> bool {
    cargo(["deny", "--version"])
        .output()
        .is_ok_and(|output| output.status.success())
}
