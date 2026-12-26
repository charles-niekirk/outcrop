//! What the benchmark runs on, how busy that is, and what memory it took.

use std::{collections::BTreeMap, path::Path, process::Command};

use anyhow::{Context as _, Result};

/// The output of a command, if it could be had.
fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let output = Command::new(program).args(arguments).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_owned())
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// Processes that wanted to run, on average over the last minute.
pub fn load() -> Option<f64> {
    let text = if cfg!(target_os = "macos") {
        output("sysctl", &["-n", "vm.loadavg"])?
    } else {
        std::fs::read_to_string("/proc/loadavg").ok()?
    };
    first_number(&text)
}

fn first_number(text: &str) -> Option<f64> {
    text.split_whitespace().find_map(|word| word.parse().ok())
}

pub fn describe_load(load: Option<f64>) -> String {
    match load {
        Some(load) => format!("load {load:.2} on {} cores", cores()),
        None => "how busy the machine is cannot be told on this system".into(),
    }
}

/// Compilers and linkers that are running, where the system lets us look.
pub fn compilers() -> Vec<String> {
    let processes = output("ps", &["-A", "-o", "comm="]).unwrap_or_default();
    building(&processes)
}

fn building(processes: &str) -> Vec<String> {
    const BUILDERS: [&str; 8] = [
        "rustc",
        "rustdoc",
        "clippy-driver",
        "cc1",
        "cc1plus",
        "ld",
        "rust-lld",
        "clang",
    ];
    let mut found: Vec<String> = (processes.lines())
        .filter_map(|line| line.trim().rsplit('/').next())
        .filter(|name| BUILDERS.contains(name))
        .map(str::to_owned)
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// Why times measured now would be wrong, if there is a reason.
pub fn warning(load: Option<f64>, compilers: &[String]) -> Option<String> {
    if !compilers.is_empty() {
        return Some(format!("a build is running: {}", compilers.join(", ")));
    }
    let load = load?;
    (load > cores() as f64 / 4.0)
        .then(|| format!("the machine is busy: {}", describe_load(Some(load))))
}

pub fn describe(root: &Path, info: &mut BTreeMap<String, String>) {
    let cpu = if cfg!(target_os = "macos") {
        output("sysctl", &["-n", "machdep.cpu.brand_string"])
    } else {
        std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|text| {
                let line = text.lines().find(|line| line.starts_with("model name"))?;
                Some(line.split_once(':')?.1.trim().to_owned())
            })
    };
    info.insert("cpu".into(), cpu.unwrap_or_else(|| "unknown".into()));
    info.insert(
        "system".into(),
        format!("{}, {} cores", std::env::consts::OS, cores()),
    );
    let root = root.to_string_lossy();
    let git = |arguments: &[&str]| output("git", &[&["-C", &root], arguments].concat());
    if let Some(mut commit) = git(&["rev-parse", "--short=12", "HEAD"]) {
        // Saved results are not part of what was measured.
        let changed = git(&["status", "--porcelain", "--", ".", ":!benches/results"]);
        if changed.is_none_or(|changes| !changes.is_empty()) {
            commit += ", with changes that are not committed";
        }
        info.insert("commit".into(), commit);
    }
}

/// The peak memory in GB and what was measured, from what `/usr/bin/time -l` wrote. `None` where
/// the game measures itself or nobody does.
pub fn peak_memory(written: &Path) -> Result<Option<(f64, &'static str)>> {
    if !cfg!(target_os = "macos") {
        return Ok(None);
    }
    let text = std::fs::read_to_string(written).context("cannot read what `time` wrote")?;
    let bytes = footprint(&text).context("`/usr/bin/time -l` gave no peak memory footprint")?;
    Ok(Some((
        bytes / 1.0e9,
        "peak physical footprint (/usr/bin/time -l), which includes memory of the GPU",
    )))
}

fn footprint(text: &str) -> Option<f64> {
    let line = text
        .lines()
        .find(|line| line.contains("peak memory footprint"))?;
    first_number(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_system_says() {
        assert_eq!(first_number("{ 1.98 1.66 1.45 }"), Some(1.98));
        assert_eq!(first_number("0.52 0.40 0.30 1/900 4242"), Some(0.52));
        let text = "       51.78 real\n            74760192  maximum resident set size\n           435667712  peak memory footprint\n";
        assert_eq!(footprint(text), Some(435_667_712.0));
        assert_eq!(footprint("74760192  maximum resident set size"), None);
    }

    #[test]
    fn a_build_in_progress_is_warned_about() {
        let processes = "/sbin/launchd\n/opt/homebrew/bin/rustc\n  ld \n/usr/bin/yield\nrustc\n";
        let found = building(processes);
        assert_eq!(found, ["ld", "rustc"]);
        assert!(warning(Some(0.0), &found).unwrap().contains("rustc"));
        assert_eq!(warning(Some(0.0), &[]), None);
        assert!(warning(Some(10_000.0), &[]).is_some());
        assert_eq!(warning(None, &[]), None);
    }
}
