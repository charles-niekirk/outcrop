//! The redb file.

use std::fs::{self, File, TryLockError};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use outcrop_content::Content;
use outcrop_protocol::{PlayerData, WorldMeta, WorldStore};
use outcrop_types::{ColumnPos, Error, Result};
use outcrop_world::Column;
use redb::{Builder, Database, ReadableDatabase, ReadableTable, TableDefinition, WriteTransaction};
use rustc_hash::FxHashSet;

use crate::format::{self, Codec, Tables, corrupt};
use crate::names::{BiomeNames, ItemNames, Names};

const META: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
const BLOCKS: TableDefinition<u16, &str> = TableDefinition::new("blocks");
const BIOMES: TableDefinition<u8, &str> = TableDefinition::new("biomes");
const ITEMS: TableDefinition<u16, &str> = TableDefinition::new("items");
const COLUMNS: TableDefinition<(i32, i32), &[u8]> = TableDefinition::new("columns");
const PLAYERS: TableDefinition<&str, &[u8]> = TableDefinition::new("players");
const DAMAGED: TableDefinition<(i32, i32), &[u8]> = TableDefinition::new("damaged");
const DAMAGED_PLAYERS: TableDefinition<&str, &[u8]> = TableDefinition::new("damaged_players");

const FORMAT_KEY: &str = "format";
const WORLD_KEY: &str = "world";

/// The file in a world's folder.
pub const FILE_NAME: &str = "world.redb";
/// The version of the file as a whole. A newer value of any kind needs a newer file: see
/// `VERSIONS` in `format.rs`.
pub const FORMAT: u32 = 5;
/// Locked as long as the world is open. redb locks its file too, but lets go of it while the
/// store opens the file again after an error.
pub(crate) const LOCK_NAME: &str = "world.lock";

/// redb would take up to a gigabyte, and a game reads a column once.
const CACHE_BYTES: usize = 16 << 20;
/// Longer names are not kept: what a client says is not to fill the file.
const MAX_PLAYER_NAME_BYTES: usize = 256;

/// How the database is opened, again after an error. Tests put a disk that fails in between.
pub(crate) type Opener = Box<dyn FnMut(&Path) -> Result<Database> + Send>;

/// One world in a folder. See the [crate](crate) for what is in it.
///
/// Calls block on the disk. Every write is one transaction, which is on the disk when the call
/// returns: after a crash it is there as a whole or not at all. A disk that fails for a while,
/// because it is full for example, costs what was written in that time and nothing after it.
pub struct RedbStore {
    /// `None` after an error, until the next call opens it again. Goes before the lock.
    db: Option<Database>,
    open: Opener,
    path: PathBuf,
    tables: Tables,
    codec: Codec,
    /// Columns that could not be read. Their bytes are kept aside before they are overwritten.
    damaged: FxHashSet<ColumnPos>,
    _lock: File,
}

impl RedbStore {
    /// Opens the world in `dir`, or makes an empty one there. `content` says what the numbers
    /// of the blocks, biomes and items mean.
    ///
    /// Reads and checks the whole file, which takes longer the larger the world is.
    ///
    /// # Errors
    /// [`Error::SaveTooNew`] for a world of a newer game, [`Error::CorruptSave`] if the file is
    /// damaged, [`Error::Io`] if it cannot be read or written, and [`Error::Storage`] if the
    /// world is open already.
    pub fn open(dir: &Path, content: &Content) -> Result<Self> {
        let open = |path: &Path| {
            // `open`, not `create`: a file that was emptied is damage and not a new world.
            let opened = builder().set_check_integrity_on_open(true).open(path);
            opened.map_err(|error| db_error(path, error))
        };
        Self::open_through(dir, content, Box::new(open))
    }

