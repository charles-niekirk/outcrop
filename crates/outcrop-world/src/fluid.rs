//! How high fluids stand: as they are drawn, and as far as they cover an eye.

use glam::DVec3;
use outcrop_content::{BlockRegistry, Shape};
use outcrop_types::{BlockPos, BlockState};

/// Sixteenths of a block that a fluid fills with more of it above.
pub const FULL_FLUID: u8 = 16;

/// How high a fluid stands in its block with nothing above it, in sixteenths: a source 14, and
/// the last level 2.
pub const fn fluid_height(level: u8) -> u8 {
    let level = if level > 7 { 7 } else { level };
    14 - (level * 12 + 3) / 7
}

/// A fluid at some place, and where it ends above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidSurface {
    pub state: BlockState,
    /// The height of the surface in the world. Where the fluid goes on further up than was looked,
    /// that is how far it goes at least.
    pub height: f64,
    /// Whether nothing at all lies on it, not even glass or a slab.
    pub open: bool,
}

/// How many blocks further up to look for a surface.
const HIGHEST: i32 = 64;

/// The fluid that `at` is in or no more than `above` over, as its surface is drawn. `get` says
/// what is at a place, `None` where nothing is known.
///
/// For cameras: the fluid covers what lies below the surface there.
pub fn fluid_surface(
    registry: &BlockRegistry,
    at: DVec3,
    above: f64,
    get: impl Fn(BlockPos) -> Option<BlockState>,
) -> Option<FluidSurface> {
    let props = |pos| get(pos).map(|state| registry.props(state));
    let is_fluid = |pos| props(pos).is_some_and(|p| p.shape == Shape::Fluid);
    let here = BlockPos::containing(at);
    let mut pos = [here, BlockPos::containing(at - DVec3::Y * above)]
        .into_iter()
        .find(|&pos| is_fluid(pos))?;
    let state = get(pos)?;
    let kind = registry.props(state).block;
    let same = |pos| props(pos).filter(|p| p.block == kind);
    let up = |pos: BlockPos| BlockPos::new(pos.x, pos.y + 1, pos.z);
    for _ in 0..HIGHEST {
        if same(up(pos)).is_none() {
            break;
        }
        pos = up(pos);
    }

    // More of the fluid, further up than was looked, is no roof.
    let open = props(up(pos)).is_none_or(|p| p.shape == Shape::None || p.block == kind);

    let corner = |x: i32, z: i32| {
        let blocks = [(-1, -1), (0, -1), (-1, 0), (0, 0)].map(|(dx, dz)| {
            let beside = BlockPos::new(x + dx, pos.y, z + dz);
            same(beside).map_or(0, |props| {
                if same(up(beside)).is_some() {
                    FULL_FLUID
                } else {
                    fluid_height(props.level)
                }
            })
        });
        f64::from(blocks.into_iter().max().unwrap_or(0)) / 16.0
    };
    let (s, t) = (at.x - at.x.floor(), at.z - at.z.floor());
    let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let north = mix(corner(pos.x, pos.z), corner(pos.x + 1, pos.z), s);
    let south = mix(corner(pos.x, pos.z + 1), corner(pos.x + 1, pos.z + 1), s);
    let height = f64::from(pos.y) + mix(north, south, t);
    (at.y - above <= height).then_some(FluidSurface {
        state,
        height,
        open,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_go_down_in_steps_that_can_be_seen() {
        let heights: Vec<u8> = (0..8).map(fluid_height).collect();
        assert_eq!(heights, [14, 12, 11, 9, 7, 5, 4, 2]);
        assert_eq!(fluid_height(200), 2);
    }
}
