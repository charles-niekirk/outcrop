//! What can be eaten, and what going hungry costs.

use outcrop_types::{ItemId, Result};
use serde::Deserialize;

use crate::item::ItemRegistry;
use crate::load::{Definition, Source, Sources, content_error};

/// The most food points that one thing gives, and that a player holds.
const MAX_POINTS: u8 = 20;
/// Far more than any amount of work that a rule names.
const MOST_WORK: f32 = 1000.0;

/// What eating one of an item gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Food {
    pub points: u8,
    /// Used up before the points are, and never more than them.
    pub saturation: f32,
}

/// The numbers of hunger. Work makes a body tired, and every [`point`](Self::point) of that
/// costs a point of saturation, or of food once there is none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hunger {
    /// Per block along the ground.
    pub sprint: f32,
    pub swim: f32,
    /// Per jump.
    pub jump: f32,
    pub sprint_jump: f32,
    /// Per block that is mined.
    pub mining: f32,
    /// Per point of health that comes back.
    pub healing: f32,
    /// The work that costs one point.
    pub point: f32,
    /// Health comes back with at least this much food.
    pub heals_from: u8,
    /// Ticks between two points of health. Zero: none come back.
    pub heal_ticks: u16,
    /// Ticks between two points of harm with no food left. Zero: nobody starves.
    pub starve_ticks: u16,
    /// Ticks that eating one thing takes.
    pub eat_ticks: u16,
}

/// Of packs that have no rules: nobody goes hungry.
impl Default for Hunger {
    fn default() -> Self {
        Self {
            sprint: 0.0,
            swim: 0.0,
            jump: 0.0,
            sprint_jump: 0.0,
            mining: 0.0,
            healing: 0.0,
            point: 4.0,
            heals_from: MAX_POINTS,
            heal_ticks: 0,
            starve_ticks: 0,
            eat_ticks: 32,
        }
    }
}

/// An entry of `data/food`. What is eaten is named like the item; the rules may have any name,
/// and there is at most one of them.
#[derive(Debug, Deserialize)]
pub(crate) enum FoodDef {
    Food {
        points: u8,
        saturation: f32,
    },
    Hunger {
        sprint: f32,
        swim: f32,
        jump: f32,
        sprint_jump: f32,
        mining: f32,
        healing: f32,
        point: f32,
        heals_from: u8,
        heal_ticks: u16,
        starve_ticks: u16,
        eat_ticks: u16,
    },
}

/// Whether a number can be an amount of work or of food.
fn is_amount(value: f32) -> bool {
    (0.0..=MOST_WORK).contains(&value)
}

impl Definition for FoodDef {
    fn check(&self) -> std::result::Result<(), String> {
        match *self {
            Self::Food { points, saturation } => {
                if !(1..=MAX_POINTS).contains(&points) {
                    return Err(format!("points: from 1 to {MAX_POINTS}"));
                }
                if !is_amount(saturation) {
                    return Err("saturation: a number from 0".into());
                }
            }
            Self::Hunger {
                sprint,
                swim,
                jump,
                sprint_jump,
                mining,
                healing,
                point,
                eat_ticks,
                ..
            } => {
                let amounts = [sprint, swim, jump, sprint_jump, mining, healing];
                if !amounts.into_iter().all(is_amount) {
                    return Err("work: numbers from 0".into());
                }
                // Or no amount of work would ever be used up.
                if !(is_amount(point) && point >= 0.1) {
                    return Err("point: at least 0.1".into());
                }
                if eat_ticks == 0 {
                    return Err("eat_ticks: eating takes time".into());
                }
            }
        }
        Ok(())
    }
}

/// What the items are as food.
#[derive(Debug)]
pub struct FoodRegistry {
    /// By item.
    foods: Vec<Option<Food>>,
    hunger: Hunger,
}

impl FoodRegistry {
    pub(crate) fn build(sources: Sources<FoodDef>, items: &ItemRegistry) -> Result<Self> {
        let mut foods = vec![None; items.len()];
        let mut hunger = None;
        for (name, Source { def, file }) in sources {
            let fail = |message: &str| content_error(&file, format!("food `{name}`: {message}"));
            match def {
                FoodDef::Food { points, saturation } => {
                    let item = items
                        .id(&name)
                        .ok_or_else(|| fail("there is no such item"))?;
                    if let Some(food) = foods.get_mut(item.index()) {
                        *food = Some(Food { points, saturation });
                    }
                }
                FoodDef::Hunger {
                    sprint,
                    swim,
                    jump,
                    sprint_jump,
                    mining,
                    healing,
                    point,
                    heals_from,
                    heal_ticks,
                    starve_ticks,
                    eat_ticks,
                } => {
                    let rules = Hunger {
                        sprint,
                        swim,
                        jump,
                        sprint_jump,
                        mining,
                        healing,
                        point,
                        heals_from,
                        heal_ticks,
                        starve_ticks,
                        eat_ticks,
                    };
                    if hunger.replace(rules).is_some() {
                        return Err(fail("there are rules already"));
                    }
                }
            }
        }
        Ok(Self {
            foods,
            hunger: hunger.unwrap_or_default(),
        })
    }

    /// `None` for what cannot be eaten.
    pub fn get(&self, item: ItemId) -> Option<Food> {
        *self.foods.get(item.index())?
    }

    pub fn hunger(&self) -> &Hunger {
        &self.hunger
    }
}