    pub(crate) fn open_through(dir: &Path, content: &Content, mut open: Opener) -> Result<Self> {
        let path = dir.join(FILE_NAME);
        guard(|| {
            fs::create_dir_all(dir).map_err(|source| io_error(dir, source))?;
            // Before looking for the file: two games that start at once must not both make it.
            let lock = lock(dir)?;
            if !path
                .try_exists()
                .map_err(|source| io_error(&path, source))?
            {
                create(&path)?;
            }
            let db = open(&path)?;
            check_format(&db, &path)?;
            let tables = Tables {
                names: load_names(&db, &path, content)?,
                biomes: load_biome_names(&db, &path, content)?,
                items: load_item_names(&db, &path, content)?,
            };
            Ok(Self {
                db: Some(db),
                open,
                path: path.clone(),
                tables,
                codec: Codec::new()?,
                damaged: FxHashSet::default(),
                _lock: lock,
            })
        })
    }

    /// Runs `work` on the database. redb refuses everything after one I/O error, so after any
    /// error the database is closed, and `work` runs once more on a newly opened one. An error
    /// of long ago then costs nothing, and one that lasts is returned, to be tried again later.
    fn with_database<T>(
        &mut self,
        mut work: impl FnMut(&mut Self, &Database) -> Result<T>,
    ) -> Result<T> {
        let mut again = true;
        loop {
            let done = guard(|| {
                let db = match self.db.take() {
                    Some(db) => db,
                    None => (self.open)(&self.path)?,
                };
                let done = work(self, &db);
                if done.is_ok() {
                    self.db = Some(db);
                }
                done
            });
            if done.is_ok() || !std::mem::take(&mut again) {
                return done;
            }
        }
    }

    /// Writes in one transaction.
    fn write(
        &mut self,
        mut work: impl FnMut(&mut Self, &WriteTransaction) -> Result<()>,
    ) -> Result<()> {
        self.with_database(|store, db| {
            let transaction = db
                .begin_write()
                .map_err(|error| db_error(&store.path, error))?;
            // Dropped without commit on an error, which undoes all of it.
            work(store, &transaction)?;
            transaction
                .commit()
                .map_err(|error| db_error(&store.path, error))
        })
    }

