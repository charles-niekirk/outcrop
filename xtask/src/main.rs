//! Developer tasks. Run with `cargo xtask <task>`.
//!
//! Each task is one module plus one line in [`Task`] and one in [`main`].

mod bench;
mod check;
mod textures;

use anyhow::Result;
use clap::Parser;

#[derive(Debug, Parser)]
enum Task {
    /// Everything CI checks: formatting, lints, tests, licences. Run before every push.
    Check(check::Args),
    /// Measures speed and judges it by the budgets. See docs/BUDGETS.md.
    Bench(bench::Args),
    /// Paints the textures of the base pack.
    Textures(textures::Args),
}

fn main() -> Result<()> {
    match Task::parse() {
        Task::Check(args) => check::run(&args),
        Task::Bench(args) => bench::run(&args),
        Task::Textures(args) => textures::run(&args),
    }
}
