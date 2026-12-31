//! Digging: what a block wants, what a tool can, and how long it takes.
//!
//! The server and the client both go by [`break_seconds`], so the client can show a block gone
//! at the moment at which the server will agree. `docs/content.md` has the formula and a table
//! of break times.

use outcrop_types::{ItemId, ItemStack, Result};
use serde::Deserialize;

use crate::block::BlockRegistry;
use crate::item::ItemRegistry;
use crate::load::{Definition, Source, Sources, content_error};

/// Seconds that one unit of hardness takes without a tool that helps.
pub const SECONDS_PER_HARDNESS: f64 = 1.25;
/// How much longer a block takes that gives nothing to whoever breaks it like that.
pub const WRONG_TOOL: f64 = 2.0;
/// How much longer it takes with the eyes under a fluid, and with nothing under the feet. Both
/// together multiply.
pub const SUBMERGED: f64 = 3.0;
pub const AIRBORNE: f64 = 3.0;

/// What kind of tool helps with a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum ToolKind {
    Pickaxe,
    Axe,
    Shovel,
}

/// How a block is dug.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Digging {
    /// The kind of tool that is faster at it. `None` if none is.
    pub tool: Option<ToolKind>,
    /// The least tier of such a tool that gets anything out of it. 0 is by hand too.
    pub tier: u8,
}

impl Digging {
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.tier > 0 && self.tool.is_none() {
            return Err("dig: a tier needs a tool".into());
        }
        Ok(())
    }
}

/// What a tool can.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolProps {
    pub kind: ToolKind,
    /// What a block's [`Digging::tier`] is compared with.
    pub tier: u8,
    /// How many times faster than by hand it is at the blocks for its kind.
    pub speed: f32,
    /// Blocks that it breaks before it is gone. [`ItemStack::damage`] counts towards this.
    pub uses: u16,
}

/// A tool as written in a pack, under the name of its item.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ToolDef {
    kind: ToolKind,
    tier: u8,
    speed: f32,
    uses: u16,
}

impl Definition for ToolDef {
    fn check(&self) -> Result<(), String> {
        if self.tier == 0 {
            return Err("tier: at least 1, the hand is 0".into());
        }
        if !(self.speed.is_finite() && self.speed >= 1.0) {
            return Err("speed: a number of 1 or more".into());
        }
        if self.uses == 0 {
            return Err("uses: at least 1".into());
        }
        Ok(())
    }
}

/// Which items are tools.
#[derive(Debug)]
pub struct ToolRegistry {
    /// By item.
    tools: Vec<Option<ToolProps>>,
}

impl ToolRegistry {
    pub(crate) fn build(sources: Sources<ToolDef>, items: &ItemRegistry) -> Result<Self> {
        let mut tools = vec![None; items.len()];
        for (name, Source { def, file }) in sources {
            let fail = |message: &str| content_error(&file, format!("tool `{name}`: {message}"));
            let item = items
                .id(&name)
                .ok_or_else(|| fail("no item has this name"))?;
            // Wear is kept for a whole stack, and would be that of all of it.
            if items.get(item).is_none_or(|item| item.max_stack.get() != 1) {
                return Err(fail(
                    "its item needs `max_stack: 1`, as each tool wears out",
                ));
            }
            tools[item.index()] = Some(ToolProps {
                kind: def.kind,
                tier: def.tier,
                speed: def.speed,
                uses: def.uses,
            });
        }
        Ok(Self { tools })
    }

    pub fn get(&self, item: ItemId) -> Option<&ToolProps> {
        self.tools.get(item.index())?.as_ref()
    }

    /// The tool that this stack is, if it is one. The hand is `None`.
    pub fn of(&self, stack: Option<ItemStack>) -> Option<&ToolProps> {
        self.get(stack?.item)
    }
}

impl BlockRegistry {
    /// How the block of this state is dug.
    #[inline]
    pub fn digging(&self, state: outcrop_types::BlockState) -> Digging {
        let block = self.block_of(state).index();
        self.digging.get(block).copied().unwrap_or_default()
    }
}

/// What slows somebody who digs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Footing {
    /// The eyes are under a fluid.
    pub submerged: bool,
    /// There is nothing under the feet.
    pub airborne: bool,
}

/// Whether breaking a block like this gets anything out of it.
pub fn harvests(block: Digging, tool: Option<&ToolProps>) -> bool {
    block.tier == 0
        || tool.is_some_and(|tool| Some(tool.kind) == block.tool && tool.tier >= block.tier)
}

