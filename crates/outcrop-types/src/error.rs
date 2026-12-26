use std::path::PathBuf;

/// Errors that cross a crate boundary. Crates may keep richer internal errors and convert here.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A content pack is wrong. The message names the file and the offending entry.
    #[error("content error in {file}: {message}")]
    Content { file: String, message: String },
    #[error("saved data is damaged: {0}")]
    CorruptSave(String),
    #[error("world format {found} is newer than the supported format {supported}")]
    SaveTooNew { found: u32, supported: u32 },
    #[error("storage error: {0}")]
    Storage(String),
    #[error("graphics error: {0}")]
    Graphics(String),
    #[error("audio error: {0}")]
    Audio(String),
    #[error("could not decode a message: {0}")]
    Decode(String),
    /// The other side of a transport is gone.
    #[error("disconnected")]
    Disconnected,
    /// The other side of a transport does not read fast enough. The message was not sent.
    #[error("too many unread messages")]
    Full,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
