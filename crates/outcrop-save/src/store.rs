//! The redb file.

use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use outcrop_content::Content;
use outcrop_protocol::{PlayerData, WorldMeta, WorldStore};
use outcrop_types::{BlockState, ColumnPos, Error, Result};
use outcrop_world::Column;
use redb::{Builder, Database, ReadableDatabase, ReadableTable, TableDefinition, WriteTransaction};
use rustc_hash::FxHashSet;

use crate::format::{self, Codec, corrupt};
use crate::names::Names;

const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const BLOCKS: TableDefinition<u16, &str> = TableDefinition::new("blocks");
const COLUMNS: TableDefinition<(i32, i32), &[u8]> = TableDefinition::new("columns");
const PLAYERS: TableDefinition<&str, &[u8]> = TableDefinition::new("players");
const DAMAGED: TableDefinition<(i32, i32), &[u8]> = TableDefinition::new("damaged");

const FORMAT_KEY: &str = "format";
const WORLD_KEY: &str = "world";

/// The file in a world's folder.
pub const FILE_NAME: &str = "world.redb";
/// The version of the file as a whole.
pub const FORMAT: u32 = 1;

/// redb would take up to a gigabyte, and a game reads a column once.
const CACHE_BYTES: usize = 16 << 20;
/// Longer names are not kept: what a client says is not to fill the file.
const MAX_PLAYER_NAME_BYTES: usize = 256;

/// One world in a folder. See the [crate](crate) for what is in it.
///
/// Calls block on the disk. Every write is one transaction, which is on the disk when the call
/// returns: after a crash it is there as a whole or not at all.
pub struct RedbStore {
    db: Database,
    path: PathBuf,
    names: Names,
    placeholder: BlockState,
    codec: Codec,
    /// Columns that could not be read. Their bytes are kept aside before they are overwritten.
    damaged: FxHashSet<ColumnPos>,
}

impl RedbStore {
    /// Opens the world in `dir`, or makes an empty one there. `content` says what the numbers
    /// of the blocks mean.
    ///
    /// Reads and checks the whole file, which takes longer the larger the world is.
    ///
    /// # Errors
    /// [`Error::SaveTooNew`] for a world of a newer game, [`Error::CorruptSave`] if the file is
    /// damaged, [`Error::Io`] if it cannot be read or written, and [`Error::Storage`] if the
    /// world is open already.
    pub fn open(dir: &Path, content: &Content) -> Result<Self> {
        let path = dir.join(FILE_NAME);
        guard(|| {
            fs::create_dir_all(dir).map_err(|source| io_error(dir, source))?;
            if !path
                .try_exists()
                .map_err(|source| io_error(&path, source))?
            {
                create(&path)?;
            }
            // `open`, not `create`: a file that was emptied is damage and not a new world.
            let db = builder()
                .set_check_integrity_on_open(true)
                .open(&path)
                .map_err(|error| db_error(&path, error))?;
            check_format(&db, &path)?;
            let names = load_names(&db, &path, content)?;
            Ok(Self {
                db,
                path: path.clone(),
                names,
                placeholder: content.blocks.placeholder(),
                codec: Codec::new()?,
                damaged: FxHashSet::default(),
            })
        })
    }

    /// Writes in one transaction.
    fn write(
        &mut self,
        work: impl FnOnce(&mut Self, &WriteTransaction) -> Result<()>,
    ) -> Result<()> {
        guard(|| {
            let transaction = self
                .db
                .begin_write()
                .map_err(|error| db_error(&self.path, error))?;
            // Dropped without commit on an error, which undoes all of it.
            work(self, &transaction)?;
            transaction
                .commit()
                .map_err(|error| db_error(&self.path, error))
        })
    }

