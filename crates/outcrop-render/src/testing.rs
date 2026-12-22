//! Golden-image tests.
//!
//! Drivers differ in the last bits, so images are compared on one reference only: Mesa's
//! software Vulkan driver on Ubuntu, in CI. Everywhere else a test still renders, and any
//! wgpu validation error still fails it.
//!
//! | Variable | Effect |
//! | --- | --- |
//! | `OUTCROP_GOLDEN=compare` | Compare with `tests/golden/<name>.png`. Set in the Ubuntu CI job |
//! | `OUTCROP_GOLDEN=update` | Overwrite the golden image. Look at the result before committing |
//! | `OUTCROP_REQUIRE_GPU=1` | Fail instead of skipping when there is no adapter. Set in CI |

use std::path::PathBuf;

use crate::{Gpu, Image};

/// How far a render may differ from its golden image.
#[derive(Clone, Copy, Debug)]
pub struct Tolerance {
    /// Largest channel difference that counts as equal.
    pub channel: u8,
    /// Share of pixels that may differ by more than `channel`.
    pub pixels: f32,
}

impl Default for Tolerance {
    fn default() -> Self {
        Self {
            channel: 6,
            pixels: 0.002,
        }
    }
}

/// A device for a test, or `None` if this machine has no usable adapter.
///
/// # Panics
/// If there is no adapter and `OUTCROP_REQUIRE_GPU` is set.
pub fn gpu() -> Option<Gpu> {
    match Gpu::headless() {
        Ok(gpu) => Some(gpu),
        Err(e) => {
            let required = std::env::var_os("OUTCROP_REQUIRE_GPU").is_some();
            assert!(!required, "OUTCROP_REQUIRE_GPU is set, but: {e}");
            eprintln!("skipped: {e}");
            None
        }
    }
}

/// Share of pixels where any channel differs by more than `channel`. Sizes must match.
pub fn differing_pixels(a: &Image, b: &Image, channel: u8) -> f32 {
    assert_eq!((a.width, a.height), (b.width, b.height), "image sizes");
    let differing = a
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba.as_chunks::<4>().0)
        .filter(|(a, b)| {
            a.iter()
                .zip(b.iter())
                .any(|(a, b)| a.abs_diff(*b) > channel)
        })
        .count();
    differing as f32 / (a.width * a.height) as f32
}

/// Checks `image` against `tests/golden/<name>.png` in this crate. See the module docs.
///
/// On a mismatch the render is written to `out/golden/<name>.png` at the workspace root, which
/// CI uploads.
///
/// # Panics
/// If the image differs by more than `tolerance`, or a file cannot be read or written.
pub fn assert_golden(name: &str, image: &Image, tolerance: Tolerance) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let golden = root.join("tests/golden").join(format!("{name}.png"));
    match std::env::var("OUTCROP_GOLDEN").as_deref() {
        Ok("update") => image.save_png(&golden).expect("write golden image"),
        Ok("compare") => {
            let actual = root.join("../../out/golden").join(format!("{name}.png"));
            let share = match Image::load_png(&golden) {
                Ok(expected) => differing_pixels(image, &expected, tolerance.channel),
                Err(e) => {
                    image.save_png(&actual).expect("write actual image");
                    panic!("{}: {e}", golden.display());
                }
            };
            if share > tolerance.pixels {
                image.save_png(&actual).expect("write actual image");
                panic!(
                    "{name}: {:.2}% of pixels differ, {:.2}% allowed. Actual image: {}",
                    share * 100.0,
                    tolerance.pixels * 100.0,
                    actual.display()
                );
            }
        }
        _ => {}
    }
}
