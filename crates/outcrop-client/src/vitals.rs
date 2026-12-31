//! The player's body, as the server tells it, and the one thing that the client counts itself:
//! how long something has been held to the mouth.

use outcrop_content::Content;
use outcrop_protocol::{MAX_FOOD, Vitals};
use outcrop_types::{ItemId, ItemStack, TICK_SECONDS};

/// What a client follows of its player's body.
#[derive(Debug, Default)]
pub(crate) struct Body {
    told: Option<Vitals>,
    /// What is being eaten, and for how many seconds by now.
    meal: Option<(ItemId, f64)>,
    /// Of the time that eating it takes, the share that is done.
    share: f32,
}

impl Body {
    pub fn hear(&mut self, vitals: Vitals) {
        self.told = Some(vitals);
    }

    /// `None` until the server has said.
    pub fn vitals(&self) -> Option<Vitals> {
        self.told
    }

    pub fn is_dead(&self) -> bool {
        self.told.is_some_and(|vitals| vitals.health == 0)
    }

    /// How far a meal is, from 0 to 1.
    pub fn eating(&self) -> Option<f32> {
        self.meal.map(|_| self.share)
    }

    /// Lets `dt` seconds pass, in which the player `tries` to eat what they `hold`. Returns true
    /// when one of it is eaten, which the server has yet to hear.
    pub fn chew(
        &mut self,
        tries: bool,
        dt: f64,
        hold: Option<ItemStack>,
        content: &Content,
    ) -> bool {
        let hungry = self
            .told
            .is_some_and(|vitals| vitals.health > 0 && vitals.food < MAX_FOOD);
        let food = (hold.filter(|_| tries && hungry))
            .map(|stack| stack.item)
            .filter(|&item| content.food.get(item).is_some());
        let Some(food) = food else {
            self.meal = None;
            return false;
        };
        let so_far = match self.meal {
            Some((item, seconds)) if item == food => seconds,
            _ => 0.0,
        };
        let takes = f64::from(content.food.hunger().eat_ticks) * TICK_SECONDS;
        let seconds = so_far + dt.clamp(0.0, TICK_SECONDS * 4.0);
        // Frames do not quite add up.
        let done = seconds > takes - 1.0e-6;
        self.meal = (!done).then_some((food, seconds));
        self.share = (seconds / takes) as f32;
        done
    }
}