    /// The bytes of a value, or `None`.
    fn read<K: redb::Key + 'static>(
        &self,
        table: TableDefinition<K, &[u8]>,
        key: K::SelfType<'_>,
    ) -> Result<Option<Vec<u8>>> {
        let error = |error: redb::Error| db_error(&self.path, error);
        let transaction = self.db.begin_read().map_err(|e| error(e.into()))?;
        let table = transaction.open_table(table).map_err(|e| error(e.into()))?;
        let value = table.get(key).map_err(|e| error(e.into()))?;
        Ok(value.map(|value| value.value().to_vec()))
    }

    fn put_columns(
        &mut self,
        transaction: &WriteTransaction,
        columns: &[Arc<Column>],
    ) -> Result<()> {
        let path = self.path.clone();
        let error = |error: redb::Error| db_error(&path, error);
        let mut table = transaction
            .open_table(COLUMNS)
            .map_err(|e| error(e.into()))?;
        // Only needed where a name is unknown, or a column could not be read.
        let look_back = self.names.has_unknown();
        for column in columns {
            let key = (column.pos.x, column.pos.z);
            let damaged = self.damaged.contains(&column.pos);
            let mut stored = self.codec.stored(column, &self.names);
            if damaged || look_back {
                let old = table.get(key).map_err(|e| error(e.into()))?;
                if let Some(old) = old.map(|old| old.value().to_vec()) {
                    match self.codec.read_column(&old) {
                        Ok(old) if look_back => {
                            self.codec.keep_unknown(
                                &mut stored,
                                &old,
                                &self.names,
                                self.placeholder,
                            );
                        }
                        Ok(_) => {}
                        Err(reason) => {
                            tracing::warn!(?key, "keeping a column that cannot be read: {reason}");
                            let mut aside = transaction
                                .open_table(DAMAGED)
                                .map_err(|e| error(e.into()))?;
                            // The first bytes are the ones that may still hold something.
                            if aside.get(key).map_err(|e| error(e.into()))?.is_none() {
                                aside
                                    .insert(key, old.as_slice())
                                    .map_err(|e| error(e.into()))?;
                            }
                        }
                    }
                }
            }
            let value = self.codec.encode_stored(&stored)?;
            table
                .insert(key, value.as_slice())
                .map_err(|e| error(e.into()))?;
        }
        Ok(())
    }

    fn put(&mut self, table: TableDefinition<&str, &[u8]>, key: &str, value: &[u8]) -> Result<()> {
        self.write(|store, transaction| {
            let error = |error: redb::Error| db_error(&store.path, error);
            let mut table = transaction.open_table(table).map_err(|e| error(e.into()))?;
            table.insert(key, value).map_err(|e| error(e.into()))?;
            Ok(())
        })
    }
}

impl WorldStore for RedbStore {
    fn load_meta(&mut self) -> Result<Option<WorldMeta>> {
        guard(|| {
            let value = self.read(META, WORLD_KEY)?;
            value.map(|value| format::decode_meta(&value)).transpose()
        })
    }

    fn save_meta(&mut self, meta: &WorldMeta) -> Result<()> {
        let value = format::encode_meta(meta)?;
        self.put(META, WORLD_KEY, &value)
    }

    fn load_column(&mut self, pos: ColumnPos) -> Result<Option<Column>> {
        guard(|| {
            let Some(value) = self.read(COLUMNS, (pos.x, pos.z))? else {
                return Ok(None);
            };
            let column = self.codec.decode_column(pos, &value, &self.names);
            if column.is_err() {
                self.damaged.insert(pos);
            }
            column.map(Some)
        })
    }

    fn save_columns(&mut self, columns: &[Arc<Column>]) -> Result<()> {
        if columns.is_empty() {
            return Ok(());
        }
        self.write(|store, transaction| store.put_columns(transaction, columns))?;
        for column in columns {
            self.damaged.remove(&column.pos);
        }
        Ok(())
    }

    fn saved_columns(&mut self) -> Result<Vec<ColumnPos>> {
        guard(|| {
            let error = |error: redb::Error| db_error(&self.path, error);
            let transaction = self.db.begin_read().map_err(|e| error(e.into()))?;
            let table = transaction
                .open_table(COLUMNS)
                .map_err(|e| error(e.into()))?;
            let keys = table.iter().map_err(|e| error(e.into()))?;
            keys.map(|entry| {
                let (key, _) = entry.map_err(|e| error(e.into()))?;
                let (x, z) = key.value();
                Ok(ColumnPos::new(x, z))
            })
            .collect()
        })
    }

    fn load_player(&mut self, name: &str) -> Result<Option<PlayerData>> {
        guard(|| {
            let value = self.read(PLAYERS, name)?;
            value.map(|value| format::decode_player(&value)).transpose()
        })
    }

    fn save_player(&mut self, name: &str, player: &PlayerData) -> Result<()> {
        if name.len() > MAX_PLAYER_NAME_BYTES {
            return Err(Error::Storage(format!(
                "a player's name of {} bytes is too long to save",
                name.len()
            )));
        }
        let value = format::encode_player(player)?;
        self.put(PLAYERS, name, &value)
    }
}

fn builder() -> Builder {
    let mut builder = Builder::new();
    builder.set_cache_size(CACHE_BYTES);
    builder
}

