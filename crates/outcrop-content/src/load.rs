//! Reads the RON files of the packs into definitions, without resolving any reference.
//!
//! Every mistake is reported with the file and, wherever one can be told, the entry.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use outcrop_types::{Error, Result};
use ron::extensions::Extensions;
use ron::value::RawValue;
use serde::de::{DeserializeOwned, Deserializer, MapAccess, Visitor};

use crate::biome::BiomeDef;
use crate::block::BlockDef;
use crate::feature::FeatureDef;
use crate::food::FoodDef;
use crate::item::ItemDef;
use crate::loot::LootDef;
use crate::ore::OreDef;
use crate::texture::AnimationDef;
use crate::tool::ToolDef;

/// Limits that keep a damaged or hostile pack from using unbounded memory.
const MAX_FILE_BYTES: u64 = 1 << 20;
const MAX_FILES_PER_FOLDER: usize = 1024;
const MAX_ENTRIES: usize = 1 << 16;
const MAX_NAME_BYTES: usize = 64;

/// The folders `data` may hold. Anything else is taken to be a typo.
const FOLDERS: [&str; 9] = [
    "animations",
    "biomes",
    "blocks",
    "features",
    "food",
    "items",
    "loot",
    "ores",
    "tools",
];

/// What a pack defines.
pub(crate) trait Definition: DeserializeOwned {
    /// What can be told from the definition alone. It runs as each file is read, so that
    /// what is kept until the last one stays small whatever the packs hold.
    fn check(&self) -> Result<(), String>;
}

/// One definition and the file it came from.
#[derive(Debug)]
pub(crate) struct Source<T> {
    pub def: T,
    pub file: PathBuf,
}

/// Definitions by name. The order of a `BTreeMap` is the order they get numbered in.
pub(crate) type Sources<T> = BTreeMap<String, Source<T>>;

#[derive(Debug)]
pub(crate) struct PackSources {
    pub blocks: Sources<BlockDef>,
    pub items: Sources<ItemDef>,
    pub biomes: Sources<BiomeDef>,
    pub ores: Sources<OreDef>,
    pub features: Sources<FeatureDef>,
    pub animations: Sources<AnimationDef>,
    pub tools: Sources<ToolDef>,
    pub loot: Sources<LootDef>,
    pub food: Sources<FoodDef>,
}

pub(crate) fn content_error(file: &Path, message: impl Into<String>) -> Error {
    Error::Content {
        file: file.display().to_string(),
        message: message.into(),
    }
}

fn io_error(path: &Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}

pub(crate) fn read(packs: &[PathBuf]) -> Result<PackSources> {
    let mut sources = PackSources {
        blocks: BTreeMap::new(),
        items: BTreeMap::new(),
        biomes: BTreeMap::new(),
        ores: BTreeMap::new(),
        features: BTreeMap::new(),
        animations: BTreeMap::new(),
        tools: BTreeMap::new(),
        loot: BTreeMap::new(),
        food: BTreeMap::new(),
    };
    for pack in packs {
        let data = pack.join("data");
        for (name, path) in list(&data)? {
            if !FOLDERS.contains(&name.as_str()) {
                return Err(content_error(
                    &path,
                    format!("unknown folder, expected one of {FOLDERS:?}"),
                ));
            }
        }
        read_folder(&data.join("blocks"), "block", &mut sources.blocks)?;
        read_folder(&data.join("items"), "item", &mut sources.items)?;
        read_folder(&data.join("biomes"), "biome", &mut sources.biomes)?;
        read_folder(&data.join("ores"), "ore", &mut sources.ores)?;
        read_folder(&data.join("features"), "feature", &mut sources.features)?;
        let animations = data.join("animations");
        read_folder(&animations, "animation", &mut sources.animations)?;
        read_folder(&data.join("tools"), "tool", &mut sources.tools)?;
        read_folder(&data.join("loot"), "loot table", &mut sources.loot)?;
        read_folder(&data.join("food"), "food", &mut sources.food)?;
    }
    Ok(sources)
}

