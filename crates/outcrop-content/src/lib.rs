//! Loads content packs into registries of blocks, items, recipes, biomes and mobs.
//!
//! A pack is a directory with RON files under `data/`; `docs/content.md` describes them. Code
//! everywhere else asks a registry for properties and never names a block.

mod behaviour;
mod biome;
mod block;
mod feature;
mod food;
mod item;
mod load;
mod loot;
mod ore;
mod stairs;
mod texture;
mod tool;

use std::path::PathBuf;
use std::sync::Arc;

use outcrop_types::Result;

pub use behaviour::{Behaviour, Fluid, Hardens, Spreads};
pub use biome::{
    BiomeColours, BiomeProps, BiomeRegistry, BiomeTints, ClimateTarget, DEFAULT_TINTS, Ground,
    MAX_SHORE, MAX_SURFACE_DEPTH, PALETTE, Relief, Span, SurfaceRule,
};
pub use block::{
    BlockRegistry, Hurt, MAX_TEXTURES, Material, Property, RenderLayer, Shape, StateProps,
    TextureId, Tint,
};
pub use feature::{Crown, Extent, FeatureProps, FeatureRegistry, FeatureShape};
pub use food::{Food, FoodRegistry, Hunger};
pub use item::{ItemProps, ItemRegistry};
pub use loot::{Dice, LootRegistry};
pub use ore::{MAX_VEIN_SIZE, OreProps, OreRegistry, VeinHeight};
pub use stairs::Corner;
pub use texture::{Animation, MAX_FRAME_MS, MAX_FRAMES, MIN_FRAME_MS};
pub use tool::{
    AIRBORNE, Digging, Footing, SECONDS_PER_HARDNESS, SUBMERGED, ToolKind, ToolProps, ToolRegistry,
    WRONG_TOOL, break_seconds, harvests,
};

/// Everything loaded from the content packs. Immutable, so it is shared as an `Arc`.
#[derive(Debug)]
pub struct Content {
    pub blocks: BlockRegistry,
    pub items: ItemRegistry,
    pub biomes: BiomeRegistry,
    pub ores: OreRegistry,
    pub features: FeatureRegistry,
    pub tools: ToolRegistry,
    pub loot: LootRegistry,
    pub food: FoodRegistry,
    textures: Vec<String>,
    /// By [`TextureId`].
    animations: Vec<Option<Animation>>,
}

impl Content {
    /// Loads the packs, each a directory holding a `data` folder.
    ///
    /// The result depends only on what the files say, never on the order the system lists them
    /// in. Two entries with one name are an error, also across packs.
    ///
    /// Errors are [`outcrop_types::Error::Content`], naming the file and entry, or
    /// [`outcrop_types::Error::Io`].
    pub fn load(packs: &[PathBuf]) -> Result<Arc<Self>> {
        let sources = load::read(packs)?;
        let (blocks, textures) = BlockRegistry::build(sources.blocks)?;
        let items = ItemRegistry::build(sources.items, &blocks)?;
        let biomes = BiomeRegistry::build(sources.biomes, &blocks)?;
        let ores = OreRegistry::build(sources.ores, &blocks)?;
        let features = FeatureRegistry::build(sources.features, &blocks, &biomes)?;
        let animations = texture::build(sources.animations, &textures)?;
        let tools = ToolRegistry::build(sources.tools, &items)?;
        let loot = LootRegistry::build(sources.loot, &blocks, &items)?;
        let food = FoodRegistry::build(sources.food, &items)?;
        Ok(Arc::new(Self {
            blocks,
            items,
            biomes,
            ores,
            features,
            tools,
            loot,
            food,
            textures,
            animations,
        }))
    }

    /// Texture names such as `block/stone`, sorted. A [`TextureId`] is an index into this list,
    /// and the image is `textures/<name>.png` in the pack.
    pub fn textures(&self) -> &[String] {
        &self.textures
    }

    /// How a texture moves, `None` if it is still.
    pub fn animation(&self, texture: TextureId) -> Option<Animation> {
        texture::of(&self.animations, texture)
    }
}
