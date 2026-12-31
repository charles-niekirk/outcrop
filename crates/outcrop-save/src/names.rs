//! Numbers on disk and numbers in memory.
//!
//! A [`BlockState`], a [`BiomeId`] or an [`ItemId`] means something only in the registry that it
//! came from, so a world has its own tables of names. A number in it is never given to another
//! name. When content changes, the numbers in memory move, and this maps between the two.

use std::collections::HashMap;

use outcrop_content::{BiomeRegistry, BlockRegistry, ItemRegistry};
use outcrop_types::{BiomeId, BlockState, Error, ItemId, Result};

/// The most names a world can have: a number on disk is a `u16`.
const MAX_NAMES: usize = 1 << 16;

#[derive(Debug)]
pub(crate) struct Names {
    /// By number on disk: the state in memory. Where the content lacks what the name asks for,
    /// a stand-in: the placeholder for a block that no pack defines, the default state for a
    /// block that has lost a property.
    from_disk: Vec<BlockState>,
    /// By number on disk: whether that is a stand-in.
    inexact: Vec<bool>,
    /// By state in memory: whether it stops sky light.
    blocks_sky: Vec<bool>,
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
        let exact: Vec<Option<BlockState>> = saved.iter().map(|name| blocks.state(name)).collect();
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

        let mut from_disk: Vec<BlockState> = (saved.iter().zip(&exact))
            .map(|(name, exact)| {
                let stand_in = || default_state(blocks, name).unwrap_or(placeholder);
                exact.unwrap_or_else(stand_in)
            })
            .collect();
        let mut inexact: Vec<bool> = exact.iter().map(Option::is_none).collect();
        from_disk.resize(count, BlockState::AIR);
        inexact.resize(count, false);
        for (state, &number) in to_disk.iter().enumerate() {
            if usize::from(number) >= saved.len() {
                from_disk[usize::from(number)] = BlockState(state as u16);
            }
        }
        let identity = from_disk.len() == to_disk.len()
            && (from_disk.iter().enumerate()).all(|(i, state)| state.index() == i)
            && (to_disk.iter().enumerate()).all(|(i, &number)| usize::from(number) == i);
        // Fits: a registry has at most `MAX_NAMES` states.
        let blocks_sky = (0..blocks.len())
            .map(|i| blocks.props(BlockState(i as u16)).light_filter > 0)
            .collect();
        let names = Self {
            from_disk,
            inexact,
            blocks_sky,
            to_disk,
            identity,
        };
        Ok((names, added))
    }

    pub fn is_identity(&self) -> bool {
        self.identity
    }

    /// Whether some name in the world has a stand-in.
    pub fn has_inexact(&self) -> bool {
        self.inexact.contains(&true)
    }

    /// The number that the stand-in of `number` is saved as, if it has one.
    #[inline]
    pub fn stand_in(&self, number: BlockState) -> Option<BlockState> {
        let inexact = self.inexact.get(number.index()).copied().unwrap_or(false);
        inexact.then(|| self.number(self.from_disk[number.index()]))
    }

    /// Whether a state in memory stops sky light.
    pub fn blocks_sky(&self, state: BlockState) -> bool {
        self.blocks_sky.get(state.index()).copied().unwrap_or(false)
    }

    /// `None` if the table has no such number.
    #[inline]
    pub fn state(&self, number: BlockState) -> Option<BlockState> {
        self.from_disk.get(number.index()).copied()
    }

    /// The number on disk. A state that is not of the registry reads as air, as everywhere else.
    #[inline]
    pub fn number(&self, state: BlockState) -> BlockState {
        let number = self.to_disk.get(state.index());
        BlockState(*number.unwrap_or(&self.to_disk[BlockState::AIR.index()]))
    }
}

/// The default state of the block that a name is of. `None` if no pack defines the block.
fn default_state(blocks: &BlockRegistry, name: &str) -> Option<BlockState> {
    let block = name.split_once('[').map_or(name, |(block, _)| block);
    blocks.state(block)
}

/// The same for biomes, of which there are few. On disk and in memory, [`BiomeId::UNKNOWN`] is a
/// place whose biome nobody has said, and the generator has to be asked.
#[derive(Debug)]
pub(crate) struct BiomeNames {
    /// By number on disk. `None` where the content lacks a biome of that name.
    from_disk: Vec<Option<BiomeId>>,
    /// By id in memory.
    to_disk: Vec<BiomeId>,
}

impl BiomeNames {
    /// As [`Names::new`]. Biomes that find no room in the table any more are saved as unknown,
    /// which costs nothing but the time to work them out again.
    pub fn new(saved: &[String], biomes: &BiomeRegistry) -> (Self, Vec<String>) {
        let mut from_disk: Vec<_> = saved.iter().map(|name| biomes.id(name)).collect();
        let mut added = Vec::new();
        let ids = (0..biomes.len()).map(|i| BiomeId(i as u8));
        let to_disk = ids
            .map(|id| {
                let known = from_disk.iter().position(|&other| other == Some(id));
                let number = known.unwrap_or(from_disk.len());
                if number >= BiomeId::UNKNOWN.index() {
                    return BiomeId::UNKNOWN;
                }
                if known.is_none() {
                    from_disk.push(Some(id));
                    added.extend(biomes.name(id).map(String::from));
                }
                BiomeId(number as u8)
            })
            .collect();
        (Self { from_disk, to_disk }, added)
    }

