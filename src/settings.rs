//! How one character plays. Each character has its own file in characters/.
//! New characters start with the preset of their class. Everything is relative
//! to the class (main attribute, not "Strength"), so settings can be copied to
//! any other class. Mushroom switches are not in here on purpose, they are
//! never copied.
use crate::{
    bot::{
        scrapbook::{Part, PARTS},
        Module,
    },
    mushrooms::Mushrooms,
    profiles::profile,
};
use anyhow::{ensure, Context, Result};
use chrono::Weekday;
use enum_map::{Enum, EnumMap};
use serde::{Deserialize, Serialize};
use sf_api::{
    command::AttributeType,
    gamestate::{
        character::Class,
        dungeons::{CompanionClass, Dungeon, LightDungeon, ShadowDungeon},
        event::HellevatorTreatType,
        fortress::{FortressBuildingType, FortressUnitType},
        items::{Enchantment, EquipmentSlot, PotionSize, PotionType},
        underworld::{UnderworldBuildingType, UnderworldUnitType},
        unlockables::HabitatType,
    },
};
use std::{
    collections::BTreeMap,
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

/// Protected things that go when the backpack gets full, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Release {
    /// Potions this character does not drink, except eternal life.
    Potions,
    /// Ordinary gems that are no better than all the worn ones.
    Gems,
    /// What was kept for the companions.
    Companions,
    /// Epics, if the character wears an epic or legendary item there.
    Epics,
}

/// Quests and expeditions share the thirst for adventure. The game has its own
/// setting for it, which can only change before any thirst is used that day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Prefer {
    /// Whatever is set in the game.
    Game,
    Quests,
    Expeditions,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Turn {
    #[default]
    Normal,
    /// Before all others, as long as the chance is good enough.
    First,
    Never,
}
/// What is special about one dungeon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DungeonRule {
    pub turn: Turn,
    /// Instead of the general one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_chance: Option<u8>,
}
pub fn dungeon_key(d: Dungeon) -> String {
    match d {
        Dungeon::Light(d) => format!("Light_{d:?}"),
        Dungeon::Shadow(d) => format!("Shadow_{d:?}"),
    }
}

/// All that can have a rule. The tower has settings of its own.
pub fn dungeon_keys() -> Vec<String> {
    let light = EnumMap::<LightDungeon, ()>::default();
    let shadow = EnumMap::<ShadowDungeon, ()>::default();
    (light.iter().filter(|(d, ())| *d != LightDungeon::Tower))
        .map(|(d, ())| Dungeon::Light(d))
        .chain(shadow.iter().map(|(d, ())| Dungeon::Shadow(d)))
        .map(dungeon_key)
        .collect()
}

/// The mount to rent. If it is too expensive right now, the next one below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ride {
    Cow,
    Horse,
    Tiger,
    Dragon,
}

/// What to buy next in the arena manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IdleStrategy {
    /// What pays for itself first.
    Payback,
    /// The building with the cheapest next milestone.
    Milestones,
}

/// How fast the players of the server are looked up, always one after the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    Gentle,
    Normal,
    Fast,
}
impl Speed {
    /// Look at no more than this many pages and players per hour.
    pub fn per_hour(self) -> u16 {
        match self {
            Speed::Gentle => 60,
            Speed::Normal => 300,
            Speed::Fast => 900,
        }
    }
    /// The shortest and longest pause in seconds. Never below the general one.
    pub fn pause(self, min: u64, max: u64) -> (u64, u64) {
        match self {
            Speed::Fast => (min, max.min(min + 1)),
            _ => (min, max),
        }
    }
}

/// When to start over in the arena manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IdleRule {
    Percent,
    Runes,
    Hours,
}

/// For which plain of the Hellevator the bot signs up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HellPlain {
    Highest,
    Fixed,
    /// Where most members of the guild are.
    Guild,
}

/// The smallest potion that is worth a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MinSize {
    Small,
    Medium,
    Large,
}
impl MinSize {
    pub fn accepts(self, size: PotionSize) -> bool {
        match self {
            MinSize::Small => true,
            MinSize::Medium => size >= PotionSize::Medium,
            MinSize::Large => size >= PotionSize::Large,
        }
    }
}

/// What the bot does with one kind of potion.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PotionRule {
    pub drink: bool,
    pub drink_from: MinSize,
    /// A larger one may take the place of a smaller one.
    pub replace: bool,
    pub buy: bool,
    pub buy_from: MinSize,
    /// 0 = no limit.
    pub max_price: u64,
    /// One costs at most this share of the silver.
    pub max_share: u8,
    /// This many are bought ahead.
    pub stock: u8,
    /// Sell what the bot would not drink.
    pub sell: bool,
}

impl PotionRule {
    fn new(on: bool) -> Self {
        Self {
            drink: on,
            drink_from: MinSize::Small,
            replace: true,
            buy: on,
            buy_from: MinSize::Small,
            max_price: 0,
            max_share: 50,
            stock: 0,
            sell: false,
        }
    }
}

impl Default for PotionRule {
    fn default() -> Self {
        Self::new(false)
    }
}

fn without_sizes<S: serde::Serializer>(rule: &PotionRule, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    let mut s = s.serialize_struct("PotionRule", 6)?;
    s.serialize_field("drink", &rule.drink)?;
    s.serialize_field("buy", &rule.buy)?;
    s.serialize_field("max_price", &rule.max_price)?;
    s.serialize_field("max_share", &rule.max_share)?;
    s.serialize_field("stock", &rule.stock)?;
    s.serialize_field("sell", &rule.sell)?;
    s.end()
}

