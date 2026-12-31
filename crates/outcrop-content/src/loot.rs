//! What broken blocks leave behind.
//!
//! A block without a table of its own leaves the item that places it. A table takes the place of
//! that: each of its entries is drawn by itself, and an empty one leaves nothing. Whether the
//! tool gets anything out of the block at all is for [`harvests`](crate::harvests) to say.

use outcrop_types::{BlockId, ItemId, ItemStack, Result};
use serde::Deserialize;

use crate::block::BlockRegistry;
use crate::item::ItemRegistry;
use crate::load::{Definition, Source, Sources, content_error};
use crate::tool::{ToolKind, ToolProps};

/// More than any block has reason to leave.
const MAX_ENTRIES_OF_A_TABLE: usize = 16;

/// A source of random numbers. The server seeds it; the same seed gives the same drops.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dice(u64);

impl Dice {
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next number, by SplitMix64.
    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// From 0 up to 1.
    fn unit(&mut self) -> f64 {
        (self.roll() >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// From `min` to `max`, both included.
    fn between(&mut self, min: u8, max: u8) -> u8 {
        let span = u64::from(max.saturating_sub(min)) + 1;
        // Fits: less than `span`. The bias of the remainder is far below what anyone could see.
        min + (self.roll() % span) as u8
    }
}

/// An entry of a table as written in a pack.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EntryDef {
    item: String,
    #[serde(default)]
    count: CountDef,
    #[serde(default = "certain")]
    chance: f32,
    /// Only for such a tool.
    #[serde(default)]
    with: Option<NeedDef>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CountDef {
    min: u8,
    max: u8,
}

impl Default for CountDef {
    fn default() -> Self {
        Self { min: 1, max: 1 }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct NeedDef {
    tool: Option<ToolKind>,
    tier: u8,
}

fn certain() -> f32 {
    1.0
}

/// The table of one block as written in a pack.
#[derive(Debug, Deserialize)]
#[serde(transparent)]
pub(crate) struct LootDef(Vec<EntryDef>);

impl Definition for LootDef {
    fn check(&self) -> Result<(), String> {
        if self.0.len() > MAX_ENTRIES_OF_A_TABLE {
            return Err(format!("at most {MAX_ENTRIES_OF_A_TABLE} entries"));
        }
        for entry in &self.0 {
            if !(entry.chance > 0.0 && entry.chance <= 1.0) {
                return Err(format!("chance {}: more than 0, at most 1", entry.chance));
            }
            let CountDef { min, max } = entry.count;
            if min == 0 || min > max {
                return Err(format!(
                    "count: 1 <= min <= max, not min {min} and max {max}"
                ));
            }
        }
        Ok(())
    }
}

/// One thing that a block may leave.
#[derive(Clone, Copy, Debug)]
struct Entry {
    item: ItemId,
    min: u8,
    max: u8,
    chance: f32,
    with: Option<NeedDef>,
}

impl Entry {
    fn allows(&self, tool: Option<&ToolProps>) -> bool {
        self.with.is_none_or(|need| {
            tool.is_some_and(|tool| {
                need.tool.is_none_or(|kind| kind == tool.kind) && tool.tier >= need.tier
            })
        })
    }
}

/// The tables of all blocks.
#[derive(Debug)]
pub struct LootRegistry {
    /// By block.
    tables: Vec<Box<[Entry]>>,
}

impl LootRegistry {
    pub(crate) fn build(
        sources: Sources<LootDef>,
        blocks: &BlockRegistry,
        items: &ItemRegistry,
    ) -> Result<Self> {
        let count = (0..blocks.len())
            .map(|state| blocks.block_of(outcrop_types::BlockState(state as u16)).0)
            .max()
            .map_or(0, |last| usize::from(last) + 1);
        // Without a table, the item that places it.
        let mut tables: Vec<Box<[Entry]>> = (0..count)
            .map(|block| {
                let item = items.placing(BlockId(block as u16));
                (item.into_iter())
                    .map(|item| Entry {
                        item,
                        min: 1,
                        max: 1,
                        chance: 1.0,
                        with: None,
                    })
                    .collect()
            })
            .collect();
        for (name, Source { def, file }) in sources {
            let fail = |message: String| content_error(&file, format!("loot `{name}`: {message}"));
            let state = blocks
                .state(&name)
                .ok_or_else(|| fail("no block has this name".into()))?;
            let entries = def
                .0
                .into_iter()
                .map(|entry| {
                    let item = items
                        .id(&entry.item)
                        .ok_or_else(|| fail(format!("unknown item `{}`", entry.item)))?;
                    let most = items.get(item).map_or(0, |item| item.max_stack.get());
                    if entry.count.max > most {
                        return Err(fail(format!("a stack of `{}` holds {most}", entry.item)));
                    }
                    Ok(Entry {
                        item,
                        min: entry.count.min,
                        max: entry.count.max,
                        chance: entry.chance,
                        with: entry.with,
                    })
                })
                .collect::<Result<_>>()?;
            tables[blocks.block_of(state).index()] = entries;
        }
        Ok(Self { tables })
    }

    /// Draws what a broken block leaves, and hands each stack to `give`. `tool` is what it was
    /// broken with, `None` for the hand and for what broke by itself.
    pub fn draw(
        &self,
        block: BlockId,
        tool: Option<&ToolProps>,
        dice: &mut Dice,
        mut give: impl FnMut(ItemStack),
    ) {
        let entries = self.tables.get(block.index()).into_iter().flatten();
        for entry in entries.filter(|entry| entry.allows(tool)) {
            // No roll where nothing is left to chance, so that one table does not move another.
            if entry.chance < 1.0 && dice.unit() >= f64::from(entry.chance) {
                continue;
            }
            let count = if entry.min == entry.max {
                entry.min
            } else {
                dice.between(entry.min, entry.max)
            };
            if let Some(stack) = ItemStack::new(entry.item, count) {
                give(stack);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use super::*;
    use crate::Content;

    fn content() -> std::sync::Arc<Content> {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Content::load(&[pack]).unwrap()
    }

    const DRAWS: u32 = 10_000;

    /// A block, what it leaves, and how likely each count of that is. Whatever is not drawn counts
    /// as zero.
    type Share = (&'static str, &'static str, &'static [(u8, f64)]);

    fn table() -> [Share; 8] {
        const ONCE: &[(u8, f64)] = &[(1, 1.0)];
        [
            ("coal_ore", "coal", ONCE),
            ("iron_ore", "raw_iron", ONCE),
            ("starstone_ore", "starstone", ONCE),
            ("copper_ore", "raw_copper", &[(2, 0.5), (3, 0.5)]),
            ("gold_ore", "raw_gold", ONCE),
            (
                "berry_bush",
                "berries",
                &[(1, 1.0 / 3.0), (2, 1.0 / 3.0), (3, 1.0 / 3.0)],
            ),
            ("leaves", "stick", &[(0, 0.9), (1, 0.1)]),
            ("pine_leaves", "stick", &[(0, 0.9), (1, 0.1)]),
        ]
    }

    #[test]
    fn ten_thousand_draws_are_within_two_percent_of_the_table() {
        let content = content();
        for (block, item, shares) in table() {
            let block_id = content
                .blocks
                .block_of(content.blocks.state(block).unwrap());
            let item = content.items.id(item).unwrap();
            let mut dice = Dice::new(1);
            let mut seen = HashMap::<u8, u32>::new();
            for _ in 0..DRAWS {
                let mut count = 0;
                content.loot.draw(block_id, None, &mut dice, |stack| {
                    assert_eq!(stack.item, item, "{block}");
                    count += stack.count.get();
                });
                *seen.entry(count).or_default() += 1;
            }
            let expected = |count| shares.iter().any(|&(c, _)| c == count);
            assert!(
                seen.keys().all(|&count| expected(count)),
                "{block}: {seen:?}"
            );
            for &(count, share) in shares {
                let found = f64::from(seen.get(&count).copied().unwrap_or(0)) / f64::from(DRAWS);
                assert!(
                    (found - share).abs() < 0.02,
                    "{block}: {found} of {count}, not {share}"
                );
            }
        }
    }

    #[test]
    fn a_block_without_a_table_leaves_its_item_and_grass_nothing() {
        let content = content();
        let drawn = |name: &str| {
            let block = content.blocks.block_of(content.blocks.state(name).unwrap());
            let mut stacks = Vec::new();
            content
                .loot
                .draw(block, None, &mut Dice::new(7), |stack| stacks.push(stack));
            stacks
        };
        let one = |name: &str| vec![ItemStack::new(content.items.id(name).unwrap(), 1).unwrap()];
        assert_eq!(drawn("planks"), one("planks"));
        assert_eq!(drawn("stone"), one("stone"));
        for plant in ["grass_tuft", "fern"] {
            assert_eq!(drawn(plant), [], "{plant}");
        }
    }
}
