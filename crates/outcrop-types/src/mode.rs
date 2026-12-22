use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum GameMode {
    #[default]
    Survival,
    /// Flying, instant breaking, unlimited blocks, no damage.
    Creative,
}
