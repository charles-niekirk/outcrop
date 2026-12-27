//! Numbers on disk and numbers in memory.
//!
//! A [`BlockState`] means something only in the registry that it came from, so a world has its own
//! table of names. A number in it is never given to another name. When content changes, the
//! numbers in memory move, and this maps between the two.

use std::collections::HashMap;

use outcrop_content::BlockRegistry;
use outcrop_types::{BlockState, Error, Result};

/// The most names a world can have: a number on disk is a `u16`.
const MAX_NAMES: usize = 1 << 16;

#[derive(Debug)]
pub(crate) struct Names {
    /// By number on disk: the state in memory. For a name that no pack defines it is the
    /// placeholder.
    from_disk: Vec<BlockState>,
    /// By number on disk: whether no pack defines it.
    unknown: Vec<bool>,
    /// By state in memory.
    to_disk: Vec<u16>,
    /// Whether numbers on disk and in memory are the same, so that nothing needs mapping.
    identity: bool,
}

impl Names {
    /// `saved` are the names of the table, by number. Every state of the registry that they lack
    /// is returned to be added, in the order of the numbers that it gets.
    ///
    /// # Errors
    /// If the table would need more numbers than there are.
    pub fn new(saved: &[String], blocks: &BlockRegistry) -> Result<(Self, Vec<String>)> {
        let placeholder = blocks.placeholder();
        let resolved: Vec<Option<BlockState>> =
            saved.iter().map(|name| resolve(blocks, name)).collect();
        let mut of_name: HashMap<&str, usize> = HashMap::with_capacity(saved.len());
        for (number, name) in saved.iter().enumerate() {
            of_name.entry(name).or_insert(number);
        }

        let mut to_disk = Vec::with_capacity(blocks.len());
        let mut added: Vec<String> = Vec::new();
        for i in 0..blocks.len() {
            // Fits: a registry has at most `MAX_NAMES` states.
            let name = blocks.name(BlockState(i as u16));
            let number = of_name.get(name.as_str()).copied().unwrap_or_else(|| {
                added.push(name);
                saved.len() + added.len() - 1
            });
            let Ok(number) = u16::try_from(number) else {
                return Err(too_many());
            };
            to_disk.push(number);
        }
        let count = saved.len() + added.len();
        if count > MAX_NAMES {
            return Err(too_many());
        }

        let mut from_disk: Vec<BlockState> = resolved
            .iter()
            .map(|state| state.unwrap_or(placeholder))
            .collect();
        let mut unknown: Vec<bool> = resolved.iter().map(Option::is_none).collect();
        from_disk.resize(count, BlockState::AIR);
        unknown.resize(count, false);
        for (state, &number) in to_disk.iter().enumerate() {
            if usize::from(number) >= saved.len() {
                from_disk[usize::from(number)] = BlockState(state as u16);
            }
        }
        let identity = from_disk.len() == to_disk.len()
            && (from_disk.iter().enumerate()).all(|(i, state)| state.index() == i)
            && (to_disk.iter().enumerate()).all(|(i, &number)| usize::from(number) == i);
        let names = Self {
            from_disk,
            unknown,
            to_disk,
            identity,
        };
        Ok((names, added))
    }

    pub fn is_identity(&self) -> bool {
        self.identity
    }

    /// Whether some name in the world is defined by no pack.
    pub fn has_unknown(&self) -> bool {
        self.unknown.contains(&true)
    }

    /// `None` if the table has no such number.
    #[inline]
    pub fn state(&self, number: BlockState) -> Option<BlockState> {
        self.from_disk.get(number.index()).copied()
    }

    /// Whether the number stands for a name that no pack defines.
    #[inline]
    pub fn is_unknown(&self, number: BlockState) -> bool {
        self.unknown.get(number.index()).copied().unwrap_or(false)
    }

    /// The number on disk. A state that is not of the registry reads as air, as everywhere else.
    #[inline]
    pub fn number(&self, state: BlockState) -> BlockState {
        let number = self.to_disk.get(state.index());
        BlockState(*number.unwrap_or(&self.to_disk[BlockState::AIR.index()]))
    }
}

/// The state of a name. A block that is there but has lost a property, or a value of one, takes
/// its default state. `None` if no pack defines the block.
fn resolve(blocks: &BlockRegistry, name: &str) -> Option<BlockState> {
    blocks.state(name).or_else(|| {
        let block = name.split_once('[').map_or(name, |(block, _)| block);
        blocks.state(block)
    })
}

fn too_many() -> Error {
    Error::Storage(format!("a world can have at most {MAX_NAMES} block states"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use outcrop_content::Content;

    #[test]
    fn a_new_world_needs_no_mapping_and_an_old_one_keeps_its_numbers() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let blocks = &content.blocks;

        let (new, table) = Names::new(&[], blocks).unwrap();
        assert!(new.is_identity() && !new.has_unknown());
        assert_eq!(table.len(), blocks.len());
        let (again, added) = Names::new(&table, blocks).unwrap();
        assert!(again.is_identity() && added.is_empty());

        // An old table: another order, a block that is gone, and a property that is gone.
        let old: Vec<String> = [
            "air",
            "was_here",
            "stone",
            "log[facing=up]",
            "sand[wet=yes]",
        ]
        .map(String::from)
        .into();
        let (names, added) = Names::new(&old, blocks).unwrap();
        assert!(!names.is_identity() && names.has_unknown());
        let state = |name: &str| blocks.state(name).unwrap();
        let from = |number: u16| names.state(BlockState(number)).unwrap();
        assert_eq!(from(0), BlockState::AIR);
        assert_eq!(from(1), blocks.placeholder());
        assert!(names.is_unknown(BlockState(1)) && !names.is_unknown(BlockState(2)));
        assert_eq!(from(2), state("stone"));
        assert_eq!(from(3), state("log"));
        assert_eq!(from(4), state("sand"));
        // Every state has a number, and gets back what it was.
        for i in 0..blocks.len() {
            let number = names.number(BlockState(i as u16));
            assert_eq!(names.state(number), Some(BlockState(i as u16)));
        }
        assert_eq!(names.number(state("stone")), BlockState(2));
        assert_eq!(added.len(), {
            // Only `air` and `stone` had their names already.
            blocks.len() - 2
        });
        assert_eq!(names.state(BlockState(u16::MAX)), None);
    }
}
