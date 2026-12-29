use std::time::Duration;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use smallvec::SmallVec;

use crate::{Camera, SkyInput, pass::MAX_TIMED_PASSES, sky::Atmosphere, terrain::linear_of};

/// Everything the renderer needs to know about one frame.
#[derive(Clone, Copy, Debug)]
pub struct FrameInput<'a> {
    pub camera: Camera,
    /// Fraction of the day as in `WorldTime::day_fraction`: 0.0 sunrise, 0.25 noon.
    pub time_of_day: f32,
    pub fog: Fog,
    /// The fluid that the camera is in, or so close above that its near edge dips in.
    pub fluid: Option<FluidView>,
    /// With a [`Sky`](crate::Sky) pass, what it shows. Fog then takes the colours of the sky,
    /// and [`Fog::colour`] is not used.
    pub sky: Option<SkyInput>,
    /// Seconds that animated textures have run. The caller counts them: the renderer never asks
    /// what time it is, so that the same input gives the same picture.
    pub animation: f64,
    /// Shows the developer overlay. Ignored without the `debug-ui` feature.
    pub overlay: Option<OverlayInput<'a>>,
}

impl FrameInput<'_> {
    /// Noon, without sky, fog or overlay, with all textures at their first frame.
    pub fn new(camera: Camera) -> Self {
        Self {
            camera,
            time_of_day: 0.25,
            fog: Fog::default(),
            fluid: None,
            sky: None,
            animation: 0.0,
            overlay: None,
        }
    }
}

/// Fades distant geometry into one colour, which is also the background; or, with
/// [`FrameInput::sky`], into the sky.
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

/// A fluid seen from inside. All that is seen through it fades into its colour, up to its surface
/// if that comes first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidView {
    /// The height of its surface in the world, above or around the camera.
    pub surface: f64,
    /// The colour that its surface takes on here, sRGB from 0 to 1. Not a number in the palette, so
    /// that it can change evenly.
    pub tint: Vec3,
    /// The light at the camera, 0 to 1.
    pub sky: f32,
    pub block: f32,
}

/// How much of what is behind a block of fluid it hides: `1 - exp(-FLUID_DENSITY)`.
pub(crate) const FLUID_DENSITY: f32 = 0.11;
/// The colour of a deep fluid is that of its tint times this.
pub(crate) const FLUID_DEEP: Vec3 = Vec3::new(0.35, 0.42, 0.45);

impl FluidView {
    /// The colour that everything fades into.
    fn colour(&self, atmosphere: &Atmosphere) -> Vec3 {
        // As `shaded` in `terrain.wgsl` has it.
        let seen = |level: f32| level / (4.0 - 3.0 * level);
        let from_sky = seen(self.sky * atmosphere.daylight) * atmosphere.sky_light;
        let brightness = from_sky.max(Vec3::splat(seen(self.block).max(DARKEST)));
        Vec3::from(self.tint.to_array().map(linear_of)) * FLUID_DEEP * brightness
    }
}

/// As in `terrain.wgsl`.
const DARKEST: f32 = 0.015;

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
    pub(crate) fog_colour: [f32; 3],
    fog_end: f32,
    sky_zenith: [f32; 3],
    daylight: f32,
    sky_glow: [f32; 3],
    glow_strength: f32,
    sky_light: [f32; 3],
    fluid_density: f32,
    fluid_colour: [f32; 3],
    fluid_surface: f32,
    glow_towards: [f32; 2],
    near: f32,
    animation_ms: u32,
}

impl FrameUniform {
    pub(crate) fn new(input: &FrameInput<'_>) -> Self {
        let block = input.camera.block();
        let fluid = input.fluid;
        let atmosphere = Atmosphere::at(input.time_of_day);
        // Without a sky, one colour all over.
        let (horizon, zenith, glow_strength) = match input.sky {
            Some(_) => (
                atmosphere.horizon,
                atmosphere.zenith,
                atmosphere.glow_strength,
            ),
            None => (input.fog.colour, input.fog.colour, 0.0),
        };
        Self {
            view_projection: input.camera.view_projection().to_cols_array_2d(),
            camera_block: [block.x, block.y, block.z],
            time_of_day: input.time_of_day,
            camera_fraction: input.camera.fraction().to_array(),
            fog_start: input.fog.start,
            fog_colour: horizon.to_array(),
            fog_end: input.fog.end,
            sky_zenith: zenith.to_array(),
            daylight: atmosphere.daylight,
            sky_glow: atmosphere.glow.to_array(),
            glow_strength,
            sky_light: atmosphere.sky_light.to_array(),
            fluid_density: fluid.map_or(0.0, |_| FLUID_DENSITY),
            fluid_colour: fluid
                .map_or(Vec3::ZERO, |fluid| fluid.colour(&atmosphere))
                .to_array(),
            fluid_surface: fluid.map_or(0.0, |f| (f.surface - input.camera.position.y) as f32),
            glow_towards: atmosphere.glow_towards.to_array(),
            near: Camera::NEAR,
            // Starts over after 49 days, which nobody will see.
            animation_ms: (input.animation * 1000.0).round() as u64 as u32,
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
            sky_zenith,
            daylight,
            sky_glow,
            glow_strength,
            sky_light,
            fluid_density,
            fluid_colour,
            fluid_surface,
            glow_towards,
            near,
            animation_ms,
        );
        assert_eq!(layout::wgsl(FRAME_WGSL, "Frame"), rust);
    }
}
