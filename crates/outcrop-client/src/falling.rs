//! Blocks that the server says are falling, as they are drawn between its ticks.

use std::sync::Arc;

use glam::DVec3;
use outcrop_content::BlockRegistry;
use outcrop_protocol::FallingBlock;
use outcrop_render::MovingBlock;
use outcrop_types::{BlockPos, TICK_SECONDS};
use outcrop_world::Light;

use crate::ClientWorld;

/// What the server said last, and how long ago.
#[derive(Debug, Default)]
pub(crate) struct Falling {
    blocks: Arc<Vec<FallingBlock>>,
    /// In seconds.
    age: f64,
}

impl Falling {
    /// Takes in what falls now, which is all there is.
    pub fn hear(&mut self, blocks: Arc<Vec<FallingBlock>>) {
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
                tint: world.tint_at(props.tint, BlockPos::containing(position)),
                light: light(world, position),
            }
        })
    }
}

/// The light around a falling block. It is where a solid one was a moment ago, or will be, and
/// that is dark inside, so what is above counts too.
pub(crate) fn light(world: &ClientWorld, position: DVec3) -> (u8, u8) {
    // Rounded one by one: the server may say any position, and the block above the highest that
    // there can be is no block.
    let at = |up| {
        let pos = BlockPos::containing(position + DVec3::Y * up);
        world.light(pos).unwrap_or(Light::DARK)
    };
    let (here, above) = (at(0.5), at(1.5));
    (here.sky().max(above.sky()), here.block().max(above.block()))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use glam::Vec3;
    use outcrop_content::{Content, Tint};
    use outcrop_jobs::JobPool;
    use outcrop_types::{BiomeId, ColumnPos, SectionPos};
    use outcrop_world::{Column, LightSection};

    use super::*;

    /// Two ticks of a fall, in frames of a quarter of a tick: evenly, without a jump where the
    /// second word comes, and no further than the server has said.
    #[test]
    fn blocks_fall_evenly_between_the_words_of_the_server() {
        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let jobs = Arc::new(JobPool::new(1).unwrap());
        let mut world = ClientWorld::new(Arc::clone(&content), jobs);
        // The upper section is lit, and the lower is not.
        let mut column = Column::empty(ColumnPos::new(0, 0));
        for (i, light) in column.light.iter_mut().enumerate() {
            let y = ColumnPos::new(0, 0).section(i).y;
            let sky = if y >= SectionPos::new(0, 2, 0).y {
                15
            } else {
                0
            };
            *light = Arc::new(LightSection::uniform(Light::new(sky, 3)));
        }
        world.load(Arc::new(column));
        let sand = content.blocks.state("sand").unwrap();
        let mut falling = Falling::default();
        let at = |y: f64, moved: f32| FallingBlock {
            state: sand,
            position: DVec3::new(5.5, y, 5.5),
            moved: Vec3::new(0.0, moved, 0.0),
        };
        let mut heights = Vec::new();
        for word in [at(69.0, -1.0), at(68.0, -1.0)] {
            falling.hear(Arc::new(vec![word]));
            for _ in 0..4 {
                let shown: Vec<_> = falling.shown(&world, &content.blocks).collect();
                assert_eq!(shown.len(), 1);
                assert_eq!(shown[0].textures, content.blocks.props(sand).textures);
                assert_eq!(shown[0].light, (15, 3));
                heights.push(shown[0].position.y);
                falling.advance(TICK_SECONDS / 4.0);
            }
        }
        let evenly: Vec<_> = (0..8).map(|i| 70.0 - f64::from(i) / 4.0).collect();
        for (shown, expected) in heights.iter().zip(&evenly) {
            assert!((shown - expected).abs() < 1e-9, "{heights:?}");
        }
        // Silence, and then the word that all is over.
        falling.advance(10.0);
        let last = falling.shown(&world, &content.blocks).next().unwrap();
        assert_eq!(last.position.y, 68.0);
        falling.hear(Arc::default());
        assert_eq!(falling.shown(&world, &content.blocks).count(), 0);

        // Where the block that is about to be there makes its own place dark, the light above it
        // counts.
        falling.hear(Arc::new(vec![at(63.0, 0.0)]));
        let lit = falling.shown(&world, &content.blocks).next().unwrap().light;
        assert_eq!(lit, (15, 3));
        falling.hear(Arc::new(vec![at(60.0, 0.0)]));
        let dark = falling.shown(&world, &content.blocks).next().unwrap().light;
        assert_eq!(dark, (0, 3));

        // Grass has the colour that it would have in the grid: here that of the first biome.
        let grass = content.blocks.state("grass_block").unwrap();
        falling.hear(Arc::new(vec![FallingBlock {
            state: grass,
            ..at(80.0, 0.0)
        }]));
        let tint = falling.shown(&world, &content.blocks).next().unwrap().tint;
        let tints = content.biomes.tints();
        assert_eq!(tint, tints.number(Tint::Grass, BiomeId(0)));
        assert_ne!(tint, Tint::Grass as u8);

        // A server may say anything that is a number.
        for far in [1e12, -1e12, f64::MAX, f64::MIN] {
            for position in [DVec3::Y * far, DVec3::splat(far)] {
                for moved in [Vec3::ZERO, Vec3::MAX, Vec3::MIN] {
                    falling.hear(Arc::new(vec![FallingBlock {
                        state: sand,
                        position,
                        moved,
                    }]));
                    assert_eq!(falling.shown(&world, &content.blocks).count(), 1);
                }
            }
        }
    }
}