/// Makes an empty world beside `path` and then moves it there, so that a crash never leaves half
/// a file that the next start would call damaged.
fn create(path: &Path) -> Result<()> {
    let new = path.with_extension("redb.new");
    match fs::remove_file(&new) {
        Err(source) if source.kind() != io::ErrorKind::NotFound => {
            return Err(io_error(&new, source));
        }
        _ => {}
    }
    let db = builder()
        .create(&new)
        .map_err(|error| db_error(&new, error))?;
    let error = |error: redb::Error| db_error(&new, error);
    let transaction = db.begin_write().map_err(|e| error(e.into()))?;
    {
        let mut meta = transaction.open_table(META).map_err(|e| error(e.into()))?;
        meta.insert(FORMAT_KEY, FORMAT.to_le_bytes().as_slice())
            .map_err(|e| error(e.into()))?;
    }
    transaction
        .open_table(BLOCKS)
        .map_err(|e| error(e.into()))?;
    transaction
        .open_table(COLUMNS)
        .map_err(|e| error(e.into()))?;
    transaction
        .open_table(PLAYERS)
        .map_err(|e| error(e.into()))?;
    transaction
        .open_table(DAMAGED)
        .map_err(|e| error(e.into()))?;
    transaction.commit().map_err(|e| error(e.into()))?;
    drop(db);
    fs::rename(&new, path).map_err(|source| io_error(path, source))
}

fn check_format(db: &Database, path: &Path) -> Result<()> {
    let error = |error: redb::Error| db_error(path, error);
    let transaction = db.begin_read().map_err(|e| error(e.into()))?;
    let table = transaction.open_table(META).map_err(|e| error(e.into()))?;
    let value = table.get(FORMAT_KEY).map_err(|e| error(e.into()))?;
    let value = value.ok_or_else(|| corrupt("the file is no Outcrop world"))?;
    let found = <[u8; 4]>::try_from(value.value())
        .map(u32::from_le_bytes)
        .map_err(|_| corrupt("the version of the file is no number"))?;
    match found {
        FORMAT => Ok(()),
        0 => Err(corrupt("the file has version 0, which never was")),
        _ => Err(Error::SaveTooNew {
            found,
            supported: FORMAT,
        }),
    }
}

/// Reads the table of names and adds those that the content has and it has not.
fn load_names(db: &Database, path: &Path, content: &Content) -> Result<Names> {
    let error = |error: redb::Error| db_error(path, error);
    let mut saved = Vec::new();
    {
        let transaction = db.begin_read().map_err(|e| error(e.into()))?;
        let table = transaction
            .open_table(BLOCKS)
            .map_err(|e| error(e.into()))?;
        for entry in table.iter().map_err(|e| error(e.into()))? {
            let (number, name) = entry.map_err(|e| error(e.into()))?;
            // In order of their keys, which therefore count up from zero.
            if usize::from(number.value()) != saved.len() {
                return Err(corrupt("the table of block names has gaps"));
            }
            saved.push(name.value().to_owned());
        }
    }
    let (names, added) = Names::new(&saved, &content.blocks)?;
    if !added.is_empty() {
        let transaction = db.begin_write().map_err(|e| error(e.into()))?;
        {
            let mut table = transaction
                .open_table(BLOCKS)
                .map_err(|e| error(e.into()))?;
            for (i, name) in added.iter().enumerate() {
                // Fits: `Names` refuses a longer table.
                let number = (saved.len() + i) as u16;
                table
                    .insert(number, name.as_str())
                    .map_err(|e| error(e.into()))?;
            }
        }
        transaction.commit().map_err(|e| error(e.into()))?;
    }
    Ok(names)
}

/// Damaged files are reported by redb, but should some bytes still make it panic, that must not
/// end the game.
fn guard<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|panic| {
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("for an unknown reason");
        Err(corrupt(format!("the database code panicked: {message}")))
    })
}

fn io_error(path: &Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}

fn db_error(path: &Path, error: impl Into<redb::Error>) -> Error {
    match error.into() {
        redb::Error::Corrupted(message) => corrupt(message),
        redb::Error::UpgradeRequired(version) => {
            corrupt(format!("the database has the old format {version}"))
        }
        redb::Error::TableDoesNotExist(name) => corrupt(format!("the table {name} is missing")),
        mismatch @ redb::Error::TableTypeMismatch(_) => corrupt(mismatch.to_string()),
        redb::Error::DatabaseAlreadyOpen => Error::Storage(format!(
            "{} is open already: is the game running twice?",
            path.display()
        )),
        // What redb says of a file that is no database, or that ends too soon.
        redb::Error::Io(source)
            if matches!(
                source.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
            ) =>
        {
            corrupt(format!("{}: {source}", path.display()))
        }
        redb::Error::Io(source) => io_error(path, source),
        other => Error::Storage(format!("{}: {other}", path.display())),
    }
}
