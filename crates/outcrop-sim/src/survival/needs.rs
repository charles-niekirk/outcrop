//! What a player's body needs: food and breath, and what being without them does. Also being on
//! fire, which wears off.

use bevy_ecs::prelude::*;
use outcrop_content::{Food, Hunger};
use outcrop_protocol::{AIR_TICKS, MAX_AIR, MAX_FOOD, PlayerVitals, Vitals};

use super::damage::{DamageSource, Health};
use super::walk::Effort;

/// Breath comes back this much faster than it goes.
const BREATHE_IN: u16 = 5;
/// Ticks between two hits of drowning, and of burning, and what each takes.
const CHOKE_TICKS: u16 = 20;
const CHOKE_DAMAGE: u8 = 2;
const SEAR_TICKS: u16 = 20;
const SEAR_DAMAGE: u8 = 1;
/// More tiredness than any work of one tick, and the most that is kept of a save.
const MOST_EXHAUSTION: f32 = 40.0;
/// The longest that a saved fire goes on: a minute.
const MOST_BURNING: u16 = 1200;
/// Meals that may arrive at once from a client whose messages were held up.
const MOST_MEALS: f32 = 2.0;
/// How much faster than one in the time it takes meals are allowed, for a client whose clock runs
/// fast.
const MEAL_SLACK: f32 = 1.1;

/// What is around a body, as far as it matters to it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Around {
    /// The most that any block that it touches takes.
    pub touch: u8,
    /// Ticks for which that sets it burning.
    pub burns: u16,
    /// It is in a fluid that puts fire out.
    pub wet: bool,
    /// Its eyes are in a fluid.
    pub under: bool,
}

#[derive(Component)]
pub(crate) struct Needs {
    food: u8,
    saturation: f32,
    exhaustion: f32,
    /// Ticks of breath left.
    air: u16,
    /// Ticks for which they go on burning.
    burning: u16,
    /// Ticks towards the next point healed, starved, drowned and burnt.
    heal: u16,
    starve: u16,
    choke: u16,
    sear: u16,
    /// Meals that they may eat now.
    meals: f32,
    /// What the client was told last.
    pub told: Option<Vitals>,
    /// They may be inside something solid, and are to be moved out of it.
    pub settle: bool,
}

/// What was saved, with whatever cannot be put right.
fn sane(value: f32, most: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, most)
    }
}

impl Needs {
    pub fn new(saved: &PlayerVitals) -> Self {
        let food = saved.food.min(MAX_FOOD);
        Self {
            food,
            saturation: sane(saved.saturation, f32::from(food)),
            exhaustion: sane(saved.exhaustion, MOST_EXHAUSTION),
            air: saved.air.min(AIR_TICKS),
            burning: saved.burning.min(MOST_BURNING),
            heal: 0,
            starve: 0,
            choke: 0,
            sear: 0,
            meals: MOST_MEALS,
            told: None,
            settle: true,
        }
    }

    /// Writes them into what is saved.
    pub fn save(&self, into: &mut PlayerVitals) {
        into.food = self.food;
        into.saturation = self.saturation;
        into.exhaustion = self.exhaustion;
        into.air = self.air;
        into.burning = self.burning;
    }

    pub fn vitals(&self, health: u8) -> Vitals {
        // Up, so that the last of it shows until it is gone.
        let air = (u32::from(self.air) * u32::from(MAX_AIR)).div_ceil(u32::from(AIR_TICKS));
        Vitals {
            health,
            food: self.food,
            air: u8::try_from(air).unwrap_or(MAX_AIR),
            burning: self.burning > 0,
        }
    }

    pub fn put_out(&mut self) {
        self.burning = 0;
    }

    /// Mining a block is work.
    pub fn mined(&mut self, rules: &Hunger) {
        self.tire(rules.mining, rules);
    }

    fn tire(&mut self, work: f32, rules: &Hunger) {
        self.exhaustion = (self.exhaustion + work).min(MOST_EXHAUSTION);
        while rules.point > 0.0 && self.exhaustion >= rules.point {
            self.exhaustion -= rules.point;
            if self.saturation > 0.0 {
                self.saturation = (self.saturation - 1.0).max(0.0);
            } else {
                self.food = self.food.saturating_sub(1);
            }
        }
    }

    /// Time has passed in which they could have been chewing. Counted as soon as the server
    /// sees it (see `mining::Elapsed`), or a meal that was said while it was behind would be
    /// judged as if that time had not been.
    pub fn digest(&mut self, ticks: u64, rules: &Hunger) {
        // Past the most that is kept, more makes no difference.
        let ticks = ticks.min(u64::from(u16::MAX)) as f32;
        let meals = ticks * MEAL_SLACK / f32::from(rules.eat_ticks.max(1));
        self.meals = (self.meals + meals).min(MOST_MEALS);
    }

    /// Eats one `food`, if they may.
    pub fn eat(&mut self, food: Food) {
        self.meals -= 1.0;
        self.food = self.food.saturating_add(food.points).min(MAX_FOOD);
        self.saturation = (self.saturation + food.saturation).min(f32::from(self.food));
    }

