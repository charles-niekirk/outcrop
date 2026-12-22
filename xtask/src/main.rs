//! Developer tasks. Run with `cargo xtask <task>`.
//!
//! Each task is one module plus one line in [`Task`] and one in [`main`].

mod check;

use anyhow::Result;
use clap::Parser;

#[derive(Debug, Parser)]
enum Task {
    /// Everything CI checks: formatting, lints, tests, licences. Run before every push.
    Check(check::Args),
}

fn main() -> Result<()> {
    match Task::parse() {
        Task::Check(args) => check::run(&args),
    }
}
