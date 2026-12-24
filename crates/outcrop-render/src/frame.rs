use std::time::Duration;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use smallvec::SmallVec;

use crate::{Camera, pass::MAX_TIMED_PASSES};

/// Everything the renderer needs to know about one frame.
#[derive(Clone, Copy, Debug)]
pub struct FrameInput<'a> {
    pub camera: Camera,
    /// Fraction of the day as in `WorldTime::day_fraction`: 0.0 sunrise, 0.25 noon.
    pub time_of_day: f32,
    pub fog: Fog,
    /// Shows the developer overlay. Ignored without the `debug-ui` feature.
    pub overlay: Option<OverlayInput<'a>>,
}

impl FrameInput<'_> {
    /// Noon, without fog or overlay.
    pub fn new(camera: Camera) -> Self {
        Self {
            camera,
            time_of_day: 0.25,
            fog: Fog::default(),
            overlay: None,
        }
    }
}

/// Fades distant geometry into one colour, which is also the background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    /// Linear RGB.
    pub colour: Vec3,
    /// Distance from the eye in blocks where fog begins.
    pub start: f32,
    /// Distance where nothing else is left.
    pub end: f32,
}

impl Default for Fog {
    /// A clear blue sky, with fog too far away to be seen.
    fn default() -> Self {
        Self {
            colour: Vec3::new(0.40, 0.62, 0.90),
            start: 1.0e6,
            end: 2.0e6,
        }
    }
}

/// What to show in the developer overlay besides timings.
#[derive(Clone, Copy, Debug)]
pub struct OverlayInput<'a> {
    /// Physical pixels per logical pixel, from the window.
    pub scale: f32,
    /// Extra lines from the caller, for example the position. May be empty.
    pub text: &'a str,
}

/// How long a frame took.
#[derive(Clone, Debug, Default)]
pub struct FrameStats {
    /// Time since the previous `render` call began. `None` for the first frame.
    pub interval: Option<Duration>,
    /// CPU time spent in `render`: preparing, recording and submitting.
    pub cpu: Duration,
    /// GPU time from the start of the first pass to the end of the last.
    ///
    /// Read back without waiting, so it describes a frame a few frames back. `None` until the
    /// first one has arrived, while timing is off, and where the adapter has no timestamps.
    pub gpu: Option<Duration>,
    /// The passes that were drawn, in order.
    pub passes: SmallVec<[PassStats; MAX_TIMED_PASSES]>,
}

#[derive(Clone, Copy, Debug)]
pub struct PassStats {
    pub name: &'static str,
    /// CPU time in `prepare` and `draw`.
    pub cpu: Duration,
    /// Like [`FrameStats::gpu`]. Tile-based GPUs overlap passes, so these may add up to more
    /// than the frame's total.
    pub gpu: Option<Duration>,
}

/// WGSL for `@group(0)`: the frame uniform and helpers. [`PassSetup::shader`] puts it in front
/// of every pass's own source.
///
/// [`PassSetup::shader`]: crate::PassSetup::shader
pub(crate) const FRAME_WGSL: &str = include_str!("shaders/frame.wgsl");

/// `Frame` in `shaders/frame.wgsl`. The layouts are compared in a test.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct FrameUniform {
    view_projection: [[f32; 4]; 4],
    camera_block: [i32; 3],
    time_of_day: f32,
    camera_fraction: [f32; 3],
    fog_start: f32,
    fog_colour: [f32; 3],
    fog_end: f32,
}

impl FrameUniform {
    pub(crate) fn new(input: &FrameInput<'_>) -> Self {
        let block = input.camera.block();
        Self {
            view_projection: input.camera.view_projection().to_cols_array_2d(),
            camera_block: [block.x, block.y, block.z],
            time_of_day: input.time_of_day,
            camera_fraction: input.camera.fraction().to_array(),
            fog_start: input.fog.start,
            fog_colour: input.fog.colour.to_array(),
            fog_end: input.fog.end,
        }
    }
}

/// Compares structs in Rust with their counterparts in WGSL, for tests.
#[cfg(test)]
pub(crate) mod layout {
    use wgpu::naga::{TypeInner, front::wgsl};

    /// Names and offsets of a struct's members, and its size.
    pub type Layout = (Vec<(String, usize)>, usize);

    /// The layout of the struct `name` in `source`, which must compile on its own.
    pub fn wgsl(source: &str, name: &str) -> Layout {
        let module = wgsl::parse_str(source).unwrap();
        module
            .types
            .iter()
            .find_map(|(_, ty)| match &ty.inner {
                TypeInner::Struct { members, span } if ty.name.as_deref() == Some(name) => {
                    let members = members
                        .iter()
                        .map(|m| (m.name.clone().unwrap(), m.offset as usize))
                        .collect();
                    Some((members, *span as usize))
                }
                _ => None,
            })
            .expect("no such struct")
    }

    /// The layout of a Rust struct. Leave out padding, which WGSL does not name.
    macro_rules! rust {
        ($ty:ty: $($field:ident),* $(,)?) => {
            (
                vec![$((stringify!($field).to_owned(), std::mem::offset_of!($ty, $field))),*],
                size_of::<$ty>(),
            )
        };
    }
    pub(crate) use rust;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_layout_matches_the_shader() {
        let rust = layout::rust!(
            FrameUniform: view_projection,
            camera_block,
            time_of_day,
            camera_fraction,
            fog_start,
            fog_colour,
            fog_end,
        );
        assert_eq!(layout::wgsl(FRAME_WGSL, "Frame"), rust);
    }
}
