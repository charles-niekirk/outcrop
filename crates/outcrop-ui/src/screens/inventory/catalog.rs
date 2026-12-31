//! What a screen has to know of each item: its name, its picture, how many go into a slot, and
//! where the creative palette puts it.

use outcrop_content::{Content, Shape};
use outcrop_types::{ItemId, ItemStack};

use crate::{Icon, Lang, Slot};

/// The groups of the creative palette. They follow from what an item does, so that a pack's items
/// are sorted without being told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    /// Places a block that fills its place, or a fluid.
    Blocks,
    /// Places a slab or stairs.
    Shapes,
    /// Places a plant or a torch: something thin that stands or hangs.
    Small,
    /// Places nothing.
    Things,
}

impl Category {
    pub const ALL: [Self; 4] = [Self::Blocks, Self::Shapes, Self::Small, Self::Things];

    /// The key of its name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Blocks => "inventory.category.blocks",
            Self::Shapes => "inventory.category.shapes",
            Self::Small => "inventory.category.small",
            Self::Things => "inventory.category.things",
        }
    }
}

#[derive(Clone, Debug)]
struct Info {
    name: String,
    /// The name and the id in small letters, for the search.
    search: String,
    max_stack: u8,
    /// Of a tool, how often it can be used before it is gone. 0 for what does not wear.
    uses: u16,
    burns: bool,
    category: Category,
    offered: bool,
    icon: Option<Icon>,
}

/// All items, by their ids. Made once; the icons follow the size of the interface.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    items: Vec<Info>,
    /// The scale of the interface that the icons are for.
    icons_for: Option<u32>,
}

impl Catalog {
    /// Names are `item.<id>` of `lang`, or else the id as words. `offered` says which items the
    /// creative palette has.
    pub fn new(content: &Content, lang: &Lang, offered: impl Fn(ItemId) -> bool) -> Self {
        let ids = (0..content.items.len()).map(|i| ItemId(i as u16));
        let items = ids.map(|id| {
            let props = content.items.get(id);
            let key = content.items.name(id).unwrap_or_default();
            let text = lang.get(&format!("item.{key}"));
            let name = text.map_or_else(|| words(key), str::to_owned);
            let places = props.and_then(|props| props.places);
            let category = match places.map(|state| content.blocks.props(state).shape) {
                None => Category::Things,
                Some(Shape::Slab | Shape::Stairs) => Category::Shapes,
                Some(Shape::Cross | Shape::Torch) => Category::Small,
                Some(_) => Category::Blocks,
            };
            Info {
                search: format!("{} {key}", name.to_lowercase()),
                name,
                max_stack: props.map_or(1, |props| props.max_stack.get()),
                uses: content.tools.get(id).map_or(0, |tool| tool.uses),
                burns: props.is_some_and(|props| props.burns > 0),
                category,
                offered: offered(id),
                icon: None,
            }
        });
        Self {
            items: items.collect(),
            icons_for: None,
        }
    }

    /// Takes the pictures of the items for an interface of this scale, if it has none for it yet.
    pub fn set_icons(&mut self, scale: u32, icon: impl Fn(ItemId) -> Option<Icon>) {
        if self.icons_for.replace(scale) != Some(scale) {
            for (i, info) in self.items.iter_mut().enumerate() {
                info.icon = icon(ItemId(i as u16));
            }
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The name of an item as the player reads it, or nothing for what is no item.
    pub fn name(&self, item: ItemId) -> &str {
        self.info(item).map_or("", |info| &info.name)
    }

    /// The most that one slot holds of it.
    pub fn max_stack(&self, item: ItemId) -> u8 {
        self.info(item).map_or(1, |info| info.max_stack)
    }

    pub(super) fn burns(&self, item: ItemId) -> bool {
        self.info(item).is_some_and(|info| info.burns)
    }

    /// What a slot shows with this in it.
    pub fn slot(&self, stack: Option<ItemStack>) -> Slot {
        Slot {
            icon: stack
                .and_then(|stack| self.info(stack.item))
                .and_then(|info| info.icon),
            count: stack.map_or(0, |stack| stack.count.get().into()),
            selected: false,
            wear: self.wear(stack),
        }
    }

    /// How much of a tool is used up, as [`Slot::wear`] has it.
    pub fn wear(&self, stack: Option<ItemStack>) -> u8 {
        let Some(stack) = stack.filter(|stack| stack.damage > 0) else {
            return 0;
        };
        match self.info(stack.item).map_or(0, |info| info.uses) {
            0 => 0,
            // Worn at all shows, and so does what little is left of one that is nearly gone.
            uses => (u32::from(stack.damage) * 255 / u32::from(uses)).clamp(1, 254) as u8,
        }
    }

    /// The items of the palette: of this category, or of all, with `query` in their name. It is
    /// given in small letters.
    pub(super) fn find<'a>(
        &'a self,
        category: Option<Category>,
        query: &'a str,
    ) -> impl Iterator<Item = ItemId> + 'a {
        let items = self.items.iter().enumerate();
        items
            .filter(move |(_, info)| {
                info.offered
                    && category.is_none_or(|category| info.category == category)
                    && info.search.contains(query)
            })
            .map(|(i, _)| ItemId(i as u16))
    }

    fn info(&self, item: ItemId) -> Option<&Info> {
        self.items.get(item.index())
    }
}

/// `grass_block` as `Grass block`.
fn words(id: &str) -> String {
    let mut words = id.replace('_', " ");
    if let Some(first) = words.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_read_as_words() {
        assert_eq!(words("grass_block"), "Grass block");
        assert_eq!(words("éclair"), "éclair");
        assert_eq!(words(""), "");
    }
}
