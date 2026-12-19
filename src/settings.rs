//! How one character plays. Each character has its own file in characters/.
//! New characters start with the preset of their class. Everything is relative
//! to the class (main attribute, not "Strength"), so settings can be copied to
//! any other class. Mushroom switches are not in here on purpose, they are
//! never copied.
use crate::{bot::Module, mushrooms::Mushrooms, profiles::profile};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sf_api::{
    command::AttributeType,
    gamestate::{
        character::Class, fortress::FortressBuildingType, underworld::UnderworldBuildingType,
    },
};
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

/// What an expedition can offer halfway. `Goal` is XP or silver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Loot {
    LegendaryGem,
    Mushrooms,
    Egg,
    Goal,
}
impl Loot {
    const ALL: [Loot; 4] = [Loot::LegendaryGem, Loot::Mushrooms, Loot::Egg, Loot::Goal];
}

/// The best mount to rent for silver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SilverMount {
    Cow,
    Horse,
}

/// Which pet of a habitat gets the fruits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PetFocus {
    Strongest,
    Even,
}

/// Every area is in the list, but a file can be older than an area. Those come
/// in behind their neighbour in the standard order.
fn order<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Module>, D::Error> {
    let mut list = Vec::<Module>::deserialize(d)?;
    for (i, m) in Module::ALL.iter().enumerate() {
        if !list.contains(m) {
            let before = i.checked_sub(1).map(|i| Module::ALL[i]);
            let pos = list.iter().position(|x| Some(*x) == before);
            list.insert(pos.map_or(0, |p| p + 1), *m);
        }
    }
    Ok(list)
}

/// Laborers shorten all other buildings, the mine gives gems. Nothing can be
/// higher than the fortress itself, so it gets its turn when the rest is done.
const FORTRESS_ORDER: [FortressBuildingType; 12] = {
    use FortressBuildingType::*;
    [
        LaborersQuarters,
        GemMine,
        WoodcuttersHut,
        Quarry,
        Treasury,
        Fortress,
        Academy,
        Wall,
        ArcheryGuild,
        MagesTower,
        Barracks,
        Smithy,
    ]
};
/// Community advice: the heart, then everything that brings souls.
const UNDERWORLD_ORDER: [UnderworldBuildingType; 10] = {
    use UnderworldBuildingType::*;
    [
        HeartOfDarkness,
        SoulExtractor,
        Gate,
        TortureChamber,
        Keeper,
        GladiatorTrainer,
        GoldPit,
        GoblinPit,
        TrollBlock,
        Adventuromatic,
    ]
};

