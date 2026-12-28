//! Blocks that the server says are falling, as they are drawn between its ticks.

use glam::DVec3;
use outcrop_content::BlockRegistry;
use outcrop_protocol::FallingBlock;
use outcrop_render::MovingBlock;
use outcrop_types::{BlockPos, Direction, TICK_SECONDS};
use outcrop_world::Light;

use crate::ClientWorld;

/// What the server said last, and how long ago.
#[derive(Debug, Default)]
pub(crate) struct Falling {
    blocks: Vec<FallingBlock>,
    /// In seconds.
    age: f64,
}

impl Falling {
    /// Takes in what falls now, which is all there is.
    pub fn hear(&mut self, blocks: Vec<FallingBlock>) {
        self.blocks = blocks;
        self.age = 0.0;
    }

    pub fn advance(&mut self, dt: f64) {
        self.age += dt;
    }

    /// They are drawn a tick late, on their way from where they were to where they are: that is
    /// known, and where they go next is not. If the server falls silent they stop there.
    pub fn shown<'a>(
        &'a self,
        world: &'a ClientWorld,
        blocks: &'a BlockRegistry,
    ) -> impl Iterator<Item = MovingBlock> + use<'a> {
        let left = 1.0 - (self.age / TICK_SECONDS).clamp(0.0, 1.0);
        self.blocks.iter().map(move |falling| {
            let position = falling.position - falling.moved.as_dvec3() * left;
            let props = blocks.props(falling.state);
            MovingBlock {
                position,
                textures: props.textures,
                tint: props.tint,
                light: light(world, position),
            }
        })
    }
}

/// The light around a falling block. It is where a solid one was a moment ago, or will be, and
/// that is dark inside, so what is above counts too.
fn light(world: &ClientWorld, position: DVec3) -> (u8, u8) {
    let middle = BlockPos::containing(position + DVec3::Y * 0.5);
    let at = |pos| world.light(pos).unwrap_or(Light::DARK);
    let (here, above) = (at(middle), at(middle.step(Direction::Up)));
    (here.sky().max(above.sky()), here.block().max(above.block()))
}
