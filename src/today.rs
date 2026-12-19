//! What a character earned and spent today. The silver share that stays and the
//! mushroom budget are counted per day, so this outlives a single run.
use crate::settings::Settings;
use chrono::{DateTime, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use sf_api::gamestate::{character::Character, GameState};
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
    /// How often the bot paid for which thing with mushrooms.
    pub paid: BTreeMap<String, u32>,
}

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
                ..Self::default()
            };
        }
        self.silver_peak = self.silver_peak.max(gs.character.silver);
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
        self.mushrooms_spent += old.mushrooms.saturating_sub(new.mushrooms);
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
        fs::read_to_string(path(id))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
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