    /// The bytes of a value, or `None`.
    fn value<'k, K: redb::Key + 'static>(
        &mut self,
        table: TableDefinition<K, &[u8]>,
        key: K::SelfType<'k>,
    ) -> Result<Option<Vec<u8>>>
    where
        K::SelfType<'k>: Copy,
    {
        self.with_database(|store, db| {
            let error = |error: redb::Error| db_error(&store.path, error);
            let transaction = db.begin_read().map_err(|e| error(e.into()))?;
            let table = transaction.open_table(table).map_err(|e| error(e.into()))?;
            let value = table.get(key).map_err(|e| error(e.into()))?;
            Ok(value.map(|value| value.value().to_vec()))
        })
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
        // Only needed where content lacks something of the world, or a column could not be read.
        let look_back = self.tables.names.has_inexact() || self.tables.biomes.has_missing();
        for column in columns {
            let key = (column.pos.x, column.pos.z);
            let damaged = self.damaged.contains(&column.pos);
            let mut stored = self.codec.stored(column, &self.tables);
            if damaged || look_back {
                let old = table.get(key).map_err(|e| error(e.into()))?;
                if let Some(old) = old.map(|old| old.value().to_vec()) {
                    match self.codec.read_column(&old) {
                        Ok(old) if look_back => {
                            self.codec.keep_inexact(&mut stored, &old, &self.tables);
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
            let value = self.codec.encode_stored(stored)?;
            table
                .insert(key, value.as_slice())
                .map_err(|e| error(e.into()))?;
        }
        Ok(())
    }

    fn put_player(&self, transaction: &WriteTransaction, name: &str, value: &[u8]) -> Result<()> {
        let error = |error: redb::Error| db_error(&self.path, error);
        let mut table = transaction
            .open_table(PLAYERS)
            .map_err(|e| error(e.into()))?;
        let old = table.insert(name, value).map_err(|e| error(e.into()))?;
        if let Some(old) = old
            && let Err(reason) = format::decode_player(old.value(), &self.tables.items)
        {
            tracing::warn!(name, "keeping a player that cannot be read: {reason}");
            let mut aside = transaction
                .open_table(DAMAGED_PLAYERS)
                .map_err(|e| error(e.into()))?;
            if aside.get(name).map_err(|e| error(e.into()))?.is_none() {
                aside
                    .insert(name, old.value())
                    .map_err(|e| error(e.into()))?;
            }
        }
        Ok(())
    }

    fn put_meta(&self, transaction: &WriteTransaction, value: &[u8]) -> Result<()> {
        let error = |error: redb::Error| db_error(&self.path, error);
        let mut table = transaction.open_table(META).map_err(|e| error(e.into()))?;
        table
            .insert(WORLD_KEY, value)
            .map_err(|e| error(e.into()))?;
        Ok(())
    }

    fn put_all(
        &mut self,
        meta: Option<&WorldMeta>,
        players: &[(String, PlayerData)],
        columns: &[Arc<Column>],
    ) -> Result<()> {
        let meta = meta.map(format::encode_meta).transpose()?;
        let mut encoded = Vec::with_capacity(players.len());
        for (name, player) in players {
            // Refusing all that comes with it would keep the whole world from being saved.
            match player_name_fits(name) {
                Ok(()) => encoded.push((
                    name.as_str(),
                    format::encode_player(player, &self.tables.items)?,
                )),
                Err(error) => tracing::warn!("{error}"),
            }
        }
        self.write(|store, transaction| {
            if let Some(meta) = &meta {
                store.put_meta(transaction, meta)?;
            }
            for (name, value) in &encoded {
                store.put_player(transaction, name, value)?;
            }
            if !columns.is_empty() {
                store.put_columns(transaction, columns)?;
            }
            Ok(())
        })?;
        for column in columns {
            self.damaged.remove(&column.pos);
        }
        Ok(())
    }
}

impl WorldStore for RedbStore {
    fn load_meta(&mut self) -> Result<Option<WorldMeta>> {
        let value = self.value(META, WORLD_KEY)?;
        guard(|| value.map(|value| format::decode_meta(&value)).transpose())
    }

    fn save_meta(&mut self, meta: &WorldMeta) -> Result<()> {
        self.put_all(Some(meta), &[], &[])
    }

    fn load_column(&mut self, pos: ColumnPos) -> Result<Option<Column>> {
        let value = self.value(COLUMNS, (pos.x, pos.z)).map_err(unreadable)?;
        let Some(value) = value else {
            return Ok(None);
        };
        let column = guard(|| self.codec.decode_column(pos, &value, &self.tables));
        if column.is_err() {
            self.damaged.insert(pos);
        }
        column.map(Some)
    }

    fn save_columns(&mut self, columns: &[Arc<Column>]) -> Result<()> {
        if columns.is_empty() {
            return Ok(());
        }
        self.put_all(None, &[], columns)
    }

    fn saved_columns(&mut self) -> Result<Vec<ColumnPos>> {
        self.with_database(|store, db| {
            let error = |error: redb::Error| db_error(&store.path, error);
            let transaction = db.begin_read().map_err(|e| error(e.into()))?;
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
        let value = self.value(PLAYERS, name).map_err(unreadable)?;
        let items = &self.tables.items;
        guard(|| {
            value
                .map(|value| format::decode_player(&value, items))
                .transpose()
        })
    }

    fn save_player(&mut self, name: &str, player: &PlayerData) -> Result<()> {
        player_name_fits(name)?;
        let value = format::encode_player(player, &self.tables.items)?;
        self.write(|store, transaction| store.put_player(transaction, name, &value))
    }

    fn save_together(
        &mut self,
        meta: &WorldMeta,
        players: &[(String, PlayerData)],
        columns: &[Arc<Column>],
    ) -> Result<()> {
        self.put_all(Some(meta), players, columns)
    }
}

fn player_name_fits(name: &str) -> Result<()> {
    if name.len() > MAX_PLAYER_NAME_BYTES {
        return Err(Error::Storage(format!(
            "a player's name of {} bytes is too long to save",
            name.len()
        )));
    }
    Ok(())
}

/// Of a column or player, [`Error::CorruptSave`] says that the bytes are there and make no
/// sense, so that they may be replaced. What the database says when it cannot get at them must
/// not read like that.
fn unreadable(error: Error) -> Error {
    match error {
        Error::CorruptSave(message) => Error::Storage(format!("cannot be read now: {message}")),
        other => other,
    }
}

/// Takes the world for this process.
fn lock(dir: &Path) -> Result<File> {
    let path = dir.join(LOCK_NAME);
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|source| io_error(&path, source))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(open_already(dir)),
        // A file system without locks: redb decides what to make of that.
        Err(TryLockError::Error(source)) if source.kind() == io::ErrorKind::Unsupported => Ok(file),
        Err(TryLockError::Error(source)) => Err(io_error(&path, source)),
    }
}

fn open_already(path: &Path) -> Error {
    Error::Storage(format!(
        "{} is open already: is the game running twice?",
        path.display()
    ))
}

pub(crate) fn builder() -> Builder {
    let mut builder = Builder::new();
    builder.set_cache_size(CACHE_BYTES);
    builder
}

/// Makes an empty world beside `path` and then moves it there, so that a crash never leaves half
/// a file that the next start would call damaged.
fn create(path: &Path) -> Result<()> {
    let make = |new: &Path| builder().create(new).map_err(|error| db_error(new, error));
    create_with(path, make)?;
    sync_folder(path);
    Ok(())
}

/// [`create`] with the database that `make` gives, and without asking for the new name to be on
/// the disk.
pub(crate) fn create_with(path: &Path, make: impl FnOnce(&Path) -> Result<Database>) -> Result<()> {
    let new = path.with_extension("redb.new");
    match fs::remove_file(&new) {
        Err(source) if source.kind() != io::ErrorKind::NotFound => {
            return Err(io_error(&new, source));
        }
        _ => {}
    }
    let db = make(&new)?;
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
        .open_table(BIOMES)
        .map_err(|e| error(e.into()))?;
    transaction.open_table(ITEMS).map_err(|e| error(e.into()))?;
    transaction
        .open_table(COLUMNS)
        .map_err(|e| error(e.into()))?;
    transaction
        .open_table(PLAYERS)
        .map_err(|e| error(e.into()))?;
    transaction
        .open_table(DAMAGED)
        .map_err(|e| error(e.into()))?;
    transaction
        .open_table(DAMAGED_PLAYERS)
        .map_err(|e| error(e.into()))?;
    transaction.commit().map_err(|e| error(e.into()))?;
    drop(db);
    fs::rename(&new, path).map_err(|source| io_error(path, source))
}

/// So that the new name is on the disk too. Windows gives no way to ask for that.
fn sync_folder(file: &Path) {
    if cfg!(unix)
        && let Some(folder) = file.parent()
        && let Err(error) = File::open(folder).and_then(|folder| folder.sync_all())
    {
        tracing::warn!("the folder of the new world cannot be synced: {error}");
    }
}

/// Refuses a newer file, and marks an older one as one of this format, before anything that an
/// older game could not read is written into it.
fn check_format(db: &Database, path: &Path) -> Result<()> {
    let error = |error: redb::Error| db_error(path, error);
    let found = {
        let transaction = db.begin_read().map_err(|e| error(e.into()))?;
        let table = transaction.open_table(META).map_err(|e| error(e.into()))?;
        let value = table.get(FORMAT_KEY).map_err(|e| error(e.into()))?;
        let value = value.ok_or_else(|| corrupt("the file is no Outcrop world"))?;
        <[u8; 4]>::try_from(value.value())
            .map(u32::from_le_bytes)
            .map_err(|_| corrupt("the version of the file is no number"))?
    };
    if found == 0 {
        return Err(corrupt("the file has version 0, which never was"));
    }
    if found > FORMAT {
        return Err(Error::SaveTooNew {
            found,
            supported: FORMAT,
        });
    }
    if found < FORMAT {
        let transaction = db.begin_write().map_err(|e| error(e.into()))?;
        {
            let mut table = transaction.open_table(META).map_err(|e| error(e.into()))?;
            table
                .insert(FORMAT_KEY, FORMAT.to_le_bytes().as_slice())
                .map_err(|e| error(e.into()))?;
            // Older worlds lack these: biomes came with format 3, items with format 4.
            transaction
                .open_table(BIOMES)
                .map_err(|e| error(e.into()))?;
            transaction.open_table(ITEMS).map_err(|e| error(e.into()))?;
        }
        transaction.commit().map_err(|e| error(e.into()))?;
    }
    Ok(())
}

/// Reads the table of blocks and adds those that the content has and it has not.
fn load_names(db: &Database, path: &Path, content: &Content) -> Result<Names> {
    let saved = read_names(db, path, BLOCKS)?;
    let (names, added) = Names::new(&saved, &content.blocks)?;
    add_names(db, path, BLOCKS, saved.len(), &added)?;
    Ok(names)
}

/// The same for biomes.
fn load_biome_names(db: &Database, path: &Path, content: &Content) -> Result<BiomeNames> {
    let saved = read_names(db, path, BIOMES)?;
    let (names, added) = BiomeNames::new(&saved, &content.biomes);
    add_names(db, path, BIOMES, saved.len(), &added)?;
    Ok(names)
}

/// The same for items.
fn load_item_names(db: &Database, path: &Path, content: &Content) -> Result<ItemNames> {
    let saved = read_names(db, path, ITEMS)?;
    let (names, added) = ItemNames::new(&saved, &content.items)?;
    add_names(db, path, ITEMS, saved.len(), &added)?;
    Ok(names)
}

/// The names of a table, by number.
fn read_names<K>(db: &Database, path: &Path, table: TableDefinition<K, &str>) -> Result<Vec<String>>
where
    K: redb::Key + for<'a> redb::Value<SelfType<'a>: Into<usize>> + 'static,
{
    let error = |error: redb::Error| db_error(path, error);
    let mut saved = Vec::new();
    let transaction = db.begin_read().map_err(|e| error(e.into()))?;
    let table = transaction.open_table(table).map_err(|e| error(e.into()))?;
    for entry in table.iter().map_err(|e| error(e.into()))? {
        let (number, name) = entry.map_err(|e| error(e.into()))?;
        // In order of their keys, which therefore count up from zero.
        if number.value().into() != saved.len() {
            return Err(corrupt("a table of names has gaps"));
        }
        saved.push(name.value().to_owned());
    }
    Ok(saved)
}

/// Adds names to a table that has `count` already.
fn add_names<K>(
    db: &Database,
    path: &Path,
    table: TableDefinition<K, &str>,
    count: usize,
    added: &[String],
) -> Result<()>
where
    K: redb::Key + for<'a> redb::Value<SelfType<'a>: TryFrom<usize>> + 'static,
{
    if added.is_empty() {
        return Ok(());
    }
    let error = |error: redb::Error| db_error(path, error);
    let transaction = db.begin_write().map_err(|e| error(e.into()))?;
    {
        let mut table = transaction.open_table(table).map_err(|e| error(e.into()))?;
        for (number, name) in (count..).zip(added) {
            // `Names` and `BiomeNames` ask for no more than fit.
            let Ok(number) = K::SelfType::try_from(number) else {
                return Err(Error::Storage(format!("no number is left for {name}")));
            };
            table
                .insert(number, name.as_str())
                .map_err(|e| error(e.into()))?;
        }
    }
    transaction.commit().map_err(|e| error(e.into()))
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

pub(crate) fn db_error(path: &Path, error: impl Into<redb::Error>) -> Error {
    match error.into() {
        redb::Error::Corrupted(message) => corrupt(message),
        redb::Error::UpgradeRequired(version) => {
            corrupt(format!("the database has the old format {version}"))
        }
        redb::Error::TableDoesNotExist(name) => corrupt(format!("the table {name} is missing")),
        mismatch @ redb::Error::TableTypeMismatch(_) => corrupt(mismatch.to_string()),
        redb::Error::DatabaseAlreadyOpen => open_already(path),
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