    /// Whether they are hungry, and have not just eaten.
    pub fn may_eat(&self) -> bool {
        self.food < MAX_FOOD && self.meals >= 1.0
    }

    /// A tick of a player in survival who is alive. What hurts them goes to `hurt`.
    pub fn live(
        &mut self,
        effort: &Effort,
        around: Around,
        health: &mut Health,
        rules: &Hunger,
        mut hurt: impl FnMut(u8, DamageSource),
    ) {
        // Blocks are few enough for an `f32`.
        let work = effort.sprinted as f32 * rules.sprint
            + effort.swum as f32 * rules.swim
            + effort.jumps as f32 * rules.jump
            + effort.sprint_jumps as f32 * rules.sprint_jump;
        self.tire(work, rules);

        if effort.fallen > 0 {
            let amount = u8::try_from(effort.fallen).unwrap_or(u8::MAX);
            hurt(amount, DamageSource::Fall);
        }
        if around.touch > 0 {
            hurt(around.touch, DamageSource::Touch);
        }

        self.burning = self.burning.max(around.burns);
        if around.wet {
            self.burning = 0;
        }
        if self.burning > 0 {
            self.burning -= 1;
            if due(&mut self.sear, SEAR_TICKS) {
                hurt(SEAR_DAMAGE, DamageSource::Burning);
            }
        } else {
            self.sear = 0;
        }

        if around.under {
            self.air = self.air.saturating_sub(1);
        } else {
            self.air = self.air.saturating_add(BREATHE_IN).min(AIR_TICKS);
        }
        if self.air > 0 {
            self.choke = 0;
        } else if due(&mut self.choke, CHOKE_TICKS) {
            hurt(CHOKE_DAMAGE, DamageSource::Drowning);
        }

        let heals = health.points < health.most && self.food >= rules.heals_from;
        if !heals {
            self.heal = 0;
        } else if due(&mut self.heal, rules.heal_ticks) {
            health.heal(1);
            self.tire(rules.healing, rules);
        }

        if self.food > 0 {
            self.starve = 0;
        } else if due(&mut self.starve, rules.starve_ticks) {
            hurt(1, DamageSource::Starving);
        }
    }
}

