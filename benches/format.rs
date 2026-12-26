// What a benchmark run writes, in RON. The game writes it and `cargo xtask bench` reads it, so
// both include this one file.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Raise it when an older file would be read wrongly.
pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub format: u32,
    pub bench: String,
    /// The machine, and what the numbers mean.
    pub info: BTreeMap<String, String>,
    /// Measurements, which differ from run to run. Budgets are judged by these.
    pub values: BTreeMap<String, f64>,
    /// Counts, which are the same in every run on the same machine.
    pub counters: BTreeMap<String, u64>,
    /// Lines to read, such as what the longest frames did.
    pub notes: Vec<String>,
}
