//! The world's metadata, and the I/O thread that alone touches the [`WorldStore`].

use std::thread::JoinHandle;

use bevy_ecs::prelude::*;
use crossbeam_channel::{Sender, bounded, unbounded};
use outcrop_protocol::{WorldMeta, WorldStore};
use outcrop_types::{Error, Result};

/// World-wide facts. Written to the store when the server stops.
#[derive(Resource)]
pub(crate) struct WorldInfo(pub WorldMeta);

enum Request {
    SaveMeta(WorldMeta),
}

/// The I/O thread, if the world is kept anywhere. Dropping this also waits until everything is
/// written and the store is closed, so that the world can be opened again at once.
pub(crate) struct Storage {
    thread: Option<(Sender<Request>, JoinHandle<Result<()>>)>,
}

impl Storage {
    /// Starts the thread and waits until it has read the metadata: `None` for a new world.
    pub fn open(store: Option<Box<dyn WorldStore>>) -> Result<(Self, Option<WorldMeta>)> {
        let Some(mut store) = store else {
            return Ok((Self { thread: None }, None));
        };
        let (sender, requests) = unbounded();
        let (loaded, meta) = bounded(1);
        let thread = std::thread::Builder::new()
            .name("server-io".into())
            .spawn(move || {
                let meta = store.load_meta();
                let failed = meta.is_err();
                // The receiver waits for exactly this.
                let _ = loaded.send(meta);
                if failed {
                    return Ok(());
                }
                // Goes on after an error, since later requests may still work, and reports the
                // first one at the end.
                let mut result = Ok(());
                for request in requests {
                    let done = match request {
                        Request::SaveMeta(meta) => store.save_meta(&meta),
                    };
                    if let Err(error) = done {
                        tracing::error!("saving failed: {error}");
                        result = result.and(Err(error));
                    }
                }
                result
            })
            .map_err(|source| Error::Io {
                path: "the I/O thread".into(),
                source,
            })?;
        // Before looking at the result: an error also has to wait until the store is closed.
        let storage = Self {
            thread: Some((sender, thread)),
        };
        let meta = meta.recv().unwrap_or_else(|_| Err(panicked()))?;
        Ok((storage, meta))
    }

    pub fn save_meta(&self, meta: &WorldMeta) {
        if let Some((sender, _)) = &self.thread {
            // Fails only if the thread panicked, which `close` reports.
            let _ = sender.send(Request::SaveMeta(meta.clone()));
        }
    }

    /// Waits until everything is written. Returns the first error of the whole session.
    pub fn close(mut self) -> Result<()> {
        self.join()
    }

    fn join(&mut self) -> Result<()> {
        let Some((sender, thread)) = self.thread.take() else {
            return Ok(());
        };
        drop(sender);
        thread.join().unwrap_or_else(|_| Err(panicked()))
    }
}

impl Drop for Storage {
    fn drop(&mut self) {
        if let Err(error) = self.join() {
            tracing::error!("the world was not closed properly: {error}");
        }
    }
}

fn panicked() -> Error {
    Error::Storage("the I/O thread panicked".into())
}
