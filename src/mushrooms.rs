//! Everything the bot may pay with mushrooms. All of it is off at first, has a
//! number per day, and shares a budget and a floor. These values belong to one
//! character. They are in no preset and are never copied. Mounts are the one
//! exception: the chosen mount is an ordinary setting, only the floor counts.
use crate::{bot::wheel, today::Today};
use anyhow::{ensure, Result};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use sf_api::{
    command::{BlacksmithAction, Command, TimeSkip},
    gamestate::character::Mount,
};
use std::collections::BTreeMap;

/// How often a day, 0 is off.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mushrooms {
    /// All of it together, in mushrooms. 0 means the bot spends none at all.
    pub per_day: u32,
    /// Never go below this.
    pub keep: u32,
    /// For daily and event tasks that go only with mushrooms. A budget of its own.
    pub task_mushrooms: u32,
    pub beer: u32,
    pub quest_skips: u32,
    pub expedition_skips: u32,
    pub arena_skips: u32,
    /// The tower shares its timer with the dungeons.
    pub dungeon_skips: u32,
    pub pet_skips: u32,
    pub hydra_skips: u32,
    pub hellevator_fights: u32,
    pub wheel_spins: u32,
    pub shop_refreshes: u32,
    pub gem_extracts: u32,
    /// Potions of eternal life from the magic shop.
    pub life_potions: u32,
    pub fortress_finishes: u32,
    pub gem_mine_finishes: u32,
    pub underworld_finishes: u32,
    /// Most mushrooms to finish one building or the gem search.
    pub finish_max: u32,
}

impl Default for Mushrooms {
    fn default() -> Self {
        Self {
            per_day: 0,
            keep: 50,
            task_mushrooms: 0,
            beer: 0,
            quest_skips: 0,
            expedition_skips: 0,
            arena_skips: 0,
            dungeon_skips: 0,
            pet_skips: 0,
            hydra_skips: 0,
            hellevator_fights: 0,
            wheel_spins: 0,
            shop_refreshes: 0,
            gem_extracts: 0,
            life_potions: 0,
            fortress_finishes: 0,
            gem_mine_finishes: 0,
            underworld_finishes: 0,
            finish_max: 3,
        }
    }
}

impl Mushrooms {
    pub fn check(&self) -> Result<()> {
        ensure!(
            self.per_day <= 1000,
            "the mushroom budget must be 0-1000 a day"
        );
        let times = [
            self.task_mushrooms,
            self.beer,
            self.quest_skips,
            self.expedition_skips,
            self.arena_skips,
            self.dungeon_skips,
            self.pet_skips,
            self.hydra_skips,
            self.hellevator_fights,
            self.wheel_spins,
            self.shop_refreshes,
            self.gem_extracts,
            self.life_potions,
            self.fortress_finishes,
            self.gem_mine_finishes,
            self.underworld_finishes,
        ];
        ensure!(
            times.iter().all(|n| *n <= 100),
            "mushroom actions must be 0-100 a day"
        );
        // Official FAQ: a wheel turns 20 times a day.
        ensure!(self.wheel_spins <= 20, "paid wheel spins must be 0-20");
        ensure!(
            (1..=100).contains(&self.finish_max),
            "finishing a building may cost 1-100 mushrooms"
        );
        Ok(())
    }

    /// These values with some replaced. Unknown names are an error.
    pub fn with(&self, changes: &serde_json::Map<String, serde_json::Value>) -> Result<Self> {
        let mut all = serde_json::to_value(self)?;
        for (key, value) in changes {
            all[key] = value.clone();
        }
        let new: Self = serde_json::from_value(all)?;
        new.check()?;
        Ok(new)
    }