/// How long it takes to break a block of this hardness. `None` for one that cannot be broken,
/// zero for one that breaks at once.
pub fn break_seconds(
    hardness: f32,
    block: Digging,
    tool: Option<&ToolProps>,
    footing: Footing,
) -> Option<f64> {
    if !hardness.is_finite() {
        return None;
    }
    let speed = tool
        .filter(|tool| Some(tool.kind) == block.tool)
        .map_or(1.0, |tool| f64::from(tool.speed));
    // As it was written, and not as the nearest `f32` has it: 0.8 is a little more than that, and
    // a whole number of ticks would become one more.
    let hardness = (f64::from(hardness) * 1e4).round() / 1e4;
    let mut seconds = hardness * SECONDS_PER_HARDNESS / speed;
    if !harvests(block, tool) {
        seconds *= WRONG_TOOL;
    }
    if footing.submerged {
        seconds *= SUBMERGED;
    }
    if footing.airborne {
        seconds *= AIRBORNE;
    }
    Some(seconds)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::Content;

    /// The table in `docs/content.md`: block, tool, seconds, and whether anything comes of it.
    const TABLE: [(&str, Option<&str>, f64, bool); 16] = [
        ("dirt", None, 1.0, true),
        ("dirt", Some("wood_shovel"), 0.33, true),
        ("log", None, 3.75, true),
        ("log", Some("wood_axe"), 1.25, true),
        ("stone", None, 10.0, false),
        ("stone", Some("wood_pickaxe"), 1.67, true),
        ("stone", Some("stone_pickaxe"), 1.0, true),
        ("stone", Some("iron_pickaxe"), 0.71, true),
        ("coal_ore", Some("wood_pickaxe"), 2.08, true),
        ("iron_ore", Some("wood_pickaxe"), 5.0, false),
        ("iron_ore", Some("stone_pickaxe"), 1.5, true),
        ("gold_ore", Some("stone_pickaxe"), 3.25, false),
        ("gold_ore", Some("iron_pickaxe"), 1.16, true),
        ("starstone_ore", Some("iron_pickaxe"), 1.43, true),
        ("basalt_glass", Some("starstone_pickaxe"), 3.75, true),
        ("planks", Some("stone_pickaxe"), 3.13, true),
    ];

    fn content() -> std::sync::Arc<Content> {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        Content::load(&[pack]).unwrap()
    }

    fn seconds(
        content: &Content,
        block: &str,
        tool: Option<&str>,
        footing: Footing,
    ) -> (f64, bool) {
        let state = content.blocks.state(block).unwrap();
        let tool = tool.map(|name| content.tools.get(content.items.id(name).unwrap()).unwrap());
        let digging = content.blocks.digging(state);
        let hardness = content.blocks.props(state).hardness;
        let seconds = break_seconds(hardness, digging, tool, footing).unwrap();
        (seconds, harvests(digging, tool))
    }

    #[test]
    fn break_times_are_as_documented() {
        let content = content();
        for (block, tool, expected, harvest) in TABLE {
            let (seconds, harvests) = seconds(&content, block, tool, Footing::default());
            assert!(
                (seconds - expected).abs() < 0.006,
                "{block} with {tool:?}: {seconds}"
            );
            assert_eq!(harvests, harvest, "{block} with {tool:?}");
        }
    }

    #[test]
    fn water_and_air_slow_digging_and_bedrock_never_gives_way() {
        let content = content();
        let dirt = |submerged, airborne| {
            let footing = Footing {
                submerged,
                airborne,
            };
            seconds(&content, "dirt", None, footing).0
        };
        assert!((dirt(true, false) - 3.0 * dirt(false, false)).abs() < 1e-9);
        assert!((dirt(false, true) - 3.0 * dirt(false, false)).abs() < 1e-9);
        assert!((dirt(true, true) - 9.0 * dirt(false, false)).abs() < 1e-9);
        let bedrock = content.blocks.state("bedrock").unwrap();
        let hardness = content.blocks.props(bedrock).hardness;
        let digging = content.blocks.digging(bedrock);
        assert_eq!(
            break_seconds(hardness, digging, None, Footing::default()),
            None
        );
    }

    #[test]
    fn every_tier_of_a_tool_is_clearly_faster_than_the_one_before() {
        let content = content();
        for (kind, block) in [("pickaxe", "stone"), ("axe", "log"), ("shovel", "dirt")] {
            let mut last = seconds(&content, block, None, Footing::default()).0;
            for tier in ["wood", "stone", "iron", "starstone"] {
                let name = format!("{tier}_{kind}");
                let now = seconds(&content, block, Some(&name), Footing::default()).0;
                assert!(now < last * 0.75, "{name}: {now} after {last}");
                last = now;
            }
        }
    }
}
