//! How one character plays. Each character has its own file in characters/.
//! New characters start with the preset of their class. Everything is relative
//! to the class (main attribute, not "Strength"), so settings can be copied to
//! any other class. Mushroom switches are not in here on purpose, they are
//! never copied.
use crate::profiles::profile;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sf_api::{command::AttributeType, gamestate::character::Class};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Goal {
    Xp,
    Gold,
    /// Both count the same, each measured against the best offer.
    Balanced,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub goal: Goal,
    pub use_glasses: bool,
    pub buy_items: bool,
    /// Training and the shop never go below this.
    pub silver_reserve: u64,
    /// Target shares of the trained attributes in percent, 100 in total.
    pub train_main: u8,
    pub train_constitution: u8,
    pub train_luck: u8,
    pub potion_main: bool,
    pub potion_constitution: bool,
    pub potion_luck: bool,
    /// Fight only above this simulated chance, in percent.
    pub arena_min_chance: u8,
    pub dungeon_min_chance: u8,
    /// Prefer arena enemies who wear items missing in the scrapbook, as long as
    /// the chance stays above `scrapbook_min_chance`.
    pub scrapbook: bool,
    pub scrapbook_min_chance: u8,
    /// Let the blacksmith take legendary and all-attribute gems out of items that
    /// were replaced. This destroys the item, so epics are left alone.
    pub extract_gems: bool,
    /// Let the blacksmith add a socket to a new item if a gem is waiting.
    pub add_sockets: bool,
    /// Optional leveling tactic: no dungeon fights from one level to the other.
    pub dungeon_pause: bool,
    pub dungeon_pause_from: u16,
    pub dungeon_pause_to: u16,
    /// Worth of a point on items, in percent of a main attribute point.
    pub item_constitution: u8,
    pub item_luck: u8,
    pub item_armor: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            goal: Goal::Xp,
            use_glasses: true,
            buy_items: true,
            silver_reserve: 0,
            train_main: 60,
            train_constitution: 30,
            train_luck: 10,
            potion_main: true,
            potion_constitution: true,
            potion_luck: true,
            arena_min_chance: 50,
            dungeon_min_chance: 30,
            scrapbook: true,
            scrapbook_min_chance: 75,
            extract_gems: true,
            add_sockets: false,
            dungeon_pause: false,
            dungeon_pause_from: 350,
            dungeon_pause_to: 480,
            item_constitution: 70,
            item_luck: 35,
            item_armor: 30,
        }
    }
}

impl Settings {
    /// The preset that ships with the bot.
    pub fn builtin(class: Class) -> Self {
        let (train_main, train_constitution, train_luck) = profile(class).ratio;
        Self {
            train_main,
            train_constitution,
            train_luck,
            ..Self::default()
        }
    }

    pub fn check(&self) -> Result<()> {
        let sum = u32::from(self.train_main)
            + u32::from(self.train_constitution)
            + u32::from(self.train_luck);
        ensure!(sum == 100, "training shares must add up to 100, not {sum}");
        ensure!(
            [
                self.arena_min_chance,
                self.dungeon_min_chance,
                self.scrapbook_min_chance
            ]
            .iter()
            .all(|c| *c <= 100),
            "chances must be 0-100"
        );
        ensure!(
            self.dungeon_pause_from < self.dungeon_pause_to,
            "the dungeon pause must end after it starts"
        );
        Ok(())
    }

