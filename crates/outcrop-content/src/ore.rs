//! Ores: which blocks lie in veins in the rock, and how many of them at which height.

use outcrop_types::{BlockState, MAX_Y, MIN_Y, Result};
use serde::Deserialize;

use crate::block::BlockRegistry;
use crate::load::{Definition, Source, Sources, content_error};

/// The most blocks in one vein. A vein reaches less far than a column is wide, so whoever
/// generates a column only has to look at the veins of the 3×3 around it.
pub const MAX_VEIN_SIZE: u8 = 32;
/// The most veins of one ore that start in one column.
const MAX_VEINS: f32 = 64.0;
const MAX_ORES: usize = 64;
/// The most blocks that all ores together may try to put into one column: a sixth of all there
/// is room for below the sea.
const MAX_BLOCKS_PER_COLUMN: f32 = 32_768.0;
/// Far more than any block state string needs.
const MAX_STATE_BYTES: usize = 256;

/// The heights at which veins start, as world y. Most start near `peak`, and fewer the further
/// from it, down to none at `min` and `max`: a triangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VeinHeight {
    pub min: i32,
    pub peak: i32,
    pub max: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OreProps {
    /// What a vein is made of.
    pub block: BlockState,
    /// The only block that a vein replaces.
    pub host: BlockState,
    pub height: VeinHeight,
    /// Blocks of one vein, 1 to [`MAX_VEIN_SIZE`].
    pub size: u8,
    /// How many veins start in a column, on average.
    pub veins: f32,
}

/// An ore as written in a pack.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OreDef {
    block: String,
    host: String,
    height: VeinHeight,
    size: u8,
    veins: f32,
}

impl Definition for OreDef {
    fn check(&self) -> Result<(), String> {
        let VeinHeight { min, peak, max } = self.height;
        if !(MIN_Y <= min && min <= peak && peak <= max && min < max && max <= MAX_Y) {
            return Err(format!(
                "height: {MIN_Y} <= min <= peak <= max <= {MAX_Y}, and min < max"
            ));
        }
        if !(1..=MAX_VEIN_SIZE).contains(&self.size) {
            return Err(format!("size: is from 1 to {MAX_VEIN_SIZE}"));
        }
        // Also refuses what is no number.
        if !(0.0..=MAX_VEINS).contains(&self.veins) {
            return Err(format!("veins: is from 0 to {MAX_VEINS}"));
        }
        if self.block.len().max(self.host.len()) > MAX_STATE_BYTES {
            return Err(format!("a block state is at most {MAX_STATE_BYTES} bytes"));
        }
        Ok(())
    }
}

/// All ores, in the order of their names. Where veins of two meet, the first has the place.
#[derive(Debug)]
pub struct OreRegistry {
    props: Vec<OreProps>,
    names: Vec<String>,
}

impl OreRegistry {
    pub(crate) fn build(sources: Sources<OreDef>, blocks: &BlockRegistry) -> Result<Self> {
        let mut props = Vec::with_capacity(sources.len());
        let mut names = Vec::with_capacity(sources.len());
        let mut in_a_column = 0.0;
        for (name, Source { def, file }) in sources {
            let fail = |message: String| content_error(&file, format!("ore `{name}`: {message}"));
            let state = |block: &str| {
                let state = blocks.state(block);
                state.ok_or_else(|| fail(format!("unknown block state `{block}`")))
            };
            if props.len() == MAX_ORES {
                return Err(fail("too many ores".into()));
            }
            in_a_column += def.veins * f32::from(def.size);
            if in_a_column > MAX_BLOCKS_PER_COLUMN {
                return Err(fail(format!(
                    "all ores together are at most {MAX_BLOCKS_PER_COLUMN} blocks in a column"
                )));
            }
            props.push(OreProps {
                block: state(&def.block)?,
                host: state(&def.host)?,
                height: def.height,
                size: def.size,
                veins: def.veins,
            });
            names.push(name);
        }
        Ok(Self { props, names })
    }

    /// Every ore with its name, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &OreProps)> {
        self.names.iter().map(String::as_str).zip(&self.props)
    }

    /// By its number in that order.
    pub fn get(&self, number: usize) -> Option<&OreProps> {
        self.props.get(number)
    }

    pub fn len(&self) -> usize {
        self.props.len()
    }

    pub fn is_empty(&self) -> bool {
        self.props.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use crate::Content;
    use std::fs;

    const BLOCKS: &str = r#"{"stone": (), "shine": ()}"#;

    fn load(ores: &str) -> Result<usize, String> {
        let pack = tempfile::tempdir().unwrap();
        for (folder, text) in [("blocks", BLOCKS), ("ores", ores)] {
            let folder = pack.path().join("data").join(folder);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("some.ron"), text).unwrap();
        }
        let content = Content::load(&[pack.path().to_owned()]);
        content
            .map(|content| content.ores.len())
            .map_err(|error| error.to_string())
    }

    fn ore(rest: &str) -> String {
        let fields = [
            ("block", r#""shine""#),
            ("host", r#""stone""#),
            ("height", "(min: -10, peak: 0, max: 10)"),
            ("size", "8"),
            ("veins", "2.5"),
        ];
        let replaced = rest.split_once(": ").map(|(name, _)| name);
        let mut all = vec![rest.to_owned()];
        all.extend(
            fields
                .iter()
                .filter(|(name, _)| Some(*name) != replaced)
                .map(|(name, value)| format!("{name}: {value}")),
        );
        all.retain(|field| !field.is_empty());
        format!(r#"{{"shine": ({})}}"#, all.join(", "))
    }

    #[test]
    fn an_ore_is_read_and_what_is_out_of_bounds_is_refused() {
        assert_eq!(load(&ore("")), Ok(1));
        for (bad, says) in [
            ("size: 0", "size"),
            ("size: 33", "size"),
            ("veins: -1.0", "veins"),
            ("veins: NaN", "veins"),
            ("veins: inf", "veins"),
            ("veins: 65.0", "veins"),
            ("height: (min: 3, peak: 2, max: 10)", "height"),
            ("height: (min: 0, peak: 0, max: 0)", "height"),
            ("height: (min: -999, peak: 0, max: 10)", "height"),
            ("height: (min: 0, peak: 0, max: 999)", "height"),
            (r#"block: "gone""#, "gone"),
            (r#"host: "gone""#, "gone"),
        ] {
            let error = load(&ore(bad)).unwrap_err();
            assert!(
                error.contains(says) && error.contains("shine"),
                "{bad}: {error}"
            );
        }
    }

    #[test]
    fn ores_together_cannot_fill_a_column() {
        let entry = |i| {
            format!(
                r#""o{i}": (block: "shine", host: "stone", size: 32, veins: 64.0,
                    height: (min: 0, peak: 0, max: 9)),"#
            )
        };
        let many = |n| format!("{{{}}}", (0..n).map(entry).collect::<String>());
        assert_eq!(load(&many(16)), Ok(16));
        assert!(load(&many(17)).unwrap_err().contains("together"));
        assert!(load(&many(65)).is_err());
    }
}