/// What a directory holds, sorted by name. Hidden files are left out.
fn list(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| io_error(dir, e))? {
        let entry = entry.map_err(|e| io_error(dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if found.len() == MAX_FILES_PER_FOLDER {
            return Err(content_error(dir, "too many files"));
        }
        found.push((name, entry.path()));
    }
    found.sort();
    Ok(found)
}

fn read_folder<T: Definition>(dir: &Path, kind: &str, into: &mut Sources<T>) -> Result<()> {
    // A pack need not hold every kind of content.
    if !dir.try_exists().map_err(|e| io_error(dir, e))? {
        return Ok(());
    }
    for (name, path) in list(dir)? {
        if !name.ends_with(".ron") {
            return Err(content_error(&path, "only `.ron` files belong here"));
        }
        read_file(&path, kind, into)?;
    }
    Ok(())
}

fn read_text(path: &Path) -> Result<String> {
    // Checked before opening: a pipe would block and a device never ends.
    if !fs::metadata(path).map_err(|e| io_error(path, e))?.is_file() {
        return Err(content_error(path, "not a file"));
    }
    let file = fs::File::open(path).map_err(|e| io_error(path, e))?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| io_error(path, e))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(content_error(
            path,
            format!("larger than {MAX_FILE_BYTES} bytes"),
        ));
    }
    String::from_utf8(bytes).map_err(|_| content_error(path, "not valid UTF-8"))
}

fn read_file<T: Definition>(path: &Path, kind: &str, into: &mut Sources<T>) -> Result<()> {
    let text = read_text(path)?;
    // Each entry is first cut out as raw text and then parsed by itself, so that a mistake in
    // it can be reported under its name.
    let entries = ron::Options::default()
        .from_str::<Entries>(&text)
        .map_err(|e| content_error(path, format!("{} at {}", e.code, e.span.start)))?;

    let options = ron::Options::default().with_default_extension(Extensions::IMPLICIT_SOME);
    for (name, raw) in entries.0 {
        if !is_name(&name) {
            return Err(content_error(
                path,
                format!(
                    "{kind} `{name}`: a name is 1 to {MAX_NAME_BYTES} of `a`-`z`, `0`-`9` and `_`"
                ),
            ));
        }
        let def = options.from_str::<T>(raw.get_ron()).map_err(|e| {
            // The position is relative to the entry: move it to where the entry sits.
            let offset = raw.get_ron().as_ptr() as usize - text.as_ptr() as usize;
            let before = &text[..offset];
            let mut at = e.span.start;
            if at.line == 1 {
                at.col += before.chars().rev().take_while(|&c| c != '\n').count();
            }
            at.line += before.matches('\n').count();
            content_error(path, format!("{kind} `{name}`: {} at {at}", e.code))
        })?;
        def.check()
            .map_err(|message| content_error(path, format!("{kind} `{name}`: {message}")))?;
        if into.len() == MAX_ENTRIES {
            return Err(content_error(path, format!("too many {kind}s")));
        }
        match into.entry(name) {
            Entry::Vacant(slot) => {
                slot.insert(Source {
                    def,
                    file: path.to_owned(),
                });
            }
            Entry::Occupied(slot) => {
                return Err(content_error(
                    path,
                    format!(
                        "{kind} `{}` is already defined in {}",
                        slot.key(),
                        slot.get().file.display()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Whether `name` can name a block, an item, a biome, an ore or an animation. It excludes the
/// characters of a state string.
pub(crate) fn is_name(name: &str) -> bool {
    (1..=MAX_NAME_BYTES).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The top level of a file: a map from name to entry that keeps repeated names, which a map
/// type would silently merge.
struct Entries<'a>(Vec<(String, &'a RawValue)>);

impl<'de: 'a, 'a> serde::Deserialize<'de> for Entries<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntriesVisitor<'a>(PhantomData<&'a ()>);

        impl<'de: 'a, 'a> Visitor<'de> for EntriesVisitor<'a> {
            type Value = Entries<'a>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map from name to definition, `{ \"name\": (...), }`")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Entries(entries))
            }
        }

        deserializer.deserialize_map(EntriesVisitor(PhantomData))
    }
}