/// Every feature has a switch. Switched off means nothing new is started, a
/// running quest or shift is still finished.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub goal: Goal,
    /// Takes part when the daemon plays.
    pub autoplay: bool,
    /// Which area gets its turn first.
    #[serde(deserialize_with = "order")]
    pub order: Vec<Module>,
    /// Epic and legendary items are never sold or sacrificed.
    pub protect_epics: bool,
    /// The same for every item with a gem in it.
    pub protect_gems: bool,
    pub rewards: bool,
    pub reward_unlocks: bool,
    pub reward_calendar: bool,
    pub reward_wheel: bool,
    pub reward_daily: bool,
    pub reward_event: bool,
    /// Deliveries in the mailbox, like coupons.
    pub reward_mail: bool,
    pub quests: bool,
    pub expeditions: bool,
    /// Best first.
    pub expedition_loot: Vec<Loot>,
    /// Shorter waits are not worth an hourglass.
    pub glass_min_secs: u32,
    /// Never use the last ones.
    pub glass_reserve: u32,
    /// City guard, once the thirst for adventure is used up.
    pub guard: bool,
    pub guard_hours: u8,
    pub guard_night: bool,
    pub training: bool,
    /// Take care of the backpack.
    pub items: bool,
    pub equip_items: bool,
    pub sell_items: bool,
    pub buy_gear: bool,
    pub buy_potions: bool,
    pub drink_potions: bool,
    pub gems: bool,
    pub mount: bool,
    pub mount_best: SilverMount,
    pub arena: bool,
    /// Fights per day, only the first ten give XP.
    pub arena_fights: u8,
    pub dungeons: bool,
    pub dungeons_light: bool,
    pub dungeons_shadow: bool,
    pub tower: bool,
    pub tower_min_chance: u8,
    pub portal: bool,
    pub use_glasses: bool,
    pub buy_items: bool,
    /// Training and the shop never go below this.
    pub silver_reserve: u64,
    /// The same as a share of the most silver the character had today.
    pub silver_reserve_pct: u8,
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
    /// Metal and splinters instead of silver for items nobody needs.
    pub dismantle_items: bool,
    /// Optional leveling tactic: no dungeon fights from one level to the other.
    pub dungeon_pause: bool,
    pub dungeon_pause_from: u16,
    pub dungeon_pause_to: u16,
    /// Worth of a point on items, in percent of a main attribute point.
    pub item_constitution: u8,
    pub item_luck: u8,
    pub item_armor: u8,
    pub fortress: bool,
    /// Collect from this fill level on, in percent.
    pub fortress_collect: bool,
    pub fortress_collect_pct: u8,
    pub fortress_build: bool,
    /// The first one that can be built and paid wins.
    pub fortress_order: Vec<FortressBuildingType>,
    pub fortress_gems: bool,
    /// Archers and mages, they defend.
    pub fortress_units: bool,
    pub fortress_soldiers: bool,
    pub fortress_unit_upgrades: bool,
    /// Needs the same resources as the buildings, so it is off at first.
    pub fortress_hall: bool,
    /// Everything but buildings leaves enough for the next building.
    pub fortress_save: bool,
    pub underworld: bool,
    pub underworld_collect_pct: u8,
    pub underworld_thirst: bool,
    pub underworld_build: bool,
    pub underworld_order: Vec<UnderworldBuildingType>,
    pub underworld_units: bool,
    pub underworld_save: bool,
    pub underworld_lure: bool,
    pub pets: bool,
    pub pets_feed: bool,
    pub pets_focus: PetFocus,
    pub pets_explore: bool,
    pub pets_min_chance: u8,
    pub pets_arena: bool,
    /// Only takes part, never joins a guild.
    pub guild: bool,
    pub guild_battles: bool,
    pub guild_portal: bool,
    pub guild_hydra: bool,
    pub witch: bool,
    pub witch_cauldron: bool,
    pub witch_enchant: bool,
    pub witch_epic_only: bool,
    pub toilet: bool,
    /// Arena manager.
    pub idle: bool,
    /// Purchases per hour.
    pub idle_upgrades: u8,
    pub idle_sacrifice: bool,
    /// Sacrifice when the new runes are this many percent of the old ones.
    pub idle_sacrifice_pct: u16,
    pub hellevator: bool,
    pub hellevator_rewards: bool,
    /// Key cards to keep.
    pub hellevator_reserve: u32,
    pub world_boss: bool,
    pub world_boss_catapult: bool,
    pub world_boss_upgrades: bool,
    pub world_boss_ammo: bool,
    /// Catalysts to keep for the next catapult.
    pub world_boss_reserve: u32,
    pub legendary: bool,
    /// Below this share of hit points the bot runs from monsters.
    pub legendary_min_hp: u8,
}

/// The main switches. "Everything on" in the GUI means these.
pub const AREAS: [&str; 25] = [
    "rewards",
    "quests",
    "expeditions",
    "guard",
    "training",
    "items",
    "buy_items",
    "gems",
    "mount",
    "arena",
    "scrapbook",
    "dungeons",
    "dungeons_shadow",
    "tower",
    "portal",
    "fortress",
    "underworld",
    "pets",
    "guild",
    "witch",
    "toilet",
    "idle",
    "hellevator",
    "world_boss",
    "legendary",
];
/// Did not run in the real game yet, or only a small part of it did. Only a
/// badge in the GUI.
pub const EXPERIMENTAL: [&str; 15] = [
    "quests",
    "guard",
    "scrapbook",
    "tower",
    "dungeons_shadow",
    "dungeon_pause",
    "gems",
    "extract_gems",
    "add_sockets",
    "underworld",
    "witch",
    "hellevator",
    "world_boss",
    "legendary",
    "idle_sacrifice",
];
/// These were off unless a file said otherwise. They stay off for a character
/// or preset whose file is older than the switch.
const ONCE_OFF: [&str; 23] = [
    "autoplay",
    "quests",
    "guard",
    "scrapbook",
    "tower",
    "portal",
    "dungeons_shadow",
    "dungeon_pause",
    "gems",
    "extract_gems",
    "add_sockets",
    "dismantle_items",
    "fortress",
    "underworld",
    "pets",
    "guild",
    "witch",
    "toilet",
    "idle",
    "idle_sacrifice",
    "hellevator",
    "world_boss",
    "legendary",
];

