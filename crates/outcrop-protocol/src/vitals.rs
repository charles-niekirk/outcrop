//! What keeps a player alive: what the client is told of it, and what is saved.

use serde::{Deserialize, Serialize};

/// Health of a player who is unhurt. Two make one mark of the bar.
pub const MAX_HEALTH: u8 = 20;
/// Food of a player who is full.
pub const MAX_FOOD: u8 = 20;
/// What [`Vitals::air`] is with lungs full.
pub const MAX_AIR: u8 = 20;
/// How long a player lasts under water, in ticks.
pub const AIR_TICKS: u16 = 300;

/// What a player's client is told of their body. Sent when it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vitals {
    /// Zero is dead: the client shows that, and asks with
    /// [`ClientMsg::Respawn`](crate::ClientMsg::Respawn) to come back.
    pub health: u8,
    pub food: u8,
    /// Out of [`MAX_AIR`].
    pub air: u8,
    pub burning: bool,
}

/// A player's body as it is saved. The default is that of a player who is new, or was saved
/// before there was any of this.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayerVitals {
    /// Zero for one who left while dead. They begin again when they come back.
    pub health: u8,
    pub food: u8,
    /// What is used up before food is. Never shown.
    pub saturation: f32,
    /// Work done that has yet to cost food.
    pub exhaustion: f32,
    /// Ticks of breath left, up to [`AIR_TICKS`].
    pub air: u16,
    /// Ticks for which they go on burning.
    pub burning: u16,
    /// Blocks that they had fallen, if they left in the air.
    pub fallen: f32,
}

impl Default for PlayerVitals {
    fn default() -> Self {
        Self {
            health: MAX_HEALTH,
            food: MAX_FOOD,
            saturation: 5.0,
            exhaustion: 0.0,
            air: AIR_TICKS,
            burning: 0,
            fallen: 0.0,
        }
    }
}