/// By what a potion is for the class, so a copy fits every class.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Potions {
    pub main: PotionRule,
    pub constitution: PotionRule,
    /// Only exists in large, so its sizes are no choice and not in the file.
    #[serde(serialize_with = "without_sizes")]
    pub life: PotionRule,
    pub luck: PotionRule,
    /// The main attributes of other classes, see `Settings::attributes`.
    pub side1: PotionRule,
    pub side2: PotionRule,
}

impl Default for Potions {
    fn default() -> Self {
        let [on, off] = [true, false].map(PotionRule::new);
        Self {
            main: on.clone(),
            constitution: on.clone(),
            life: on,
            luck: off.clone(),
            side1: off.clone(),
            side2: off,
        }
    }
}

impl Potions {
    /// In the order in which they are worth a place.
    pub fn by_type(&self, class: Class) -> [(PotionType, &PotionRule); 6] {
        let [main, constitution, luck, side1, side2] = Settings::attributes(class).map(Into::into);
        [
            (main, &self.main),
            (constitution, &self.constitution),
            (PotionType::EternalLife, &self.life),
            (luck, &self.luck),
            (side1, &self.side1),
            (side2, &self.side2),
        ]
    }
    pub fn rule(&self, class: Class, typ: PotionType) -> &PotionRule {
        let all = self.by_type(class);
        all.into_iter()
            .find(|(t, _)| *t == typ)
            .map_or(&self.side2, |(_, rule)| rule)
    }
}

/// Which arena enemy comes first among those with a good chance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ArenaTarget {
    Safe,
    Honor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestRule {
    /// Whatever the goal of the character says.
    Goal,
    Xp,
    Gold,
    Short,
}

/// What to pick on the way of an expedition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PathPart {
    Target,
    Bounty,
    Chest,
    Heroism,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DungeonKind {
    Light,
    Shadow,
    Tower,
}

/// Which gem goes into a socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GemWish {
    /// By the worth of attributes on items.
    Best,
    Main,
    Constitution,
    Luck,
}

/// Which pet of a habitat gets the fruits.
/// How the bot chooses in the Legendary Dungeon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DungeonStyle {
    Fixed,
    /// The fixed rules, corrected by what earlier runs showed.
    Stats,
}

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

const PATH: [PathPart; 4] = [
    PathPart::Target,
    PathPart::Bounty,
    PathPart::Chest,
    PathPart::Heroism,
];
pub const TREATS: [HellevatorTreatType; 13] = {
    use HellevatorTreatType::*;
    [
        ChocolateChilliPepper,
        PeppermintChocolate,
        Electroshock,
        ChillIceCream,
        CracklingChewingGum,
        PeppermintChewingGum,
        BeerBiscuit,
        GingerBreadHeart,
        FortuneCookie,
        CannedSpinach,
        StoneBiscuit,
        OrganicGranolaBar,
        ChocolateGoldCoin,
    ]
};
const DUNGEONS: [DungeonKind; 3] = [DungeonKind::Light, DungeonKind::Shadow, DungeonKind::Tower];
const COMPANIONS: [CompanionClass; 3] = [
    CompanionClass::Warrior,
    CompanionClass::Mage,
    CompanionClass::Scout,
];
/// Trolls and keepers decide most fights, goblins come last.
const UNITS: [UnderworldUnitType; 3] = [
    UnderworldUnitType::Keeper,
    UnderworldUnitType::Troll,
    UnderworldUnitType::Goblin,
];
/// The defenders first.
const ARMY: [FortressUnitType; 3] = [
    FortressUnitType::Archer,
    FortressUnitType::Magician,
    FortressUnitType::Soldier,
];
pub const WEEK: [Weekday; 7] = {
    use Weekday::*;
    [Mon, Tue, Wed, Thu, Fri, Sat, Sun]
};
/// Best first. The thirsty wanderer (extra beer) and mario's beard only help
/// with mushrooms, so they come last.
pub const ENCHANTMENTS: [Enchantment; 9] = {
    use Enchantment::*;
    [
        SwordOfVengeance,
        ShadowOfTheCowboy,
        AdventurersArchaeologicalAura,
        TheGraveRobbersPrayer,
        UnholyAcquisitiveness,
        ManyFeetBoots,
        RobberBaronRitual,
        MariosBeard,
        ThirstyWanderer,
    ]
};
const HABITATS: [HabitatType; 5] = [
    HabitatType::Shadow,
    HabitatType::Light,
    HabitatType::Earth,
    HabitatType::Fire,
    HabitatType::Water,
];