/// Files of older versions.
fn migrate(settings: &mut toml::Table) {
    for key in ONCE_OFF {
        settings.entry(key).or_insert(false.into());
    }
    // Someone who chose a fixed amount gets exactly that.
    let fixed = settings
        .get("silver_reserve")
        .and_then(toml::Value::as_integer);
    if fixed.is_some_and(|n| n > 0) {
        settings.entry("silver_reserve_pct").or_insert(0.into());
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            goal: Goal::Xp,
            autoplay: false,
            order: Module::ALL.to_vec(),
            protect_epics: true,
            protect_gems: true,
            rewards: true,
            reward_unlocks: true,
            reward_calendar: true,
            reward_wheel: true,
            reward_daily: true,
            reward_event: true,
            reward_mail: true,
            quests: true,
            expeditions: true,
            expedition_loot: Loot::ALL.to_vec(),
            glass_min_secs: 60,
            glass_reserve: 0,
            guard: true,
            guard_hours: 1,
            guard_night: true,
            training: true,
            items: true,
            equip_items: true,
            sell_items: true,
            buy_gear: true,
            buy_potions: true,
            drink_potions: true,
            gems: true,
            mount: true,
            mount_best: SilverMount::Horse,
            arena: true,
            arena_fights: 10,
            dungeons: true,
            dungeons_light: true,
            dungeons_shadow: true,
            tower: true,
            tower_min_chance: 30,
            portal: true,
            use_glasses: true,
            buy_items: true,
            silver_reserve: 0,
            silver_reserve_pct: 50,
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
            extract_gems: false,
            add_sockets: false,
            dismantle_items: false,
            dungeon_pause: false,
            dungeon_pause_from: 370,
            dungeon_pause_to: 470,
            item_constitution: 70,
            item_luck: 35,
            item_armor: 10,
            fortress: true,
            fortress_collect: true,
            fortress_collect_pct: 50,
            fortress_build: true,
            fortress_order: FORTRESS_ORDER.to_vec(),
            fortress_gems: true,
            fortress_units: true,
            fortress_soldiers: false,
            fortress_unit_upgrades: true,
            fortress_hall: false,
            fortress_save: true,
            underworld: true,
            underworld_collect_pct: 50,
            underworld_thirst: true,
            underworld_build: true,
            underworld_order: UNDERWORLD_ORDER.to_vec(),
            underworld_units: true,
            underworld_save: true,
            underworld_lure: true,
            pets: true,
            pets_feed: true,
            pets_focus: PetFocus::Strongest,
            pets_explore: true,
            pets_min_chance: 40,
            pets_arena: true,
            guild: true,
            guild_battles: true,
            guild_portal: true,
            guild_hydra: true,
            witch: true,
            witch_cauldron: true,
            witch_enchant: true,
            witch_epic_only: true,
            toilet: true,
            idle: true,
            idle_upgrades: 10,
            idle_sacrifice: false,
            idle_sacrifice_pct: 100,
            hellevator: true,
            hellevator_rewards: true,
            hellevator_reserve: 0,
            world_boss: true,
            world_boss_catapult: true,
            world_boss_upgrades: true,
            world_boss_ammo: true,
            world_boss_reserve: 10,
            legendary: true,
            legendary_min_hp: 40,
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

    /// Really everything on, for tests.
    #[cfg(test)]
    pub fn all_on() -> Self {
        Self {
            autoplay: true,
            extract_gems: true,
            idle_sacrifice: true,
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
                self.scrapbook_min_chance,
                self.tower_min_chance,
                self.pets_min_chance,
                self.silver_reserve_pct,
            ]
            .iter()
            .all(|c| *c <= 100),
            "chances and shares must be 0-100"
        );
        ensure!(
            self.dungeon_pause_from < self.dungeon_pause_to,
            "the dungeon pause must end after it starts"
        );
        ensure!(self.arena_fights <= 10, "arena fights must be 0-10");
        ensure!(
            (1..=10).contains(&self.guard_hours),
            "city guard hours must be 1-10"
        );
        ensure!(
            [
                self.fortress_collect_pct,
                self.underworld_collect_pct,
                self.legendary_min_hp,
            ]
            .iter()
            .all(|c| (1..=100).contains(c)),
            "fill levels and hit points must be 1-100"
        );
        ensure!(
            self.idle_upgrades <= 60,
            "arena manager upgrades must be 0-60 per hour"
        );
        ensure!(
            (1..=1000).contains(&self.idle_sacrifice_pct),
            "the sacrifice must bring 1-1000 percent"
        );
        ensure!(
            complete(&self.fortress_order, &FORTRESS_ORDER)
                && complete(&self.underworld_order, &UNDERWORLD_ORDER),
            "the building order must name every building once"
        );
        ensure!(
            complete(&self.order, &Module::ALL),
            "the order must name every area once"
        );
        ensure!(
            complete(&self.expedition_loot, &Loot::ALL),
            "the expedition rewards must name every kind once"
        );
        Ok(())
    }

    /// These settings with some values replaced. Unknown names are an error.
    pub fn with(&self, changes: &serde_json::Map<String, serde_json::Value>) -> Result<Self> {
        let mut all = serde_json::to_value(self)?;
        for (key, value) in changes {
            all[key] = value.clone();
        }
        let new: Self = serde_json::from_value(all)?;
        new.check()?;
        Ok(new)
    }

    /// Wanted potions in priority order.
    pub fn potions(&self, class: Class) -> Vec<AttributeType> {
        if !self.drink_potions {
            return Vec::new();
        }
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

fn complete<T: PartialEq>(list: &[T], all: &[T]) -> bool {
    list.len() == all.len() && all.iter().all(|x| list.contains(x))
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct CharacterFile {
    /// The S&F account this character belongs to.
    pub account: String,
    pub settings: Settings,
    /// Stays with the character, whatever happens to its settings.
    #[serde(default)]
    pub mushrooms: Mushrooms,
}

impl CharacterFile {
    pub fn new(account: &str, settings: Settings) -> Self {
        Self {
            account: account.into(),
            settings,
            mushrooms: Mushrooms::default(),
        }
    }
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
        let s: Option<Settings> = read(&self.preset_path(class), migrate)?;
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
        let f: Option<CharacterFile> = read(&self.character_path(id), |file| {
            if let Some(toml::Value::Table(settings)) = file.get_mut("settings") {
                migrate(settings);
            }
        })?;
        if let Some(f) = &f {
            f.settings.check()?;
            f.mushrooms.check()?;
        }
        Ok(f)
    }
    pub fn save_character(&self, id: &str, f: &CharacterFile) -> Result<()> {
        f.settings.check()?;
        f.mushrooms.check()?;
        write(&self.character_path(id), f)
    }
    /// Gives characters new settings and keeps their account. Copying and
    /// presets both end here.
    pub fn apply(&self, ids: &[String], account: &str, s: &Settings) -> Result<()> {
        s.check()?;
        for id in ids {
            let file = match self.character(id)? {
                Some(f) => CharacterFile {
                    settings: s.clone(),
                    ..f
                },
                None => CharacterFile::new(account, s.clone()),
            };
            self.save_character(id, &file)?;
        }
        Ok(())
    }
    /// The settings of a character. A new one gets the preset of its class.
    pub fn ensure(&self, id: &str, account: &str, class: Class) -> Result<CharacterFile> {
        if let Some(f) = self.character(id)? {
            return Ok(f);
        }
        let file = CharacterFile::new(account, self.preset(class)?);
        self.save_character(id, &file)?;
        Ok(file)
    }
}

fn read<T: for<'a> Deserialize<'a>>(
    path: &Path,
    migrate: impl Fn(&mut toml::Table),
) -> Result<Option<T>> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path)?;
    raw.parse::<toml::Table>()
        .and_then(|mut file| {
            migrate(&mut file);
            file.try_into()
        })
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
            store.ensure("a", "acc", mage).unwrap().settings,
            Settings::builtin(mage)
        );

        // A new own preset changes only characters that come later.
        let own = Settings {
            silver_reserve: 500,
            ..Settings::builtin(mage)
        };
        store.save_preset(mage, &own).unwrap();
        assert_eq!(
            store.ensure("a", "acc", mage).unwrap().settings,
            Settings::builtin(mage)
        );
        assert_eq!(store.ensure("b", "acc", mage).unwrap().settings, own);
        assert_eq!(store.character("b").unwrap().unwrap().account, "acc");
        assert_eq!(
            store.ensure("c", "acc", Class::Warrior).unwrap().settings,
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
        let mut b = store.character("b").unwrap().unwrap();
        b.mushrooms.beer = 3;
        store.save_character("b", &b).unwrap();
        store.apply(&["b".into(), "new".into()], "one", &s).unwrap();
        let b = store.character("b").unwrap().unwrap();
        // Mushrooms are never part of a copy, in either direction.
        let new = store.character("new").unwrap().unwrap();
        assert_eq!((b.mushrooms.beer, new.mushrooms.beer), (3, 0));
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

    /// Files from before an area existed must still load.
    #[test]
    fn new_areas_are_added_to_an_old_order() {
        let old = r#"order = ["Rewards", "Gems", "Items", "Tavern", "Mount", "Shop",
            "Training", "Arena", "Dungeons"]"#;
        let s: Settings = toml::from_str(old).unwrap();
        s.check().unwrap();
        let at = |m| s.order.iter().position(|x| *x == m).unwrap();
        assert!(at(Module::Witch) < at(Module::Items));
        assert!(at(Module::Tavern) < at(Module::Mount));
        assert_eq!(at(Module::Idle), at(Module::Tavern) + 1);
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

    #[test]
    fn changes_are_merged_and_checked() {
        let base = Settings::default();
        let change = |text: &str| base.with(&serde_json::from_str(text).unwrap());
        let new = change(r#"{"arena": false, "arena_min_chance": 70}"#).unwrap();
        assert!(!new.arena && new.arena_min_chance == 70 && new.training);
        for bad in [
            r#"{"no_such_setting": true}"#,
            r#"{"spend_mushrooms": true}"#,
            r#"{"train_main": 61}"#,
            r#"{"arena_min_chance": 101}"#,
            r#"{"tower_min_chance": 101}"#,
            r#"{"arena_min_chance": -1}"#,
            r#"{"arena_fights": 11}"#,
            r#"{"guard_hours": 0}"#,
            r#"{"guard_hours": 11}"#,
            r#"{"silver_reserve": "much"}"#,
            r#"{"dungeon_pause_from": 480}"#,
            r#"{"goal": "fun"}"#,
            r#"{"mount_best": "dragon"}"#,
            r#"{"order": ["Arena", "Arena"]}"#,
            r#"{"fortress_order": ["Quarry"]}"#,
            r#"{"idle_upgrades": 61}"#,
            r#"{"fortress_collect_pct": 0}"#,
            r#"{"expedition_loot": ["egg", "egg", "goal", "mushrooms"]}"#,
        ] {
            assert!(change(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn new_characters_start_with_everything_on_and_old_files_stay_as_they_are() {
        let store = temp_store("areas");
        let new = store.ensure("a", "acc", Class::Mage).unwrap().settings;
        for s in [new, Settings::builtin(Class::Bard)] {
            let all = serde_json::to_value(&s).unwrap();
            assert!(AREAS.iter().all(|k| all[*k] == true), "{all}");
            // Protection, not a lack of trust.
            assert!(s.protect_epics && !s.idle_sacrifice && s.silver_reserve_pct == 50);
        }
        // An old file that never heard of the late areas.
        let file = store.character_path("old");
        fs::write(
            &file,
            "account = \"acc\"\n[settings]\narena = false\ntoilet = true",
        )
        .unwrap();
        let old = store.ensure("old", "acc", Class::Mage).unwrap().settings;
        assert!(!old.arena && old.toilet && old.training);
        assert!(!old.fortress && !old.witch && !old.autoplay && !old.idle_sacrifice);
        assert_eq!(old.silver_reserve_pct, 50);
        fs::write(&file, "account = \"acc\"\n[settings]\nsilver_reserve = 9").unwrap();
        let old = store.ensure("old", "acc", Class::Mage).unwrap().settings;
        assert_eq!((old.silver_reserve, old.silver_reserve_pct), (9, 0));
        fs::remove_dir_all(&store.root).unwrap();
    }
}
