//! What a character earned and spent today. The silver share that stays and the
//! mushroom budget are counted per day, so this outlives a single run.
use crate::{mushrooms::Spend, settings::Settings};
use chrono::{DateTime, Duration, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use sf_api::{
    command::{Command, TimeSkip},
    gamestate::{
        character::Character,
        items::{EquipmentSlot, Item, PlayerItemPosition},
        GameState,
    },
};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Today {
    pub date: Option<NaiveDate>,
    /// The most silver the character had today.
    pub silver_peak: u64,
    pub steps: u32,
    pub xp: u64,
    pub silver_earned: u64,
    pub silver_spent: u64,
    pub mushrooms_found: u32,
    pub mushrooms_spent: u32,
    /// How often the bot did something that has a limit per day.
    pub done: BTreeMap<String, u32>,
    /// How often the bot paid for which thing with mushrooms.
    pub paid: BTreeMap<String, u32>,
    /// The last sacrifice in the arena manager. Not only for today.
    pub idle_reset: Option<DateTime<Local>>,
    /// When the bot last emptied the academy and the time machine. Not only for today.
    pub collected: BTreeMap<String, DateTime<Local>>,
    /// What is off for a fight and has to go back on. Not only for today.
    pub undressed: Vec<Undressed>,
    /// The last fight in a dungeon. Not only for today.
    pub dungeon: Option<Fought>,
    /// Areas that pause after trouble, and why. The GUI shows them.
    pub blocked: BTreeMap<String, String>,
}
/// In `blocked`: the whole character is off.
pub const STUCK: &str = "stuck";
/// In `blocked`, before the area: only one step of it is left out.
pub const SKIPPED: &str = "skip ";

/// An item the bot took off itself.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Undressed {
    pub slot: EquipmentSlot,
    /// The identification for the server.
    pub item: String,
}
impl Undressed {
    pub fn new(slot: EquipmentSlot, item: &Item) -> Self {
        let item = item.command_ident().to_string();
        Self { slot, item }
    }
    /// The item in the backpack, wherever it is by now.
    pub fn find<'a>(&self, gs: &'a GameState) -> Option<(PlayerItemPosition, &'a Item)> {
        // The price behind type and model may be another one in the backpack.
        let kind = |s: &str| s.split('/').take(2).collect::<Vec<_>>().join("/");
        let all = || {
            let bag = gs.character.inventory.iter();
            bag.filter_map(|(pos, i)| Some((pos.into(), i?)))
                .map(|(pos, i): (_, &Item)| (pos, i, i.command_ident().to_string()))
        };
        let found = all().find(|(.., id)| *id == self.item);
        found
            .or_else(|| all().find(|(.., id)| kind(id) == kind(&self.item)))
            .map(|(pos, i, _)| (pos, i))
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Fought {
    pub at: DateTime<Local>,
    /// Like the settings: Light_... or Shadow_...
    pub name: String,
    pub won: bool,
}

pub const ARENA: &str = "arena";
pub const MOUNT: &str = "mount";
pub const GLASS: &str = "glass";
/// Fights for tasks, throws of the dice and items taken off.
pub const TASK_FIGHT: &str = "task fight";
pub const DICE: &str = "dice";
pub const MOVES: &str = "undress";
pub const HELL: &str = "hell attack";
pub const ACADEMY: &str = "academy";
pub const TIME_MACHINE: &str = "time machine";

fn path(id: &str) -> PathBuf {
    PathBuf::from("logs/today").join(format!("{id}.json"))
}

impl Today {
    /// A new day starts from zero.
    pub fn see(&mut self, gs: &GameState, now: DateTime<Local>) {
        let date = Some(now.date_naive());
        if self.date != date {
            *self = Self {
                date,
                idle_reset: self.idle_reset,
                collected: std::mem::take(&mut self.collected),
                undressed: std::mem::take(&mut self.undressed),
                dungeon: self.dungeon.take(),
                ..Self::default()
            };
        }
        self.silver_peak = self.silver_peak.max(gs.character.silver);
        self.settle(gs);
    }

    /// Forgets what is worn again, or what the user put away.
    pub fn settle(&mut self, gs: &GameState) {
        let worn = &gs.character.equipment.0;
        self.undressed
            .retain(|u| worn[u.slot].is_none() && u.find(gs).is_some());
    }

    /// Counts what a step changed.
    pub fn count(&mut self, old: &Character, new: &Character) {
        self.steps += 1;
        self.xp += if new.level > old.level {
            old.next_level_xp.saturating_sub(old.experience) + new.experience
        } else {
            new.experience.saturating_sub(old.experience)
        };
        self.silver_earned += new.silver.saturating_sub(old.silver);
        self.silver_spent += old.silver.saturating_sub(new.silver);
        self.mushrooms_found += new.mushrooms.saturating_sub(old.mushrooms);
        let spent = old.mushrooms.saturating_sub(new.mushrooms);
        self.mushrooms_spent = self.mushrooms_spent.saturating_add(spent);
    }

    /// When to collect again. Unknown means now, the first visit starts the clock.
    pub fn collect_at(&self, what: &str, hours: u8, now: DateTime<Local>) -> DateTime<Local> {
        let last = self.collected.get(what).filter(|t| **t <= now);
        last.map_or(now, |t| *t + Duration::hours(hours.into()))
    }

    /// For limits per day that the game itself does not count.
    pub fn note(&mut self, cmd: &Command) {
        use Command as C;
        let what = match cmd {
            C::Fight { .. } => ARENA,
            C::BuyMount { .. } => MOUNT,
            C::RollDice { .. } => DICE,
            C::PlayerItemMove { .. } => MOVES,
            C::HellevatorJoinHellAttack { .. } => HELL,
            C::FinishQuest {
                skip: Some(TimeSkip::Glass),
            }
            | C::ExpeditionSkipWait {
                typ: TimeSkip::Glass,
            } => GLASS,
            _ => return,
        };
        *self.done.entry(what.into()).or_default() += 1;
    }
    pub fn times(&self, what: &str) -> u32 {
        self.done.get(what).copied().unwrap_or(0)
    }

    /// This much silver stays. The share counts from the most silver of the day,
    /// otherwise many small purchases would still use up everything.
    pub fn reserve(&self, play: &Settings) -> u64 {
        let share = u128::from(self.silver_peak) * u128::from(play.silver_reserve_pct) / 100;
        play.silver_reserve
            .max(u64::try_from(share).unwrap_or(u64::MAX))
    }

    /// Empty if nothing is known, for example on the first day.
    pub fn load(id: &str) -> Self {
        let Ok(raw) = fs::read_to_string(path(id)) else {
            return Self::default();
        };
        // Nobody knows what was spent, so nothing more today.
        serde_json::from_str(&raw).unwrap_or_else(|_| Self {
            date: Some(Local::now().date_naive()),
            mushrooms_spent: u32::MAX,
            ..Self::default()
        })
    }

    /// Before the command goes out, so a crash can not forget it.
    pub fn book(&mut self, what: Spend, cost: u32) {
        *self.paid.entry(format!("{what:?}")).or_default() += 1;
        self.mushrooms_spent = self.mushrooms_spent.saturating_add(cost);
    }
    /// The answer tells the real price, `count` adds it.
    pub fn unbook(&mut self, cost: u32) {
        self.mushrooms_spent = self.mushrooms_spent.saturating_sub(cost);
    }
    pub fn save(&self, id: &str) -> std::io::Result<()> {
        let file = path(id);
        fs::create_dir_all("logs/today")?;
        let tmp = file.with_extension("tmp");
        fs::write(&tmp, serde_json::to_string(self)?)?;
        fs::rename(tmp, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::tests::state;
    use chrono::Duration;

    #[test]
    fn the_share_counts_from_the_most_silver_of_the_day() {
        let (mut gs, now, mut today) = (state(), Local::now(), Today::default());
        let play = Settings {
            silver_reserve: 100,
            silver_reserve_pct: 50,
            ..Settings::default()
        };
        gs.character.silver = 1_000;
        today.see(&gs, now);
        assert_eq!(today.reserve(&play), 500);
        // Spending does not lower it.
        gs.character.silver = 600;
        today.see(&gs, now);
        assert_eq!(today.reserve(&play), 500);
        // A new day starts with what is left, the fixed amount always counts.
        gs.character.silver = 150;
        today.see(&gs, now + Duration::days(1));
        assert_eq!(today.reserve(&play), 100);
    }

    #[test]
    fn counts_gains_over_a_level_up() {
        let old = state().character;
        let mut new = old.clone();
        new.level += 1;
        new.experience = 5;
        new.silver += 7;
        new.mushrooms -= 1;
        let mut today = Today::default();
        today.count(&old, &new);
        assert_eq!(today.xp, old.next_level_xp - old.experience + 5);
        assert_eq!((today.silver_earned, today.silver_spent), (7, 0));
        assert_eq!((today.mushrooms_found, today.mushrooms_spent), (0, 1));
    }
}