/// Every feature has a switch. Switched off means nothing new is started, a
/// running quest or shift is still finished.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub goal: Goal,
    /// Takes part when the daemon plays.
    pub autoplay: bool,
    /// Running events come before all other areas.
    pub events_first: bool,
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
    /// Daily and event tasks: does what no other area would do.
    pub tasks: bool,
    pub tasks_daily: bool,
    pub tasks_event: bool,
    /// Take weapon or armor off for a fight and put them on again.
    pub tasks_gear: bool,
    pub tasks_min_chance: u8,
    /// Extra fights a day.
    pub tasks_fights: u8,
    /// Most gold for one task, in percent of what lies above the reserve.
    pub tasks_spend_pct: u8,
    pub quests: bool,
    pub expeditions: bool,
    /// Best first.
    pub expedition_loot: Vec<Loot>,
    /// Shorter waits are not worth an hourglass.
    pub glass_min_secs: u32,
    /// Never use the last ones.
    pub glass_reserve: u32,
    /// 0 = no limit.
    pub glass_per_day: u32,
    pub glass_quests: bool,
    pub glass_expeditions: bool,
    pub quest_rule: QuestRule,
    /// Follow `expedition_path` instead of the expected reward.
    pub expedition_by_list: bool,
    pub expedition_path: Vec<PathPart>,
    pub tavern_prefer: Prefer,
    /// Minutes of thirst for adventure the user wants to play without the bot.
    pub thirst_keep: u8,
    /// Balanced quests: weight of the experience in percent, gold gets the rest.
    pub quest_xp_share: u8,
    /// Quests with an item come first.
    pub quest_items: bool,
    /// City guard, once the thirst for adventure is used up.
    pub guard: bool,
    pub guard_hours: u8,
    pub guard_night: bool,
    /// New shifts by day start only between these hours. The same = always.
    pub guard_from: u8,
    pub guard_to: u8,
    /// Hours in which this character plays. The same = always.
    pub play_from: u8,
    pub play_to: u8,
    /// On other days nothing new is started.
    pub play_days: Vec<Weekday>,
    /// 0 = no limit.
    pub max_steps: u32,
    pub training: bool,
    /// Take care of the backpack.
    pub items: bool,
    pub equip_items: bool,
    pub sell_items: bool,
    /// So many places stay free. With fewer the backpack counts as nearly full.
    pub bag_free: u8,
    /// Until then spare items wait for the cauldron, the toilet and the blacksmith.
    pub bag_stock: bool,
    pub bag_release: Vec<Release>,
    pub buy_gear: bool,
    pub buy_potions: bool,
    pub drink_potions: bool,
    pub gems: bool,
    pub mount: bool,
    pub mount_best: Ride,
    /// Rent the same one again this many hours before the end.
    pub mount_renew_hours: u16,
    pub arena: bool,
    /// Fights per day, only the first ten give XP.
    pub arena_fights: u8,
    pub arena_target: ArenaTarget,
    pub arena_spare_guild: bool,
    /// Players or guilds the bot never attacks on its own.
    pub arena_spare: Vec<String>,
    /// Fights only between these hours. The same = always.
    pub arena_from: u8,
    pub arena_to: u8,
    pub dungeons: bool,
    pub dungeons_light: bool,
    pub dungeons_shadow: bool,
    pub tower: bool,
    pub tower_min_chance: u8,
    pub shadow_min_chance: u8,
    /// Follow `dungeon_order` instead of the best chance.
    pub dungeon_by_list: bool,
    pub dungeon_order: Vec<DungeonKind>,
    /// By `dungeon_key`, only those that differ from the rest.
    pub dungeon_rules: BTreeMap<String, DungeonRule>,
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
    /// The two main attributes of other classes, in the order strength,
    /// dexterity, intelligence. See `attributes`.
    pub train_side1: u8,
    pub train_side2: u8,
    /// 0 = no limit, the same for the next two.
    pub train_max_price: u64,
    /// Constitution comes first below this share of the main attribute.
    pub train_constitution_min: u16,
    /// No more luck from this value on.
    pub train_luck_max: u32,
    /// No more luck once the critical chance against an enemy of the same level
    /// is at its maximum.
    pub train_luck_crit: bool,
    pub train_main_max: u32,
    pub train_constitution_max: u32,
    pub potions: Potions,
    /// Fight only above this simulated chance, in percent.
    pub arena_min_chance: u8,
    pub dungeon_min_chance: u8,
    /// Prefer arena enemies who wear items missing in the scrapbook, as long as
    /// the chance stays above `scrapbook_min_chance`.
    pub scrapbook: bool,
    pub scrapbook_min_chance: u8,
    /// Read the Hall of Fame to find players with missing items.
    pub scrapbook_crawl: bool,
    pub scrapbook_speed: Speed,
    /// Fight these players instead of the three enemies of the arena.
    pub scrapbook_hunt: bool,
    /// Fights per day with them, also after `arena_fights` are done.
    pub scrapbook_fights: u8,
    /// The first ten fights, which give XP, may be used for it.
    pub scrapbook_xp_fights: bool,
    /// Stop when these parts are complete.
    pub scrapbook_parts: Vec<Part>,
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
    /// The pause counts for these too.
    pub dungeon_pause_shadow: bool,
    pub dungeon_pause_tower: bool,
    /// Worth of a point on items, in percent of a main attribute point.
    pub item_constitution: u8,
    pub item_luck: u8,
    pub item_armor: u8,
    pub item_side1: u8,
    pub item_side2: u8,
    pub item_damage: u8,
    /// Worth of a percent block chance, only for shields.
    pub item_block: u8,
    /// The bot changes nothing in these places.
    pub equip_skip: Vec<EquipmentSlot>,
    /// Change only if the new one is this many percent better.
    pub equip_min_gain: u8,
    /// Take off an item although it holds a precious gem.
    pub equip_over_gem: bool,
    /// The enchantment of the old item is lost.
    pub equip_over_enchant: bool,
    pub protect_legendary: bool,
    pub protect_enchanted: bool,
    pub never_sell: Vec<EquipmentSlot>,
    /// Keep what would be better for these companions.
    pub keep_for: Vec<CompanionClass>,
    /// Only what is this many percent better.
    pub keep_for_gain: u8,
    pub gem_weapon: GemWish,
    pub gem_rest: GemWish,
    pub shop_weapon: bool,
    pub shop_magic: bool,
    /// One offer costs at most this share of the silver.
    pub buy_max_share: u8,
    /// For gear, 0 = no limit.
    pub buy_max_price: u64,
    /// New gear must be this many percent better.
    pub buy_min_gain: u8,
    pub fortress: bool,
    /// Collect from this fill level on, in percent.
    pub fortress_collect: bool,
    pub fortress_collect_pct: u8,
    /// Collect the experience of the academy every so many hours, 0 = by fill level.
    pub fortress_academy_hours: u8,
    pub fortress_build: bool,
    /// The first one that can be built and paid wins.
    pub fortress_order: Vec<FortressBuildingType>,
    /// No higher than this level, 0 = no limit.
    #[serde(deserialize_with = "levels")]
    pub fortress_max: EnumMap<FortressBuildingType, u16>,
    pub fortress_gems: bool,
    /// Archers and mages, they defend.
    pub fortress_units: bool,
    pub fortress_soldiers: bool,
    pub fortress_unit_upgrades: bool,
    /// Needs the same resources as the buildings, so it is off at first.
    pub fortress_hall: bool,
    /// Everything but buildings leaves enough for the next building.
    pub fortress_save: bool,
    pub fortress_keep_wood: u64,
    pub fortress_keep_stone: u64,
    /// 0 = as many as the game allows.
    pub fortress_archers: u16,
    pub fortress_magicians: u16,
    pub fortress_soldiers_max: u16,
    /// Who is trained first.
    pub fortress_unit_order: Vec<FortressUnitType>,
    pub underworld: bool,
    pub underworld_collect_pct: u8,
    pub underworld_thirst: bool,
    /// Empty the time machine every so many hours, 0 = only when thirst is low.
    pub underworld_thirst_hours: u8,
    pub underworld_build: bool,
    pub underworld_order: Vec<UnderworldBuildingType>,
    #[serde(deserialize_with = "levels")]
    pub underworld_max: EnumMap<UnderworldBuildingType, u16>,
    pub underworld_units: bool,
    pub underworld_save: bool,
    pub underworld_lure: bool,
    pub underworld_lures: u8,
    /// The hero must be this many levels below the best unit.
    pub underworld_lure_below: u16,
    pub underworld_keep_souls: u64,
    pub underworld_unit_order: Vec<UnderworldUnitType>,
    pub pets: bool,
    pub pets_feed: bool,
    pub pets_focus: PetFocus,
    /// Fruits per pet and day.
    pub pets_fruits: u8,
    /// No more fruits from this level on, 0 = no limit.
    pub pets_feed_to: u16,
    /// Who is fed first.
    pub pets_order: Vec<HabitatType>,
    pub pets_explore: bool,
    pub pets_min_chance: u8,
    pub pets_arena: bool,
    /// Only takes part, never joins a guild.
    pub guild: bool,
    pub guild_defence: bool,
    pub guild_attack: bool,
    pub guild_portal: bool,
    pub guild_hydra: bool,
    pub witch: bool,
    pub witch_cauldron: bool,
    /// Throw in every kind of item while the Witches' Dance runs.
    pub witch_dance: bool,
    pub witch_enchant: bool,
    pub witch_epic_only: bool,
    /// 0 = no limit.
    pub witch_max_price: u64,
    pub witch_enchants: Vec<Enchantment>,
    pub toilet: bool,
    pub toilet_drop: bool,
    pub toilet_flush: bool,
    /// Arena manager.
    pub idle: bool,
    pub idle_strategy: IdleStrategy,
    /// Purchases per hour.
    pub idle_upgrades: u8,
    pub idle_sacrifice: bool,
    pub idle_sacrifice_rule: IdleRule,
    /// Sacrifice when the new runes are this many percent of the old ones.
    pub idle_sacrifice_pct: u16,
    pub idle_sacrifice_runes: u64,
    /// Hours since the last one.
    pub idle_sacrifice_hours: u16,
    pub hellevator: bool,
    pub hellevator_rewards: bool,
    /// Key cards to keep.
    pub hellevator_reserve: u32,
    pub hell_attack: bool,
    pub hell_attack_plain: HellPlain,
    pub hell_attack_fixed: u8,
    pub hellevator_treats: bool,
    /// Most key cards for one treat.
    pub hellevator_treat_price: u32,
    pub hellevator_treat_types: Vec<HellevatorTreatType>,
    pub world_boss: bool,
    pub world_boss_catapult: bool,
    pub world_boss_upgrades: bool,
    pub world_boss_ammo: bool,
    /// Catalysts to keep for the next catapult.
    pub world_boss_reserve: u32,
    pub legendary: bool,
    /// Below this share of hit points the bot runs from monsters.
    pub legendary_min_hp: u8,
    pub legendary_style: DungeonStyle,
}

