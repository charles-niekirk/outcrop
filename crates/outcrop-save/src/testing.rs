//! A disk that fails, or stops, when a test says so.
//!
//! It is the real store on the real file, with [`Faults`] between redb and the disk, so that a
//! test meets what redb does with an error and not what a stand-in store would.

use std::fmt;
use std::fs::File;
use std::io;
use std::ops::Bound;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use outcrop_content::Content;
use outcrop_types::{Error, Result};
use redb::backends::FileBackend;
use redb::{BackendError, StorageBackend};

use crate::store::{RedbStore, builder, db_error};

/// What goes wrong with the disk. Clones share one disk.
#[derive(Clone, Default)]
pub struct Faults(Arc<State>);

#[derive(Default)]
struct State {
    reads: AtomicBool,
    writes: AtomicBool,
    once: AtomicBool,
    at: Mutex<Option<Pause>>,
}

struct Pause {
    /// Writes and syncs still to go.
    left: u64,
    then: Box<dyn FnOnce() + Send>,
}

impl Faults {
    /// From now on every write fails, or none does.
    pub fn fail_writes(&self, fail: bool) {
        self.0.writes.store(fail, Ordering::SeqCst);
    }

    /// From now on every read from the disk fails, or none does. What redb has in memory can
    /// still be read.
    pub fn fail_reads(&self, fail: bool) {
        self.0.reads.store(fail, Ordering::SeqCst);
    }

    /// The next write fails, and those after it do not.
    pub fn fail_one_write(&self) {
        self.0.once.store(true, Ordering::SeqCst);
    }

    /// Calls `then` in the `count`-th write or sync from now, before it happens.
    pub fn at_write(&self, count: u64, then: impl FnOnce() + Send + 'static) {
        let pause = Pause {
            left: count.max(1),
            then: Box::new(then),
        };
        *self.0.at.lock().unwrap_or_else(PoisonError::into_inner) = Some(pause);
    }

    fn read(&self) -> core::result::Result<(), BackendError> {
        match self.0.reads.load(Ordering::SeqCst) {
            true => Err(failure("read")),
            false => Ok(()),
        }
    }

    fn write(&self) -> core::result::Result<(), BackendError> {
        let mut at = self.0.at.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pause) = at.as_mut() {
            pause.left -= 1;
        }
        if let Some(pause) = at.take_if(|pause| pause.left == 0) {
            drop(at);
            (pause.then)();
        }
        let once = self.0.once.swap(false, Ordering::SeqCst);
        match once || self.0.writes.load(Ordering::SeqCst) {
            true => Err(failure("write")),
            false => Ok(()),
        }
    }
}

fn failure(what: &str) -> BackendError {
    BackendError::Io(io::Error::other(format!("a test made this {what} fail")))
}

/// Like [`RedbStore::open`], for a world that already exists, on a disk with these faults.
///
/// # Errors
/// As [`RedbStore::open`].
pub fn open(dir: &Path, content: &Content, faults: &Faults) -> Result<RedbStore> {
    // Made the usual way if it is not there yet.
    drop(RedbStore::open(dir, content)?);
    let faults = faults.clone();
    let open = move |path: &Path| {
        let file = File::options().read(true).write(true).open(path);
        let file = file.map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })?;
        let backend = Faulty {
            file: FileBackend::new(file),
            faults: faults.clone(),
        };
        let opened = builder()
            .set_check_integrity_on_open(true)
            .create_with_backend(backend);
        opened.map_err(|error| db_error(path, error))
    };
    RedbStore::open_through(dir, content, Box::new(open))
}

struct Faulty {
    file: FileBackend,
    faults: Faults,
}

impl fmt::Debug for Faulty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.file.fmt(f)
    }
}

type Done<T> = core::result::Result<T, BackendError>;

/// Every method is passed on, the locks included: redb takes the file with them.
impl StorageBackend for Faulty {
    fn len(&self) -> Done<u64> {
        self.file.len()
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Done<()> {
        self.faults.read()?;
        self.file.read(offset, out)
    }

    fn set_len(&self, len: u64) -> Done<()> {
        self.faults.write()?;
        self.file.set_len(len)
    }

    fn sync_data(&self) -> Done<()> {
        self.faults.write()?;
        self.file.sync_data()
    }

    fn write(&self, offset: u64, data: &[u8]) -> Done<()> {
        self.faults.write()?;
        self.file.write(offset, data)
    }

    fn close(&self) -> Done<()> {
        self.file.close()
    }

    fn try_lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Done<bool> {
        self.file.try_lock_range(start, end)
    }

    fn try_lock_shared_range(&self, start: Bound<u64>, end: Bound<u64>) -> Done<bool> {
        self.file.try_lock_shared_range(start, end)
    }

    fn lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Done<()> {
        self.file.lock_range(start, end)
    }

    fn lock_shared_range(&self, start: Bound<u64>, end: Bound<u64>) -> Done<()> {
        self.file.lock_shared_range(start, end)
    }

    fn unlock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Done<()> {
        self.file.unlock_range(start, end)
    }

    fn query_lock_range(&self, start: Bound<u64>, end: Bound<u64>) -> Done<bool> {
        self.file.query_lock_range(start, end)
    }
}