    /// Whether the content lacks a biome of the world.
    pub fn has_missing(&self) -> bool {
        self.from_disk.contains(&None)
    }

    /// Whether this is the number of a biome that the content lacks.
    pub fn is_missing(&self, number: BiomeId) -> bool {
        self.from_disk.get(number.index()) == Some(&None)
    }

    /// `None` if the table has no such number. Biomes that the content lacks are unknown.
    pub fn biome(&self, number: BiomeId) -> Option<BiomeId> {
        if number == BiomeId::UNKNOWN {
            return Some(number);
        }
        let known = self.from_disk.get(number.index());
        known.map(|biome| biome.unwrap_or(BiomeId::UNKNOWN))
    }

    /// The number on disk. One that is not of the registry is unknown.
    pub fn number(&self, biome: BiomeId) -> BiomeId {
        let number = self.to_disk.get(biome.index()).copied();
        number.unwrap_or(BiomeId::UNKNOWN)
    }
}

/// The same for items. One that the content lacks has a number in memory too, after those of the
/// registry, so nothing in the game can use it, but wherever it goes it stays what it is.
#[derive(Debug)]
pub(crate) struct ItemNames {
    /// By number on disk.
    from_disk: Vec<ItemId>,
    /// By id in memory.
    to_disk: Vec<u16>,
}

impl ItemNames {
    /// As [`Names::new`].
    pub fn new(saved: &[String], items: &ItemRegistry) -> Result<(Self, Vec<String>)> {
        let ids = (0..items.len()).map(|i| ItemId(i as u16));
        let known: HashMap<&str, usize> = (saved.iter().enumerate())
            .map(|(number, name)| (name.as_str(), number))
            .collect();
        let new = ids.filter_map(|id| items.name(id).filter(|name| !known.contains_key(name)));
        let added: Vec<String> = new.map(String::from).collect();

        let mut to_disk = vec![0; items.len()];
        let mut from_disk = Vec::with_capacity(saved.len() + added.len());
        for (number, name) in saved.iter().chain(&added).enumerate() {
            let number = u16::try_from(number).map_err(|_| too_many())?;
            let id = match items.id(name) {
                Some(id) => {
                    to_disk[id.index()] = number;
                    id
                }
                None => {
                    to_disk.push(number);
                    ItemId(u16::try_from(to_disk.len() - 1).map_err(|_| too_many())?)
                }
            };
            from_disk.push(id);
        }
        Ok((Self { from_disk, to_disk }, added))
    }

    /// `None` if the table has no such number.
    pub fn item(&self, number: u16) -> Option<ItemId> {
        self.from_disk.get(usize::from(number)).copied()
    }

    /// The number on disk. `None` for an id that is neither of the registry nor of this world.
    pub fn number(&self, item: ItemId) -> Option<u16> {
        self.to_disk.get(item.index()).copied()
    }
}

fn too_many() -> Error {
    Error::Storage(format!(
        "a world can have at most {MAX_NAMES} block states, and as many items"
    ))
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
        assert!(new.is_identity() && !new.has_inexact());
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
        assert!(!names.is_identity() && names.has_inexact());
        let state = |name: &str| blocks.state(name).unwrap();
        let from = |number: u16| names.state(BlockState(number)).unwrap();
        assert_eq!(from(0), BlockState::AIR);
        assert_eq!(from(1), blocks.placeholder());
        // Stand-ins, under the numbers that they are saved as: a placeholder for the block that
        // is gone, the default state for a property that is.
        let stand_in = |number: u16| names.stand_in(BlockState(number));
        assert_eq!(stand_in(1), Some(names.number(blocks.placeholder())));
        assert_eq!(stand_in(2), None);
        assert_eq!(stand_in(3), Some(names.number(state("log"))));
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

    #[test]
    fn an_item_that_is_gone_keeps_its_name() {
        let pack = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base");
        let content = Content::load(&[pack]).unwrap();
        let items = &content.items;
        let (_, table) = ItemNames::new(&[], items).unwrap();
        assert_eq!(table.len(), items.len());

        let old = ["was_here", "stone", "gone_too"].map(String::from);
        let (names, added) = ItemNames::new(&old, items).unwrap();
        assert_eq!(added.len(), items.len() - 1);
        assert_eq!(names.item(1), items.id("stone"));
        let gone = [0, 2].map(|number| names.item(number).unwrap());
        assert_ne!(gone[0], gone[1]);
        for id in gone {
            assert_eq!(items.get(id), None);
        }
        for number in 0..(old.len() + added.len()) as u16 {
            let id = names.item(number).unwrap();
            assert_eq!(names.number(id), Some(number));
        }
        assert_eq!(names.item(u16::MAX), None);
        assert_eq!(names.number(ItemId(u16::MAX)), None);
    }
}