/// The main switches. "Everything on" in the GUI means these.
pub const AREAS: [&str; 26] = [
    "rewards",
    "tasks",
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
pub const EXPERIMENTAL: [&str; 16] = [
    "tasks",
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
    // One switch became two.
    if let Some(on) = settings.remove("guild_battles") {
        for key in ["guild_defence", "guild_attack"] {
            settings.entry(key).or_insert(on.clone());
        }
    }
    // A number became a choice. Less than the default was meant to be careful.
    if let Some(n) = settings.remove("scrapbook_lookups") {
        if n.as_integer().is_some_and(|n| n < 60) {
            settings.entry("scrapbook_speed").or_insert("gentle".into());
        }
    }
    for (new, old) in [
        ("protect_legendary", "protect_epics"),
        ("shadow_min_chance", "dungeon_min_chance"),
    ] {
        if let Some(value) = settings.get(old).cloned() {
            settings.entry(new).or_insert(value);
        }
    }
    // One switch per attribute meant drinking and buying.
    let kinds =
        ["main", "constitution", "luck"].map(|k| (k, settings.remove(&format!("potion_{k}"))));
    if kinds.iter().any(|(_, on)| on.is_some()) && !settings.contains_key("potions") {
        let mut potions = toml::Table::new();
        for (kind, on) in kinds {
            let rule = PotionRule::new(on.and_then(|v| v.as_bool()).unwrap_or(kind != "luck"));
            if let Ok(rule) = toml::Value::try_from(rule) {
                potions.insert(kind.into(), rule);
            }
        }
        settings.insert("potions".into(), potions.into());
    }
    // The potion of eternal life once had sizes to choose from.
    if let Some(life) = settings
        .get_mut("potions")
        .and_then(|p| p.get_mut("life"))
        .and_then(toml::Value::as_table_mut)
    {
        for key in ["drink_from", "buy_from", "replace"] {
            life.remove(key);
        }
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
            events_first: true,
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
            tasks: true,
            tasks_daily: true,
            tasks_event: true,
            tasks_gear: true,
            tasks_min_chance: 80,
            tasks_fights: 20,
            tasks_spend_pct: 10,
            quests: true,
            expeditions: true,
            expedition_loot: Loot::ALL.to_vec(),
            glass_min_secs: 60,
            glass_reserve: 0,
            glass_per_day: 0,
            glass_quests: true,
            glass_expeditions: true,
            quest_rule: QuestRule::Goal,
            expedition_by_list: false,
            expedition_path: PATH.to_vec(),
            tavern_prefer: Prefer::Game,
            thirst_keep: 0,
            quest_xp_share: 50,
            quest_items: false,
            guard: true,
            guard_hours: 1,
            guard_night: true,
            guard_from: 0,
            guard_to: 0,
            play_from: 0,
            play_to: 0,
            play_days: WEEK.to_vec(),
            max_steps: 0,
            training: true,
            items: true,
            equip_items: true,
            sell_items: true,
            bag_free: 5,
            bag_stock: true,
            bag_release: vec![Release::Potions, Release::Gems, Release::Companions],
            buy_gear: true,
            buy_potions: true,
            drink_potions: true,
            gems: true,
            mount: true,
            mount_best: Ride::Horse,
            mount_renew_hours: 0,
            arena: true,
            arena_fights: 10,
            arena_target: ArenaTarget::Safe,
            arena_spare_guild: true,
            arena_spare: Vec::new(),
            arena_from: 0,
            arena_to: 0,
            dungeons: true,
            dungeons_light: true,
            dungeons_shadow: true,
            tower: true,
            tower_min_chance: 30,
            shadow_min_chance: 30,
            dungeon_by_list: false,
            dungeon_order: DUNGEONS.to_vec(),
            dungeon_rules: BTreeMap::new(),
            portal: true,
            use_glasses: true,
            buy_items: true,
            silver_reserve: 0,
            silver_reserve_pct: 50,
            train_main: 60,
            train_constitution: 30,
            train_luck: 10,
            train_side1: 0,
            train_side2: 0,
            train_max_price: 0,
            train_constitution_min: 0,
            train_luck_max: 0,
            train_luck_crit: true,
            train_main_max: 0,
            train_constitution_max: 0,
            potions: Potions::default(),
            arena_min_chance: 50,
            dungeon_min_chance: 30,
            scrapbook: true,
            scrapbook_min_chance: 75,
            scrapbook_crawl: true,
            scrapbook_speed: Speed::Normal,
            scrapbook_hunt: true,
            scrapbook_fights: 30,
            scrapbook_xp_fights: true,
            scrapbook_parts: PARTS.to_vec(),
            extract_gems: false,
            add_sockets: false,
            dismantle_items: false,
            dungeon_pause: false,
            dungeon_pause_from: 370,
            dungeon_pause_to: 470,
            dungeon_pause_shadow: true,
            dungeon_pause_tower: true,
            item_constitution: 70,
            item_luck: 35,
            item_armor: 10,
            item_side1: 0,
            item_side2: 0,
            item_damage: 100,
            item_block: 30,
            equip_skip: Vec::new(),
            equip_min_gain: 0,
            equip_over_gem: false,
            equip_over_enchant: true,
            protect_legendary: true,
            protect_enchanted: false,
            never_sell: Vec::new(),
            keep_for: COMPANIONS.to_vec(),
            keep_for_gain: 0,
            gem_weapon: GemWish::Best,
            gem_rest: GemWish::Best,
            shop_weapon: true,
            shop_magic: true,
            buy_max_share: 50,
            buy_max_price: 0,
            buy_min_gain: 5,
            fortress: true,
            fortress_collect: true,
            fortress_collect_pct: 50,
            fortress_academy_hours: 2,
            fortress_build: true,
            fortress_order: FORTRESS_ORDER.to_vec(),
            fortress_max: EnumMap::default(),
            fortress_gems: true,
            fortress_units: true,
            fortress_soldiers: false,
            fortress_unit_upgrades: true,
            fortress_hall: false,
            fortress_save: true,
            fortress_keep_wood: 0,
            fortress_keep_stone: 0,
            fortress_archers: 0,
            fortress_magicians: 0,
            fortress_soldiers_max: 0,
            fortress_unit_order: ARMY.to_vec(),
            underworld: true,
            underworld_collect_pct: 50,
            underworld_thirst: true,
            underworld_thirst_hours: 2,
            underworld_build: true,
            underworld_order: UNDERWORLD_ORDER.to_vec(),
            underworld_max: EnumMap::default(),
            underworld_units: true,
            underworld_save: true,
            underworld_lure: true,
            underworld_lures: 5,
            underworld_lure_below: 0,
            underworld_keep_souls: 0,
            underworld_unit_order: UNITS.to_vec(),
            pets: true,
            pets_feed: true,
            pets_focus: PetFocus::Strongest,
            pets_fruits: 3,
            pets_feed_to: 0,
            pets_order: HABITATS.to_vec(),
            pets_explore: true,
            pets_min_chance: 40,
            pets_arena: true,
            guild: true,
            guild_defence: true,
            guild_attack: true,
            guild_portal: true,
            guild_hydra: true,
            witch: true,
            witch_cauldron: true,
            witch_dance: true,
            witch_enchant: true,
            witch_epic_only: true,
            witch_max_price: 0,
            witch_enchants: ENCHANTMENTS.to_vec(),
            toilet: true,
            toilet_drop: true,
            toilet_flush: true,
            idle: true,
            idle_strategy: IdleStrategy::Payback,
            idle_upgrades: 10,
            idle_sacrifice: false,
            idle_sacrifice_rule: IdleRule::Percent,
            idle_sacrifice_pct: 100,
            idle_sacrifice_runes: 100,
            idle_sacrifice_hours: 24,
            hellevator: true,
            hellevator_rewards: true,
            hellevator_reserve: 0,
            hell_attack: true,
            hell_attack_plain: HellPlain::Highest,
            hell_attack_fixed: 1,
            hellevator_treats: false,
            hellevator_treat_price: 3,
            hellevator_treat_types: TREATS.to_vec(),
            world_boss: true,
            world_boss_catapult: true,
            world_boss_upgrades: true,
            world_boss_ammo: true,
            world_boss_reserve: 10,
            legendary: true,
            legendary_min_hp: 40,
            legendary_style: DungeonStyle::Fixed,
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
            item_armor: profile(class).armor,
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
            + u32::from(self.train_luck)
            + u32::from(self.train_side1)
            + u32::from(self.train_side2);
        ensure!(sum == 100, "training shares must add up to 100, not {sum}");
        ensure!(
            [
                self.arena_min_chance,
                self.tasks_min_chance,
                self.tasks_spend_pct,
                self.dungeon_min_chance,
                self.scrapbook_min_chance,
                self.tower_min_chance,
                self.pets_min_chance,
                self.silver_reserve_pct,
                self.shadow_min_chance,
                self.equip_min_gain,
                self.buy_min_gain,
                self.item_constitution,
                self.item_luck,
                self.item_armor,
                self.item_side1,
                self.item_side2,
                self.item_damage,
                self.item_block,
                self.keep_for_gain,
                self.quest_xp_share,
                self.thirst_keep,
            ]
            .iter()
            .all(|c| *c <= 100),
            "chances and shares must be 0-100"
        );
        let known = dungeon_keys();
        for (name, rule) in &self.dungeon_rules {
            ensure!(known.contains(name), "there is no dungeon {name}");
            ensure!(
                rule.min_chance.is_none_or(|c| c <= 100),
                "the chance for {name} must be 0-100"
            );
        }
        ensure!(
            self.dungeon_pause_from < self.dungeon_pause_to,
            "the dungeon pause must end after it starts"
        );
        ensure!(
            (1..=20).contains(&self.bag_free),
            "the free places in the backpack must be 1-20"
        );
        ensure!(self.arena_fights <= 100, "arena fights must be 0-100");
        ensure!(self.tasks_fights <= 50, "fights for tasks must be 0-50");
        ensure!(
            self.scrapbook_fights <= 100,
            "fights for the scrapbook must be 0-100"
        );
        ensure!(
            [
                self.guard_from,
                self.guard_to,
                self.play_from,
                self.play_to,
                self.arena_from,
                self.arena_to,
            ]
            .iter()
            .all(|h| *h < 24),
            "hours must be 0-23"
        );
        ensure!(
            self.mount_renew_hours <= 336,
            "a mount can be rented again 0-336 hours before the end"
        );
        ensure!(
            self.hell_attack_fixed > 0 && (1..=15).contains(&self.hellevator_treat_price),
            "plains start at 1 and a treat may cost 1-15 key cards"
        );
        for (_, rule) in self.potions.by_type(Class::Warrior) {
            ensure!(rule.stock <= 10, "the potion stock must be 0-10");
            ensure!(
                (1..=100).contains(&rule.max_share),
                "the price share of a potion must be 1-100"
            );
        }
        ensure!(
            self.train_constitution_min <= 300,
            "the constitution must be 0-300 percent of the main attribute"
        );
        ensure!(
            self.underworld_lures <= 5 && (1..=3).contains(&self.pets_fruits),
            "5 lures and 1-3 fruits per pet are the most a day"
        );
        ensure!(
            self.fortress_academy_hours <= 24 && self.underworld_thirst_hours <= 24,
            "the hours between two collections must be 0-24"
        );
        ensure!(
            (1..=10).contains(&self.guard_hours),
            "city guard hours must be 1-10"
        );
        ensure!(
            [
                self.fortress_collect_pct,
                self.underworld_collect_pct,
                self.legendary_min_hp,
                self.buy_max_share,
            ]
            .iter()
            .all(|c| (1..=100).contains(c)),
            "fill levels, hit points and the price share must be 1-100"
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
            (20..=1_000_000_000_000).contains(&self.idle_sacrifice_runes)
                && (1..=720).contains(&self.idle_sacrifice_hours),
            "the sacrifice needs at least 20 runes and 1-720 hours"
        );
        ensure!(
            complete(&self.fortress_order, &FORTRESS_ORDER)
                && complete(&self.underworld_order, &UNDERWORLD_ORDER),
            "the building order must name every building once"
        );
        ensure!(
            complete(&self.expedition_path, &PATH)
                && complete(&self.dungeon_order, &DUNGEONS)
                && complete(&self.underworld_unit_order, &UNITS)
                && complete(&self.fortress_unit_order, &ARMY)
                && complete(&self.pets_order, &HABITATS),
            "a sorted list must name everything once"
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

    /// Main, constitution, luck and the two attributes other classes fight with.
    pub fn attributes(class: Class) -> [AttributeType; 5] {
        use AttributeType::*;
        let main = profile(class).main;
        let [a, b] = match main {
            Strength => [Dexterity, Intelligence],
            Dexterity => [Strength, Intelligence],
            _ => [Strength, Dexterity],
        };
        [main, Constitution, Luck, a, b]
    }

    /// Whether this character plays at this hour.
    pub fn is_awake(&self, hour: u32) -> bool {
        within(self.play_from, self.play_to, hour)
    }
    pub fn may_guard(&self, hour: u32) -> bool {
        within(self.guard_from, self.guard_to, hour)
    }
    pub fn may_fight(&self, hour: u32) -> bool {
        within(self.arena_from, self.arena_to, hour)
    }
    /// Whether the user wants this player or guild left alone.
    pub fn spares(&self, player: &str, guild: Option<&str>) -> bool {
        let is = |x: &str, name: &str| x.trim().to_lowercase() == name.to_lowercase();
        self.arena_spare
            .iter()
            .any(|x| is(x, player) || guild.is_some_and(|g| is(x, g)))
    }
    pub fn dungeon_rule(&self, d: Dungeon) -> DungeonRule {
        let rule = self.dungeon_rules.get(&dungeon_key(d));
        rule.copied().unwrap_or_default()
    }
}

/// `from` to `to`, also over midnight. The same hour means always.
fn within(from: u8, to: u8, hour: u32) -> bool {
    let (from, to) = (u32::from(from), u32::from(to));
    match from.cmp(&to) {
        std::cmp::Ordering::Equal => true,
        std::cmp::Ordering::Less => (from..to).contains(&hour),
        std::cmp::Ordering::Greater => hour >= from || hour < to,
    }
}

/// A file may name only some of the buildings.
fn levels<'de, D, K>(d: D) -> Result<EnumMap<K, u16>, D::Error>
where
    D: serde::Deserializer<'de>,
    K: Enum + Copy + Deserialize<'de>,
    K::Array<u16>: Clone,
{
    let list = d.deserialize_map(Pairs(std::marker::PhantomData))?;
    let mut all = EnumMap::default();
    for (key, level) in list {
        all[key] = level;
    }
    Ok(all)
}
struct Pairs<K>(std::marker::PhantomData<K>);
impl<'de, K: Deserialize<'de>> serde::de::Visitor<'de> for Pairs<K> {
    type Value = Vec<(K, u16)>;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a level for each building")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Self::Value, A::Error> {
        let mut list = Vec::new();
        while let Some(pair) = m.next_entry()? {
            list.push(pair);
        }
        Ok(list)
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
            // Mounts for mushrooms were a choice of their own.
            let paid = file
                .get_mut("mushrooms")
                .and_then(toml::Value::as_table_mut)
                .and_then(|m| m.remove("mount"));
            if let Some(toml::Value::Table(settings)) = file.get_mut("settings") {
                migrate(settings);
                if let Some(mount) = paid.filter(|m| m.as_str() != Some("no")) {
                    settings.insert("mount_best".into(), mount);
                }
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
                // Who plays is no matter of taste, so a copy never starts anybody.
                Some(f) => CharacterFile {
                    settings: Settings {
                        autoplay: f.settings.autoplay,
                        ..s.clone()
                    },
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
            let on: Vec<_> = s
                .potions
                .by_type(class)
                .into_iter()
                .filter(|(_, r)| r.drink && r.buy)
                .map(|(t, _)| t)
                .collect();
            let main = PotionType::from(class.main_attribute());
            let want = [main, PotionType::Constitution, PotionType::EternalLife];
            assert_eq!(on, want, "{class:?}");
            let mut all = Settings::attributes(class).to_vec();
            all.dedup();
            assert_eq!(all.len(), 5);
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
        b.settings.autoplay = true;
        store.save_character("b", &b).unwrap();
        store.apply(&["b".into(), "new".into()], "one", &s).unwrap();
        let b = store.character("b").unwrap().unwrap();
        // Mushrooms are never part of a copy, in either direction.
        let new = store.character("new").unwrap().unwrap();
        assert_eq!((b.mushrooms.beer, new.mushrooms.beer), (3, 0));
        assert!(b.settings.autoplay);
        let copied = Settings {
            autoplay: false,
            ..b.settings.clone()
        };
        assert_eq!((b.account.as_str(), &copied), ("two", &s));
        assert_eq!(store.character("new").unwrap().unwrap().account, "one");
        assert_ne!(store.character("a").unwrap().unwrap().settings, s);
        fs::remove_dir_all(&store.root).unwrap();
    }

    #[test]
    fn copied_settings_adapt_to_the_class() {
        let mut s = Settings::builtin(Class::Warrior);
        s.potions.main.stock = 3;
        s.potions.side1.drink = true;
        let of = |class, typ| s.potions.rule(class, typ);
        use PotionType::*;
        assert_eq!(of(Class::Warrior, Strength).stock, 3);
        assert_eq!(of(Class::Mage, Intelligence).stock, 3);
        assert!(of(Class::Warrior, Dexterity).drink && of(Class::Mage, Strength).drink);
        assert!(!of(Class::Mage, Dexterity).drink && of(Class::Mage, EternalLife).drink);
    }

    #[test]
    fn hours_can_go_over_midnight() {
        let at = |from, to, h| within(from, to, h);
        assert!(at(0, 0, 13) && at(8, 12, 8) && !at(8, 12, 12));
        assert!(at(22, 6, 23) && at(22, 6, 5) && !at(22, 6, 6));
    }

    #[test]
    fn renamed_settings_of_old_files_keep_their_meaning() {
        let mut file: toml::Table = "guild_battles = false\nprotect_epics = false\n\
            dungeon_min_chance = 80\npotion_main = false\npotion_luck = true\n\
            scrapbook_lookups = 20"
            .parse()
            .unwrap();
        migrate(&mut file);
        let s: Settings = file.try_into().unwrap();
        s.check().unwrap();
        assert!(!s.guild_defence && !s.guild_attack && !s.protect_legendary);
        assert_eq!(s.scrapbook_speed, Speed::Gentle);
        let p = &s.potions;
        assert!(s.shadow_min_chance == 80 && !p.main.drink && !p.main.buy);
        assert!(p.luck.drink && p.constitution.buy && p.life.drink && !p.side1.drink);
        // A file of today stays what it is.
        let mut now = toml::Table::try_from(&s).unwrap();
        migrate(&mut now);
        assert_eq!(now.try_into::<Settings>().unwrap(), s);
    }

    #[test]
    fn the_potion_of_eternal_life_has_no_sizes() {
        let mut file: toml::Table = "[potions.life]\ndrink = true\ndrink_from = \"medium\"\n\
            replace = false\nbuy = false\nbuy_from = \"small\"\nstock = 2"
            .parse()
            .unwrap();
        migrate(&mut file);
        let s: Settings = file.try_into().unwrap();
        let life = &s.potions.life;
        assert!(life.drink && !life.buy && life.stock == 2);
        assert_eq!(life.drink_from, MinSize::Small);
        let now = toml::Table::try_from(&s).unwrap();
        let sizes = |kind: &str| now["potions"][kind].get("buy_from").is_some();
        assert!(sizes("main") && !sizes("life"));
        assert_eq!(now.try_into::<Settings>().unwrap(), s);
    }

    #[test]
    fn the_old_choice_of_a_mushroom_mount_is_kept() {
        let store = temp_store("ride");
        let path = store.character_path("x");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (old, want) in [("no", Ride::Cow), ("tiger", Ride::Tiger)] {
            let file = format!(
                "account = \"a\"\n[settings]\nmount_best = \"cow\"\n[mushrooms]\nmount = \"{old}\"\n"
            );
            fs::write(&path, file).unwrap();
            let f = store.character("x").unwrap().unwrap();
            assert_eq!(f.settings.mount_best, want);
        }
        fs::remove_dir_all(&store.root).unwrap();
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
            r#"{"arena_fights": 101}"#,
            r#"{"play_from": 24}"#,
            r#"{"hell_attack_fixed": 0}"#,
            r#"{"hellevator_treat_price": 16}"#,
            r#"{"train_side1": 5}"#,
            r#"{"pets_fruits": 0}"#,
            r#"{"buy_max_share": 0}"#,
            r#"{"never_sell": ["Pocket"]}"#,
            r#"{"bag_free": 0}"#,
            r#"{"bag_release": ["legendary"]}"#,
            r#"{"dungeon_order": ["tower"]}"#,
            r#"{"potions": {"main": {"drink_from": "huge"}}}"#,
            r#"{"potions": {"luck": {"stock": 11}}}"#,
            r#"{"potions": {"luck": {"max_share": 0}}}"#,
            r#"{"potions": {"beer": {}}}"#,
            r#"{"guard_hours": 0}"#,
            r#"{"guard_hours": 11}"#,
            r#"{"silver_reserve": "much"}"#,
            r#"{"dungeon_pause_from": 480}"#,
            r#"{"goal": "fun"}"#,
            r#"{"mount_best": "griffin"}"#,
            r#"{"order": ["Arena", "Arena"]}"#,
            r#"{"fortress_order": ["Quarry"]}"#,
            r#"{"idle_upgrades": 61}"#,
            r#"{"fortress_collect_pct": 0}"#,
            r#"{"fortress_academy_hours": 25}"#,
            r#"{"underworld_thirst_hours": 25}"#,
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

    #[test]
    fn details_survive_the_file_and_mistakes_are_found() {
        let d = Dungeon::Shadow(ShadowDungeon::Hell);
        let mut s = Settings::builtin(Class::Warrior);
        let rule = DungeonRule {
            turn: Turn::First,
            min_chance: Some(70),
        };
        s.dungeon_rules.insert(dungeon_key(d), rule);
        s.fortress_max[FortressBuildingType::Wall] = 5;
        s.play_days = vec![Weekday::Sat, Weekday::Sun];
        s.arena_spare = vec![" Friend ".into(), "My Guild".into()];
        s.check().unwrap();
        let text = toml::to_string(&s).unwrap();
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), s);
        assert_eq!(s.dungeon_rule(d), rule);
        assert!(s.spares("friend", None) && s.spares("x", Some("my guild")));
        assert!(!s.spares("other", Some("another")));
        // A file may name only one building.
        let part: Settings = toml::from_str("[fortress_max]\nWall = 3").unwrap();
        assert_eq!(part.fortress_max[FortressBuildingType::Wall], 3);
        assert_eq!(part.fortress_max[FortressBuildingType::Quarry], 0);
        s.dungeon_rules.insert("Light_Nowhere".into(), rule);
        assert!(s.check().is_err());
        // Low limits of a class make armor worth less.
        let armor = |c| Settings::builtin(c).item_armor;
        assert!(armor(Class::Warrior) > armor(Class::Mage));
    }
}