/// Counts a tick, and returns whether `every` of them have passed. Never for zero.
fn due(count: &mut u16, every: u16) -> bool {
    if every == 0 {
        return false;
    }
    *count = count.saturating_add(1);
    let due = *count >= every;
    if due {
        *count = 0;
    }
    due
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Hunger {
        Hunger {
            sprint: 0.1,
            swim: 0.01,
            jump: 0.05,
            sprint_jump: 0.2,
            mining: 0.005,
            healing: 6.0,
            point: 4.0,
            heals_from: 18,
            heal_ticks: 80,
            starve_ticks: 80,
            eat_ticks: 32,
        }
    }

    /// A player and the ticks of their life, with what hurt them taken off their health.
    struct Life {
        needs: Needs,
        health: Health,
    }

    impl Life {
        fn new(health: u8, saved: PlayerVitals) -> Self {
            Self {
                needs: Needs::new(&saved),
                health: Health::new(health, 20),
            }
        }

        /// Seconds of the same, and the hits that there were.
        fn pass(
            &mut self,
            seconds: u32,
            effort: Effort,
            around: Around,
        ) -> Vec<(u8, DamageSource)> {
            let mut hits = Vec::new();
            for _ in 0..seconds * 20 {
                self.health.rest();
                let mut now = Vec::new();
                let rules = rules();
                (self.needs).live(&effort, around, &mut self.health, &rules, |amount, by| {
                    now.push((amount, by));
                });
                for (amount, source) in now {
                    let before = self.health.points;
                    if self.health.hurt(amount, source) {
                        hits.push((before - self.health.points, source));
                    }
                }
            }
            hits
        }
    }

    #[test]
    fn standing_still_costs_nothing() {
        let mut life = Life::new(20, PlayerVitals::default());
        let hits = life.pass(600, Effort::default(), Around::default());
        assert!(hits.is_empty());
        assert_eq!(
            life.needs.vitals(20),
            Needs::new(&PlayerVitals::default()).vitals(20)
        );
        assert_eq!(life.needs.saturation, 5.0);
    }

    #[test]
    fn running_uses_up_saturation_and_then_food() {
        let mut life = Life::new(20, PlayerVitals::default());
        // 0.28 blocks a tick, as a sprint goes: 5.6 a second, or 0.14 points of food.
        let running = Effort {
            sprinted: 0.28,
            ..Effort::default()
        };
        life.pass(60, running, Around::default());
        // 336 blocks: 33.6 of work, which is 8 points: 5 of saturation and 3 of food.
        assert_eq!((life.needs.food, life.needs.saturation), (17, 0.0));
        life.pass(600, running, Around::default());
        assert_eq!(life.needs.food, 0);
    }

    #[test]
    fn a_full_stomach_heals_and_pays_for_it() {
        let mut life = Life::new(10, PlayerVitals::default());
        life.pass(16, Effort::default(), Around::default());
        // Four points, a point each four seconds: 24 of work, so 6 points of food.
        assert_eq!(life.health.points, 14);
        assert_eq!((life.needs.food, life.needs.saturation), (19, 0.0));
        // Below 18 it stops: two points of health and three of food later.
        life.pass(600, Effort::default(), Around::default());
        assert_eq!(life.needs.food, 16);
        assert_eq!(life.health.points, 16);
    }

    #[test]
    fn hunger_starves_down_to_one_point_and_no_further() {
        let hungry = PlayerVitals {
            food: 0,
            saturation: 0.0,
            ..PlayerVitals::default()
        };
        let mut life = Life::new(20, hungry);
        let hits = life.pass(40, Effort::default(), Around::default());
        assert_eq!(hits, vec![(1, DamageSource::Starving); 10]);
        life.pass(600, Effort::default(), Around::default());
        assert_eq!(life.health.points, 1);
    }

    /// Without food nothing heals, so that only the harm shows.
    fn hungry() -> PlayerVitals {
        PlayerVitals {
            food: 10,
            saturation: 0.0,
            ..PlayerVitals::default()
        }
    }

    #[test]
    fn what_hurts_takes_its_damage_twice_a_second() {
        // Cactus, and lava, which also burns.
        for (around, hits, amount) in [
            (
                Around {
                    touch: 1,
                    ..Around::default()
                },
                10,
                1,
            ),
            (
                Around {
                    touch: 4,
                    burns: 300,
                    ..Around::default()
                },
                10,
                4,
            ),
        ] {
            let mut life = Life::new(20, hungry());
            life.health = Health::new(200, 200);
            let found = life.pass(5, Effort::default(), around);
            let touched = found.iter().filter(|(_, by)| *by == DamageSource::Touch);
            assert_eq!(touched.clone().count(), hits, "{found:?}");
            assert!(
                touched.clone().all(|&(took, _)| took == amount),
                "{found:?}"
            );
        }
    }

    #[test]
    fn fire_burns_on_until_water_puts_it_out() {
        let mut life = Life::new(20, hungry());
        let lit = Around {
            burns: 100,
            ..Around::default()
        };
        life.pass(1, Effort::default(), lit);
        let hits = life.pass(20, Effort::default(), Around::default());
        // 100 ticks on from the last tick in the fire, one point a second, the first of which
        // was in the fire.
        assert_eq!(hits, vec![(1, DamageSource::Burning); 4]);
        assert!(!life.needs.vitals(1).burning);

        let mut life = Life::new(20, hungry());
        life.pass(1, Effort::default(), lit);
        let water = Around {
            wet: true,
            under: false,
            ..Around::default()
        };
        assert!(life.pass(20, Effort::default(), water).is_empty());
    }

    #[test]
    fn breath_lasts_fifteen_seconds_and_comes_back_in_three() {
        let mut life = Life::new(20, hungry());
        let under = Around {
            wet: true,
            under: true,
            ..Around::default()
        };
        assert!(life.pass(15, Effort::default(), under).is_empty());
        assert_eq!(life.needs.vitals(20).air, 0);
        let hits = life.pass(5, Effort::default(), under);
        assert_eq!(hits, vec![(2, DamageSource::Drowning); 5]);
        life.pass(3, Effort::default(), Around::default());
        assert_eq!(life.needs.vitals(20).air, MAX_AIR);
    }

    #[test]
    fn a_fall_takes_what_it_says_and_no_more_than_there_is() {
        let mut life = Life::new(20, hungry());
        let fall = Effort {
            fallen: 7,
            ..Effort::default()
        };
        let mut hits = Vec::new();
        (life.needs).live(
            &fall,
            Around::default(),
            &mut life.health,
            &rules(),
            |n, by| {
                hits.push((n, by));
            },
        );
        assert_eq!(hits, [(7, DamageSource::Fall)]);
    }

    #[test]
    fn eating_fills_up_to_the_most_and_not_faster_than_it_takes() {
        let mut needs = Needs::new(&hungry());
        let berries = Food {
            points: 2,
            saturation: 1.2,
        };
        needs.eat(berries);
        needs.eat(berries);
        assert_eq!((needs.food, needs.saturation), (14, 2.4));
        // The reserve of meals is gone.
        assert!(!needs.may_eat());
        for tick in 1..=32 {
            needs.digest(1, &rules());
            assert_eq!(needs.may_eat(), tick >= 30, "after {tick} ticks");
        }
        needs.eat(Food {
            points: 20,
            saturation: 30.0,
        });
        assert_eq!((needs.food, needs.saturation), (MAX_FOOD, 20.0));
        assert!(!needs.may_eat());
    }

    #[test]
    fn what_a_damaged_save_says_is_put_right() {
        let needs = Needs::new(&PlayerVitals {
            food: 200,
            saturation: f32::NAN,
            exhaustion: f32::INFINITY,
            air: u16::MAX,
            ..PlayerVitals::default()
        });
        assert_eq!((needs.food, needs.saturation), (MAX_FOOD, 0.0));
        assert_eq!((needs.exhaustion, needs.air), (MOST_EXHAUSTION, AIR_TICKS));
    }
}
