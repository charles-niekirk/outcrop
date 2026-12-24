//! The Outcrop game.

mod window;

use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use outcrop_render::{Gpu, Offscreen};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(version, about)]
struct Args {
    /// Run without a window.
    #[arg(long, requires = "screenshot")]
    headless: bool,
    /// Write the rendered image to this PNG file.
    #[arg(long, value_name = "FILE", requires = "headless")]
    screenshot: Option<PathBuf>,
    /// Image size for --headless.
    #[arg(long, value_name = "WxH", default_value = "1280x720", value_parser = parse_size)]
    size: (u32, u32),
    /// Close the window after this many frames. For smoke tests.
    #[arg(long, value_name = "N")]
    frames: Option<u32>,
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
    match args.screenshot {
        Some(path) => {
            let gpu = Gpu::headless()?;
            let target = Offscreen::new(&gpu, args.size.0, args.size.1);
            let mut renderer = window::scene(&gpu, Offscreen::FORMAT, args.size);
            renderer.render(target.view(), &window::view(0.0, renderer.aspect()));
            target.read(&gpu)?.save_png(&path)?;
            tracing::info!(path = %path.display(), "screenshot written");
            Ok(())
        }
        None => window::run(args.frames),
    }
}