    /// Wanted potions in priority order.
    pub fn potions(&self, class: Class) -> Vec<AttributeType> {
        [
            (self.potion_main, profile(class).main),
            (self.potion_constitution, AttributeType::Constitution),
            (self.potion_luck, AttributeType::Luck),
        ]
        .into_iter()
        .filter_map(|(on, a)| on.then_some(a))
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CharacterFile {
    /// The S&F account this character belongs to.
    pub account: String,
    pub settings: Settings,
}

/// characters/ and presets/ below `root` (the project folder).
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    fn character_path(&self, id: &str) -> PathBuf {
        self.root.join("characters").join(format!("{id}.toml"))
    }
    fn preset_path(&self, class: Class) -> PathBuf {
        self.root.join("presets").join(format!("{class:?}.toml"))
    }

    /// The user's own preset for this class, if there is one.
    pub fn own_preset(&self, class: Class) -> Result<Option<Settings>> {
        let s: Option<Settings> = read(&self.preset_path(class))?;
        if let Some(s) = &s {
            s.check()?;
        }
        Ok(s)
    }
    pub fn preset(&self, class: Class) -> Result<Settings> {
        Ok(self
            .own_preset(class)?
            .unwrap_or_else(|| Settings::builtin(class)))
    }
    pub fn save_preset(&self, class: Class, s: &Settings) -> Result<()> {
        s.check()?;
        write(&self.preset_path(class), s)
    }
    /// Back to the built-in preset.
    pub fn drop_preset(&self, class: Class) -> Result<()> {
        let path = self.preset_path(class);
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub fn character(&self, id: &str) -> Result<Option<CharacterFile>> {
        let f: Option<CharacterFile> = read(&self.character_path(id))?;
        if let Some(f) = &f {
            f.settings.check()?;
        }
        Ok(f)
    }
    pub fn save_character(&self, id: &str, f: &CharacterFile) -> Result<()> {
        f.settings.check()?;
        write(&self.character_path(id), f)
    }
    /// Gives characters new settings and keeps their account. Copying and
    /// presets both end here.
    pub fn apply(&self, ids: &[String], account: &str, s: &Settings) -> Result<()> {
        s.check()?;
        for id in ids {
            let account = match self.character(id)? {
                Some(f) => f.account,
                None => account.to_string(),
            };
            self.save_character(
                id,
                &CharacterFile {
                    account,
                    settings: s.clone(),
                },
            )?;
        }
        Ok(())
    }
    /// The settings of a character. A new one gets the preset of its class.
    pub fn ensure(&self, id: &str, account: &str, class: Class) -> Result<Settings> {
        if let Some(f) = self.character(id)? {
            return Ok(f.settings);
        }
        let settings = self.preset(class)?;
        let file = CharacterFile {
            account: account.into(),
            settings,
        };
        self.save_character(id, &file)?;
        Ok(file.settings)
    }
}

fn read<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<Option<T>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path)?;
    toml::from_str(&raw)
        .map(Some)
        .with_context(|| format!("{} is broken", path.display()))
}

fn write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    fs::write(&tmp, toml::to_string(value)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::profiles::CLASSES;

    pub fn temp_store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("sf-bot-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Store::new(dir)
    }

    #[test]
    fn every_class_has_a_valid_preset() {
        for class in CLASSES {
            let s = Settings::builtin(class);
            s.check().unwrap();
            assert_eq!(s.potions(class)[0], class.main_attribute(), "{class:?}");
        }
    }

    #[test]
    fn new_characters_get_the_preset_and_keep_their_own_changes() {
        let store = temp_store("ensure");
        let mage = Class::Mage;
        assert_eq!(
            store.ensure("a", "acc", mage).unwrap(),
            Settings::builtin(mage)
        );

        // A new own preset changes only characters that come later.
        let own = Settings {
            silver_reserve: 500,
            ..Settings::builtin(mage)
        };
        store.save_preset(mage, &own).unwrap();
        assert_eq!(
            store.ensure("a", "acc", mage).unwrap(),
            Settings::builtin(mage)
        );
        assert_eq!(store.ensure("b", "acc", mage).unwrap(), own);
        assert_eq!(store.character("b").unwrap().unwrap().account, "acc");
        assert_eq!(
            store.ensure("c", "acc", Class::Warrior).unwrap(),
            Settings::builtin(Class::Warrior)
        );
        store.drop_preset(mage).unwrap();
        assert_eq!(store.preset(mage).unwrap(), Settings::builtin(mage));
        fs::remove_dir_all(&store.root).unwrap();
    }

    #[test]
    fn copying_changes_settings_but_not_the_account() {
        let store = temp_store("copy");
        store.ensure("a", "one", Class::Warrior).unwrap();
        store.ensure("b", "two", Class::Mage).unwrap();
        let s = Settings {
            silver_reserve: 7,
            ..Settings::builtin(Class::Warrior)
        };
        store.apply(&["b".into(), "new".into()], "one", &s).unwrap();
        let b = store.character("b").unwrap().unwrap();
        assert_eq!((b.account.as_str(), &b.settings), ("two", &s));
        assert_eq!(store.character("new").unwrap().unwrap().account, "one");
        assert_ne!(store.character("a").unwrap().unwrap().settings, s);
        fs::remove_dir_all(&store.root).unwrap();
    }

    #[test]
    fn copied_settings_adapt_to_the_class() {
        let s = Settings {
            potion_luck: false,
            ..Settings::builtin(Class::Warrior)
        };
        use AttributeType::*;
        assert_eq!(s.potions(Class::Warrior), [Strength, Constitution]);
        assert_eq!(s.potions(Class::Mage), [Intelligence, Constitution]);
    }

    #[test]
    fn nonsense_is_refused() {
        let store = temp_store("bad");
        let bad = Settings {
            train_main: 90,
            ..Settings::default()
        };
        assert!(store.save_preset(Class::Mage, &bad).is_err());
        assert!(!store.root.exists());
    }
}
