//! Items.

use std::collections::HashMap;
use std::num::NonZeroU8;

use outcrop_types::{BlockId, BlockState, ItemId, Result};
use serde::Deserialize;

use crate::block::{BlockRegistry, is_texture_name};
use crate::load::{Definition, Source, Sources, content_error};

/// Far more than any block state string needs.
const MAX_STATE_BYTES: usize = 256;

/// Everything about one item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemProps {
    /// The most one slot holds.
    pub max_stack: NonZeroU8,
    /// What using the item places.
    pub places: Option<BlockState>,
    /// How many ticks one of it burns for. Zero if it does not.
    pub burns: u16,
}

/// An item as written in a pack.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ItemDef {
    #[serde(default = "default_max_stack")]
    max_stack: NonZeroU8,
    #[serde(default)]
    places: Option<String>,
    #[serde(default)]
    texture: Option<String>,
    #[serde(default)]
    burns: u16,
}

impl Definition for ItemDef {
    fn check(&self) -> Result<(), String> {
        match &self.places {
            Some(state) if state.len() > MAX_STATE_BYTES => Err(format!(
                "places: a block state is at most {MAX_STATE_BYTES} bytes"
            )),
            None if self.texture.is_none() => {
                Err("texture: needed for an item that places nothing".into())
            }
            _ => match &self.texture {
                Some(bad) if !is_texture_name(bad) => Err(format!(
                    "texture: `{bad}` is not a name like `item/stick` (`a`-`z`, `0`-`9`, `_` and \
                     `/`)"
                )),
                _ => Ok(()),
            },
        }
    }
}

fn default_max_stack() -> NonZeroU8 {
    const { NonZeroU8::new(64).unwrap() }
}

/// All items, numbered by name.
#[derive(Debug)]
pub struct ItemRegistry {
    props: Vec<ItemProps>,
    names: Vec<String>,
    by_name: HashMap<String, ItemId>,
    textures: Vec<Option<String>>,
    /// The first item that places a block.
    by_block: HashMap<BlockId, ItemId>,
}

impl ItemRegistry {
    pub(crate) fn build(sources: Sources<ItemDef>, blocks: &BlockRegistry) -> Result<Self> {
        let mut items = Self {
            props: Vec::with_capacity(sources.len()),
            names: Vec::with_capacity(sources.len()),
            by_name: HashMap::with_capacity(sources.len()),
            textures: Vec::with_capacity(sources.len()),
            by_block: HashMap::with_capacity(sources.len()),
        };
        for (name, Source { def, file }) in sources {
            let fail = |message: String| content_error(&file, format!("item `{name}`: {message}"));
            let places = def
                .places
                .map(|block| {
                    blocks
                        .state(&block)
                        .ok_or_else(|| fail(format!("places unknown block state `{block}`")))
                })
                .transpose()?;
            let id = u16::try_from(items.props.len())
                .map(ItemId)
                .map_err(|_| fail("too many items".into()))?;
            items.props.push(ItemProps {
                max_stack: def.max_stack,
                places,
                burns: def.burns,
            });
            items.textures.push(def.texture);
            if let Some(places) = places {
                (items.by_block.entry(blocks.block_of(places))).or_insert(id);
            }
            items.names.push(name.clone());
            items.by_name.insert(name, id);
        }
        Ok(items)
    }

    /// The properties of an item, `None` for an id that is not from this registry.
    pub fn get(&self, item: ItemId) -> Option<&ItemProps> {
        self.props.get(item.index())
    }

    pub fn id(&self, name: &str) -> Option<ItemId> {
        self.by_name.get(name).copied()
    }

    pub fn name(&self, item: ItemId) -> Option<&str> {
        self.names.get(item.index()).map(String::as_str)
    }

    /// The item that places this block, in whatever state. The first by name, if there are more.
    pub fn placing(&self, block: BlockId) -> Option<ItemId> {
        self.by_block.get(&block).copied()
    }

    /// The picture of an item, `textures/<name>.png` in the pack. Without one it looks like the
    /// block that it places.
    pub fn texture(&self, item: ItemId) -> Option<&str> {
        self.textures.get(item.index())?.as_deref()
    }

    pub fn len(&self) -> usize {
        self.props.len()
    }

    pub fn is_empty(&self) -> bool {
        self.props.is_empty()
    }
}