    fn times(&self, what: Spend) -> u32 {
        match what {
            Spend::Beer => self.beer,
            Spend::Quest => self.quest_skips,
            Spend::Expedition => self.expedition_skips,
            Spend::Arena => self.arena_skips,
            Spend::Dungeon => self.dungeon_skips,
            Spend::Pet => self.pet_skips,
            Spend::Hydra => self.hydra_skips,
            Spend::Hellevator => self.hellevator_fights,
            Spend::Wheel => self.wheel_spins,
            Spend::Shop => self.shop_refreshes,
            Spend::GemExtract => self.gem_extracts,
            Spend::LifePotion => self.life_potions,
            Spend::Fortress => self.fortress_finishes,
            Spend::GemMine => self.gem_mine_finishes,
            Spend::Underworld => self.underworld_finishes,
            // See `Purse::may_task`.
            Spend::Task => 0,
            // See `Purse::covers`.
            Spend::Tiger | Spend::Dragon => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spend {
    Beer,
    Quest,
    Expedition,
    Arena,
    Dungeon,
    Pet,
    Hydra,
    Hellevator,
    Wheel,
    Shop,
    GemExtract,
    LifePotion,
    Fortress,
    GemMine,
    Underworld,
    Tiger,
    Dragon,
    /// Any of these for a task, see `Purse::may_task`.
    Task,
}

/// The dearest one. Offers for 15 mushrooms and gold exist too.
const LIFE_POTION_MAX: u32 = 25;

/// Reads "type/model/silver/mushrooms" of an offer. Potions have type 12, the
/// one of eternal life has model 16. Nothing else is bought for mushrooms.
fn life_potion_price(ident: &str) -> Option<u32> {
    let (silver, mushrooms) = ident.strip_prefix("12/16/")?.split_once('/')?;
    silver.parse::<u32>().ok()?;
    let cost = mushrooms.parse().ok()?;
    (1..=LIFE_POTION_MAX).contains(&cost).then_some(cost)
}

/// What a command costs. `None` if it is free. Commands whose price is not
/// known are not here, so the allow list refuses them.
pub fn price(cmd: &Command) -> Option<(Spend, u32)> {
    use Command as C;
    Some(match cmd {
        C::BuyBeer => (Spend::Beer, 1),
        C::FinishQuest {
            skip: Some(TimeSkip::Mushroom),
        } => (Spend::Quest, 1),
        C::ExpeditionSkipWait {
            typ: TimeSkip::Mushroom,
        } => (Spend::Expedition, 1),
        C::Fight {
            use_mushroom: true, ..
        } => (Spend::Arena, 1),
        C::FightDungeon {
            use_mushroom: true, ..
        }
        | C::FightTower { use_mush: true, .. } => (Spend::Dungeon, 1),
        C::FightPetDungeon { use_mush: true, .. } => (Spend::Pet, 1),
        C::GuildPetBattle { use_mushroom: true } => (Spend::Hydra, 1),
        C::HellevatorFight { use_mushroom: true } => (Spend::Hellevator, 1),
        C::Custom { .. } if *cmd == wheel::paid_spin() => (Spend::Wheel, 1),
        C::RefreshShop { .. } => (Spend::Shop, 1),
        C::Blacksmith {
            action: BlacksmithAction::GemExtractWithMushrooms,
            ..
        } => (Spend::GemExtract, 10),
        C::BuyShop { item_ident, .. } => (
            Spend::LifePotion,
            life_potion_price(&item_ident.to_string())?,
        ),
        C::FortressBuildFinish { mushrooms, .. } if *mushrooms > 0 => (Spend::Fortress, *mushrooms),
        C::FortressGemStoneSearchFinish { mushrooms } if *mushrooms > 0 => {
            (Spend::GemMine, *mushrooms)
        }
        C::UnderworldUpgradeFinish { mushrooms, .. } if *mushrooms > 0 => {
            (Spend::Underworld, *mushrooms)
        }
        C::BuyMount {
            mount: m @ Mount::Tiger,
        } => (Spend::Tiger, u32::from(m.cost().mushrooms)),
        C::BuyMount {
            mount: m @ Mount::Dragon,
        } => (Spend::Dragon, u32::from(m.cost().mushrooms)),
        _ => return None,
    })
}

/// One mushroom per ten minutes that are left (sf-api, gem mine).
pub fn finish_price(end: DateTime<Local>, now: DateTime<Local>) -> u32 {
    let secs = (end - now).num_seconds().max(0);
    u32::try_from((secs + 599) / 600).unwrap_or(u32::MAX)
}

/// What mounts and tasks cost today. They do not use up the budget of everything else.
fn apart(today: &Today) -> u32 {
    let paid = |what: &str| today.paid.get(what).copied().unwrap_or(0);
    let cost = |m: Mount| u32::from(m.cost().mushrooms);
    paid("Tiger") * cost(Mount::Tiger) + paid("Dragon") * cost(Mount::Dragon) + paid("Task")
}

/// What is left to spend right now. Empty unless the user allowed something.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Purse {
    rules: Mushrooms,
    have: u32,
    spent: u32,
    /// Left for tasks.
    tasks: u32,
    paid: BTreeMap<String, u32>,
}
impl Purse {
    pub fn new(rules: &Mushrooms, today: &Today, have: u32) -> Self {
        Self {
            rules: rules.clone(),
            have,
            spent: today.mushrooms_spent.saturating_sub(apart(today)),
            tasks: match today.mushrooms_spent {
                // Nobody knows what was spent.
                u32::MAX => 0,
                _ => {
                    let paid = today.paid.get("Task").copied().unwrap_or(0);
                    rules.task_mushrooms.saturating_sub(paid)
                }
            },
            paid: today.paid.clone(),
        }
    }
    /// Enough for a mount. It has no budget, but the floor stays.
    pub fn covers(&self, cost: u32) -> bool {
        self.have >= cost.saturating_add(self.rules.keep)
    }
    /// What lies above the floor.
    pub fn free(&self) -> u32 {
        self.have.saturating_sub(self.rules.keep)
    }
    pub fn used(&self, what: Spend) -> u32 {
        self.paid.get(&format!("{what:?}")).copied().unwrap_or(0)
    }
    pub fn may(&self, what: Spend, cost: u32) -> bool {
        cost > 0
            && self.used(what) < self.rules.times(what)
            && self.spent.saturating_add(cost) <= self.rules.per_day
            && self.have >= cost.saturating_add(self.rules.keep)
    }
    /// One mushroom for a task that goes only that way.
    pub fn may_task(&self) -> bool {
        self.tasks > 0 && self.covers(1)
    }
    /// The price to finish a building or the gem search now, if that is wanted.
    pub fn finish(&self, what: Spend, end: DateTime<Local>, now: DateTime<Local>) -> Option<u32> {
        let cost = finish_price(end, now);
        (cost <= self.rules.finish_max && self.may(what, cost)).then_some(cost)
    }
    /// Skipping a timer that is nearly over would be a waste.
    pub fn skip(&self, what: Spend, end: DateTime<Local>, now: DateTime<Local>) -> bool {
        (end - now).num_seconds() > 60 && self.may(what, 1)
    }
    pub fn allows(&self, cmd: &Command) -> bool {
        let task = |what, cost| {
            let fits = matches!(
                what,
                Spend::Beer | Spend::Shop | Spend::Wheel | Spend::Quest
            );
            fits && cost == 1 && self.may_task()
        };
        price(cmd).is_some_and(|(what, cost)| self.may(what, cost) || task(what, cost))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    pub fn rules() -> Mushrooms {
        Mushrooms {
            per_day: 5,
            keep: 20,
            beer: 10,
            arena_skips: 2,
            ..Mushrooms::default()
        }
    }

    #[test]
    fn nothing_is_spent_unless_all_three_limits_allow_it() {
        let today = Today::default();
        let off = Purse::new(&Mushrooms::default(), &today, 1000);
        assert!(!off.may(Spend::Beer, 1));
        assert!(!Purse::default().may(Spend::Beer, 1));
        // A number alone is not enough, it needs a budget.
        let no_budget = Mushrooms {
            per_day: 0,
            ..rules()
        };
        assert!(!Purse::new(&no_budget, &today, 1000).may(Spend::Beer, 1));

        let purse = |have, spent, beers| {
            let mut t = Today {
                mushrooms_spent: spent,
                ..Today::default()
            };
            t.paid.insert("Beer".into(), beers);
            Purse::new(&rules(), &t, have)
        };
        assert!(purse(21, 0, 0).may(Spend::Beer, 1));
        // The floor.
        assert!(!purse(20, 0, 0).may(Spend::Beer, 1));
        assert!(!purse(22, 0, 0).may(Spend::Beer, 3));
        // The budget of the day.
        assert!(purse(100, 4, 0).may(Spend::Beer, 1));
        assert!(!purse(100, 5, 0).may(Spend::Beer, 1));
        assert!(!purse(100, 4, 0).may(Spend::Beer, 2));
        assert!(!purse(100, u32::MAX, 0).may(Spend::Beer, 1));
        // The number of this kind.
        assert!(!purse(100, 0, 10).may(Spend::Beer, 1));
        assert!(!purse(100, 0, 0).may(Spend::Dragon, 25));
    }

    #[test]
    fn finishing_has_a_highest_price() {
        let now = Local::now();
        assert_eq!(finish_price(now + Duration::minutes(10), now), 1);
        assert_eq!(finish_price(now + Duration::minutes(11), now), 2);
        assert_eq!(finish_price(now - Duration::minutes(1), now), 0);
        let rules = Mushrooms {
            per_day: 50,
            keep: 0,
            fortress_finishes: 1,
            finish_max: 3,
            ..Mushrooms::default()
        };
        let purse = Purse::new(&rules, &Today::default(), 100);
        let at = |m| purse.finish(Spend::Fortress, now + Duration::minutes(m), now);
        assert_eq!((at(30), at(31), at(0)), (Some(3), None, None));
        assert_eq!(
            purse.finish(Spend::GemMine, now + Duration::minutes(9), now),
            None
        );
    }

    #[test]
    fn numbers_out_of_range_are_refused() {
        let change = |text: &str| Mushrooms::default().with(&serde_json::from_str(text).unwrap());
        assert!(change(r#"{"per_day": 20, "beer": 10}"#).is_ok());
        for bad in [
            r#"{"per_day": 1001}"#,
            r#"{"beer": 101}"#,
            r#"{"wheel_spins": 21}"#,
            r#"{"finish_max": 0}"#,
            r#"{"gamble": 1}"#,
            r#"{"keep": -1}"#,
        ] {
            assert!(change(bad).is_err(), "{bad}");
        }
    }
    /// With every switch on, each area offers its action, and the same action is
    /// refused as soon as the budget or the floor says no.
    #[test]
    fn areas_pay_only_within_the_budget() {
        use crate::{
            bot::{self, tests::state, Decision, Memory, Module},
            config::Config,
        };
        use sf_api::gamestate::{dungeons::*, tavern::CurrentAction};
        let now = Local::now();
        let later = Some(now + Duration::minutes(8));
        let mut gs = state();
        gs.character.mushrooms = 100;
        gs.character.level = 100;
        gs.arena.next_free_fight = later;
        gs.tavern.mushroom_skip_allowed = true;
        gs.tavern.quicksand_glasses = 0;
        gs.dungeons.next_free_fight = later;
        gs.dungeons.light[LightDungeon::DesecratedCatacombs] =
            DungeonProgress::Open { finished: 0 };
        let all = Mushrooms {
            per_day: 30,
            keep: 70,
            beer: 1,
            quest_skips: 1,
            arena_skips: 1,
            dungeon_skips: 1,
            shop_refreshes: 1,
            ..Mushrooms::default()
        };
        let plain = Config {
            sleep_from_hour: 0,
            sleep_to_hour: 0,
            mushrooms: all.clone(),
            ..Config::default()
        };
        let mem = Memory {
            arena_checked: Some(now),
            dungeons_checked: Some(now),
            ..Memory::default()
        };
        let paid = |m, gs: &_, today: &Today| {
            let cfg = plain.for_now(today, gs);
            match bot::decide(m, gs, &cfg, &mem, now) {
                Decision::Do(a) => {
                    assert!(bot::is_allowed(&a.command, &cfg), "{a:?}");
                    price(&a.command).map(|p| p.0)
                }
                _ => None,
            }
        };
        let fresh = Today::default();
        let used_up = Today {
            mushrooms_spent: 30,
            ..Today::default()
        };
        let mut seen = Vec::new();
        let mut check = |m, gs: &mut sf_api::gamestate::GameState, want| {
            assert_eq!(paid(m, gs, &fresh), Some(want), "{m:?}");
            assert_eq!(paid(m, gs, &used_up), None, "{m:?}, budget");
            gs.character.mushrooms = 70;
            assert_eq!(paid(m, gs, &fresh), None, "{m:?}, floor");
            gs.character.mushrooms = 100;
            seen.push(want);
        };
        check(Module::Dungeons, &mut gs, Spend::Dungeon);
        for shop in gs.shops.values_mut() {
            for item in &mut shop.items {
                item.mushroom_price = 5;
            }
        }
        gs.character.silver = 1000;
        check(Module::Shop, &mut gs, Spend::Shop);
        let mut quest = gs.clone();
        quest.tavern.current_action = CurrentAction::Quest {
            quest_idx: 0,
            busy_until: now + Duration::minutes(8),
        };
        check(Module::Tavern, &mut quest, Spend::Quest);
        gs.tavern.thirst_for_adventure_sec = 0;
        gs.tavern.beer_max = 10;
        check(Module::Tavern, &mut gs, Spend::Beer);
        assert_eq!(seen.len(), 4);
    }

    #[test]
    fn tasks_have_a_budget_of_their_own() {
        let rules = Mushrooms {
            task_mushrooms: 2,
            ..Mushrooms::default()
        };
        let fight = Command::Fight {
            name: "x".into(),
            use_mushroom: true,
        };
        let mut today = Today::default();
        let purse = |today: &Today, have| Purse::new(&rules, today, have);
        assert!(purse(&today, 51).allows(&Command::BuyBeer));
        assert!(!purse(&today, 50).allows(&Command::BuyBeer), "the floor");
        assert!(!purse(&today, 100).allows(&fight));
        // Other areas get nothing of it.
        assert!(!purse(&today, 100).may(Spend::Beer, 1));
        for _ in 0..2 {
            today.book(Spend::Task, 1);
        }
        let used_up = purse(&today, 100);
        assert!(!used_up.allows(&Command::BuyBeer) && used_up.spent == 0);
        today = Today {
            mushrooms_spent: u32::MAX,
            ..Today::default()
        };
        assert!(!purse(&today, 100).may_task());
        assert!(!Purse::new(&Mushrooms::default(), &Today::default(), 100).may_task());
    }

    #[test]
    fn a_mount_leaves_the_budget_of_the_day_alone() {
        let mut today = Today::default();
        today.book(Spend::Dragon, 25);
        today.book(Spend::Beer, 1);
        let purse = Purse::new(&rules(), &today, 100);
        assert_eq!(purse.spent, 1);
        assert!(purse.covers(80) && !purse.covers(81));
    }
}
