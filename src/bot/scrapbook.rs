//! Fills the scrapbook. Whoever wins against a player gets what that player
//! wears. So this slowly reads the Hall of Fame, remembers who wears what and
//! names the players with the most missing items. The fights are in `arena`.
use super::{act, nothing, Decision, Memory};
use crate::{config::Config, settings::Settings};
use chrono::{DateTime, Duration, Local, NaiveDate};
use enum_map::EnumMap;
use serde::{Deserialize, Serialize};
use sf_api::{
    command::{AttributeType, Command},
    gamestate::{
        character::Class,
        items::{Equipment, EquipmentSlot, Item},
        social::OtherPlayer,
        unlockables::{EquipmentIdent, ScrapBook},
        GameState,
    },
    simulate::{
        simulate_battle, DamageRange, Fighter, PlayerFighterSquad, UpgradeableFighter, Weapon,
    },
};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
};

/// The scrapbook is not available before this level.
pub const LEVEL: u16 = 10;
const PER_PAGE: usize = 51;
/// Nobody changes all items within a week.
const FRESH_DAYS: i64 = 7;
/// A new round through the whole list starts after this time.
const ROUND_DAYS: i64 = 14;
/// Nobody needs a longer list of opponents.
const LIST: usize = 60;
/// So many of the best players get a simulated fight, to find enough for the list.
const CANDIDATES: usize = 300;
/// An opponent is good from this many missing items on.
pub const GOOD: usize = 3;
/// Count the good opponents again after so many lookups.
pub const COUNT_EVERY: usize = 20;
/// Entries nobody looked at for so long are dropped.
const KEEP_DAYS: i64 = 60;

/// Groups for the goal and the progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    Weapons,
    Shields,
    Armor,
    Jewelry,
}
pub const PARTS: [Part; 4] = [Part::Weapons, Part::Shields, Part::Armor, Part::Jewelry];
impl Part {
    fn of(slot: EquipmentSlot) -> Self {
        use EquipmentSlot as S;
        match slot {
            S::Weapon => Part::Weapons,
            S::Shield => Part::Shields,
            S::Amulet | S::Ring | S::Talisman => Part::Jewelry,
            _ => Part::Armor,
        }
    }
}

/// Every item of the scrapbook: 1272 normal ones and 498 epics. Taken from
/// complete books, sf-api reads reserved places too. Legendary items (model 100
/// and up) have no place in it.
static ALL: LazyLock<Vec<EquipmentIdent>> = LazyLock::new(|| {
    use EquipmentSlot as S;
    let mut all = Vec::new();
    let mut add = |class: Option<Class>, typ: S, models: u16, colors: u8| {
        for model_id in 1..=models {
            all.extend((1..=colors).map(|color| EquipmentIdent {
                class,
                typ,
                model_id,
                color,
            }));
        }
        // Two places of the armor are empty.
        let gap = class.is_some() && !matches!(typ, S::Weapon | S::Shield);
        for model_id in (50..74).filter(|m| !(gap && matches!(m, 59 | 60))) {
            all.push(EquipmentIdent {
                class,
                typ,
                model_id,
                color: 1,
            });
        }
    };
    add(None, S::Amulet, 21, 5);
    add(None, S::Ring, 16, 5);
    add(None, S::Talisman, 37, 1);
    for class in [Class::Warrior, Class::Mage, Class::Scout] {
        let weapons = if class == Class::Warrior { 30 } else { 10 };
        add(Some(class), S::Weapon, weapons, 5);
        if class == Class::Warrior {
            add(Some(class), S::Shield, 10, 5);
        }
        for slot in [S::BreastPlate, S::FootWear, S::Gloves, S::Hat, S::Belt] {
            add(Some(class), slot, 10, 5);
        }
    }
    all
});
static NUMBER: LazyLock<HashMap<EquipmentIdent, u16>> = LazyLock::new(|| {
    ALL.iter()
        .enumerate()
        .map(|(n, i)| (*i, n as u16))
        .collect()
});

/// The worn items that have a place in the book, by their number.
fn numbers(worn: &Equipment) -> Vec<u16> {
    worn.0
        .values()
        .flatten()
        .filter_map(Item::equipment_ident)
        .filter_map(|i| NUMBER.get(&i).copied())
        .collect()
}

/// Which items are still wanted.
pub struct Wanted(Vec<bool>);
impl Wanted {
    pub fn new(book: &ScrapBook, parts: &[Part]) -> Self {
        let wanted = |i: &EquipmentIdent| {
            (parts.is_empty() || parts.contains(&Part::of(i.typ))) && !book.items.contains(i)
        };
        Self(ALL.iter().map(wanted).collect())
    }
    pub fn none_left(&self) -> bool {
        !self.0.contains(&true)
    }
    fn count(&self, items: &[u16]) -> usize {
        let one = |n: &&u16| self.0.get(usize::from(**n)) == Some(&true);
        items.iter().filter(one).count()
    }
    pub fn worn_by(&self, p: &OtherPlayer) -> usize {
        self.count(&numbers(&p.equipment))
    }
}

/// Found and total per class and slot, for the GUI.
pub fn progress(book: &ScrapBook) -> Vec<(Part, Option<Class>, EquipmentSlot, usize, usize)> {
    let mut rows: Vec<(Part, Option<Class>, EquipmentSlot, usize, usize)> = Vec::new();
    for i in ALL.iter() {
        let pos = rows.iter().position(|r| r.1 == i.class && r.2 == i.typ);
        let pos = pos.unwrap_or_else(|| {
            rows.push((Part::of(i.typ), i.class, i.typ, 0, 0));
            rows.len() - 1
        });
        rows[pos].3 += usize::from(book.items.contains(i));
        rows[pos].4 += 1;
    }
    rows
}

/// What a fight simulation needs to know. Runes and enchantments are left out,
/// the bot looks again before it really fights.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Seen {
    pub level: u16,
    pub class: Class,
    #[serde(default)]
    pub guild: Option<String>,
    day: NaiveDate,
    items: Vec<u16>,
    attributes: EnumMap<AttributeType, u32>,
    health: f64,
    armor: u32,
    weapon: Option<(f64, f64)>,
    second: Option<(f64, f64)>,
}
impl Seen {
    fn new(p: &OtherPlayer, day: NaiveDate) -> Self {
        let f = Fighter::from(&UpgradeableFighter::from_other(p));
        let range = |w: &Option<Weapon>| w.as_ref().map(|w| (w.damage.min, w.damage.max));
        Self {
            level: p.level,
            class: p.class,
            guild: p.guild.clone(),
            day,
            items: numbers(&p.equipment),
            attributes: f.attributes,
            health: f.max_health,
            armor: f.armor,
            weapon: range(&f.first_weapon),
            second: range(&f.second_weapon),
        }
    }
    fn fighter(&self) -> Fighter {
        let weapon = |w: Option<(f64, f64)>| {
            w.map(|(min, max)| Weapon {
                rune_value: 0,
                rune_type: None,
                damage: DamageRange { min, max },
            })
        };
        Fighter {
            ident: Default::default(),
            name: "".into(),
            class: self.class,
            level: self.level,
            attributes: self.attributes,
            max_health: self.health,
            armor: self.armor,
            first_weapon: weapon(self.weapon),
            second_weapon: weapon(self.second),
            has_reaction_enchant: false,
            crit_dmg_multi: 2.0,
            resistances: EnumMap::default(),
            portal_dmg_bonus: 0.0,
            is_companion: false,
            gladiator_lvl: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Target {
    pub name: String,
    pub level: u16,
    pub class: Class,
    pub missing: usize,
    /// 0 to 1.
    pub chance: f64,
    pub day: NaiveDate,
}

/// The last page read in one direction and the way to the next.
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
struct Side {
    last: usize,
    step: usize,
}

/// The search stops with so many good opponents, two days of fights.
pub fn enough(play: &Settings) -> usize {
    (2 * usize::from(play.scrapbook_fights)).clamp(20, LIST)
}

/// The players of one server. All characters there share it.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Cache {
    /// The page the round began with, and how far it got down and up from there.
    first: usize,
    sides: Option<[Side; 2]>,
    pub pages_done: usize,
    pub players_total: u32,
    round: Option<DateTime<Local>>,
    pub changed: Option<DateTime<Local>>,
    /// Names and levels still to look up.
    pub queue: VecDeque<(String, u16)>,
    pub players: BTreeMap<String, Seen>,
}

/// What was asked on one server, by all characters together.
#[derive(Debug, Default)]
pub struct Asked {
    pub lookups: VecDeque<DateTime<Local>>,
    pub no_lookups_until: Option<DateTime<Local>>,
}
/// Only who holds this looks up players and writes the list of the server. So
/// the limit per hour counts for the server, and nobody overwrites the others.
pub type Search = tokio::sync::OwnedMutexGuard<Asked>;

/// None while another character has it.
pub fn search(host: &str) -> Option<Search> {
    type Servers = BTreeMap<String, Arc<tokio::sync::Mutex<Asked>>>;
    static ALL: Mutex<Servers> = Mutex::new(Servers::new());
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let server = all.entry(host.into()).or_default().clone();
    server.try_lock_owned().ok()
}

/// Players up to this level may be weak enough. The simulation decides.
pub fn reach(level: u16) -> u16 {
    level + level / 10 + 1
}

fn path(host: &str) -> PathBuf {
    PathBuf::from("state/players").join(format!("{host}.json"))
}

impl Cache {
    /// A broken or missing file only costs time.
    pub fn load(host: &str) -> Self {
        fs::read_to_string(path(host))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }
    pub fn save(&self, host: &str) -> std::io::Result<()> {
        let file = path(host);
        fs::create_dir_all("state/players")?;
        let tmp = file.with_extension("tmp");
        fs::write(&tmp, serde_json::to_string(self)?)?;
        fs::rename(tmp, file)
    }

    pub fn pages(&self) -> usize {
        (self.players_total as usize).div_ceil(PER_PAGE)
    }
    /// The next page of this round, outward from the first. The nearer side goes
    /// first, so a side full of stronger players with its long steps comes last.
    /// None if the whole list is through.
    fn page(&self) -> Option<usize> {
        let [down, up] = self.sides?;
        let below = Some(down.last + down.step).filter(|p| *p < self.pages());
        let above = (up.last > 0).then(|| up.last.saturating_sub(up.step));
        let sides = [below, above].into_iter().flatten();
        sides.min_by_key(|p| p.abs_diff(self.first))
    }

    /// The next thing to look up for a character of this level and rank.
    fn next(&self, level: u16, rank: u32, now: DateTime<Local>) -> Option<Command> {
        if let Some((name, _)) = self.queue.iter().find(|(_, l)| *l <= reach(level)) {
            return Some(Command::ViewPlayer {
                ident: name.clone(),
            });
        }
        if self.sides.is_none() {
            // The own neighbours first, they are the easiest to beat.
            let page = (rank.max(1) as usize - 1) / PER_PAGE;
            return Some(Command::HallOfFamePage { page });
        }
        if let Some(page) = self.page() {
            return Some(Command::HallOfFamePage { page });
        }
        let old = self
            .round
            .is_some_and(|t| now - t > Duration::days(ROUND_DAYS));
        old.then(|| Command::HallOfFamePage {
            page: (rank.max(1) as usize - 1) / PER_PAGE,
        })
    }

    /// Takes in what a command showed. True if there was something to learn.
    pub fn learn(&mut self, cmd: &Command, gs: &GameState, now: DateTime<Local>) -> bool {
        let day = now.date_naive();
        match cmd {
            Command::HallOfFamePage { page } => {
                if self.page().is_none() {
                    (self.first, self.pages_done, self.round) = (*page, 0, Some(now));
                    let side = Side {
                        last: *page,
                        step: 1,
                    };
                    self.sides = Some([side; 2]);
                    self.players
                        .retain(|_, s| day - s.day < Duration::days(KEEP_DAYS));
                }
                self.pages_done += 1;
                self.players_total = gs.hall_of_fames.players_total;
                // A big server has a million players, most of them out of reach.
                // Pages without anyone to beat are passed in longer and longer steps.
                let most = u32::from(reach(gs.character.level));
                let some = gs.hall_of_fames.players.iter().any(|p| p.level <= most);
                let first = self.first;
                for (n, side) in self.sides.iter_mut().flatten().enumerate() {
                    if *page == first || (n == 0) == (*page > first) {
                        side.last = *page;
                        side.step = if some { 1 } else { (side.step * 2).min(512) };
                    }
                }
                let waiting: HashSet<_> = self.queue.iter().map(|(n, _)| n.clone()).collect();
                for p in &gs.hall_of_fames.players {
                    let known = self
                        .players
                        .get(&p.name)
                        .is_some_and(|s| day - s.day < Duration::days(FRESH_DAYS));
                    // A name of digits would be taken for the id of someone else.
                    let odd = p.name.parse::<u32>().is_ok() || p.name.is_empty();
                    if !known && !odd && p.name != gs.character.name && !waiting.contains(&p.name) {
                        let level = u16::try_from(p.level).unwrap_or(u16::MAX);
                        self.queue.push_back((p.name.clone(), level));
                    }
                }
            }
            Command::ViewPlayer { ident } => {
                self.forget(ident);
                let found = match ident.parse() {
                    Ok(id) => gs.lookup.lookup_pid(id),
                    Err(_) => gs.lookup.lookup_name(ident),
                };
                let Some(p) = found else { return true };
                self.players.insert(p.name.clone(), Seen::new(p, day));
            }
            _ => return false,
        }
        self.changed = Some(now);
        true
    }
    /// Someone who is gone must not block the queue.
    pub fn forget(&mut self, name: &str) {
        self.queue.retain(|(n, _)| n != name);
    }

    /// Known players this character may beat, and how many wait to be looked up.
    pub fn in_reach(&self, level: u16) -> (usize, usize) {
        let most = reach(level);
        let known = self.players.values().filter(|s| s.level <= most).count();
        let waiting = self.queue.iter().filter(|(_, l)| *l <= most).count();
        (known, waiting)
    }
    /// How many are worth a fight.
    pub fn good(&self, gs: &GameState, play: &Settings, skip: &HashSet<String>) -> usize {
        let list = self.targets(gs, play, skip, false);
        list.iter().filter(|t| t.missing >= GOOD).count()
    }

    /// The best players to fight, most missing items first. Only those with a
    /// good enough chance, unless `all`.
    pub fn targets(
        &self,
        gs: &GameState,
        play: &Settings,
        skip: &HashSet<String>,
        all: bool,
    ) -> Vec<Target> {
        let Some(book) = &gs.character.scrapbook else {
            return Vec::new();
        };
        let wanted = Wanted::new(book, &play.scrapbook_parts);
        let ours = gs.guild.as_ref().map(|g| &g.name);
        let mut list: Vec<_> = self
            .players
            .iter()
            .filter(|(name, s)| {
                s.level <= reach(gs.character.level)
                    && **name != gs.character.name
                    && !skip.contains(*name)
                    && !(play.arena_spare_guild && s.guild.is_some() && s.guild.as_ref() == ours)
                    && !play.spares(name, s.guild.as_deref())
            })
            .map(|(name, s)| (wanted.count(&s.items), name, s))
            .filter(|(n, ..)| *n > 0)
            .collect();
        list.sort_by_key(|(n, _, s)| (std::cmp::Reverse(*n), s.level));
        let me = [Fighter::from(&PlayerFighterSquad::new(gs).character)];
        let limit = f64::from(play.scrapbook_min_chance) / 100.0;
        let (mut yes, mut no) = (Vec::new(), Vec::new());
        for (missing, name, s) in list.into_iter().take(CANDIDATES) {
            let chance = simulate_battle(&me, &[s.fighter()], 200, true).win_ratio;
            let t = Target {
                name: name.clone(),
                level: s.level,
                class: s.class,
                missing,
                chance,
                day: s.day,
            };
            if chance >= limit { &mut yes } else { &mut no }.push(t);
            if yes.len() == LIST {
                break;
            }
        }
        // Who can be beaten comes first, the order stays otherwise.
        if all {
            yes.extend(no);
            yes.truncate(LIST);
        }
        yes
    }
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let (c, play) = (&gs.character, &cfg.play);
    if c.level < LEVEL {
        return nothing("the scrapbook starts at level 10");
    }
    let Some(cache) = &mem.players else {
        return nothing("no list of players");
    };
    match &c.scrapbook {
        None if mem.scrapbook_asked => return nothing("the scrapbook could not be loaded"),
        None => return act("Load the scrapbook", Command::ViewScrapbook),
        Some(b) if Wanted::new(b, &play.scrapbook_parts).none_left() => {
            return nothing("the scrapbook is complete");
        }
        _ => {}
    }
    if mem.search_taken {
        return nothing("another character looks up players on this server");
    }
    if mem.no_lookups_until.is_some_and(|t| t > now) {
        return nothing("the server wants a break from looking things up");
    }
    let hour = now - Duration::hours(1);
    if mem.lookups.iter().filter(|t| **t > hour).count() >= play.scrapbook_speed.per_hour().into() {
        return nothing("enough players looked up for this hour");
    }
    if mem.good.is_some_and(|(n, _)| n >= enough(play)) {
        return nothing("enough good opponents are known");
    }
    match cache.next(c.level, c.rank, now) {
        Some(cmd @ Command::HallOfFamePage { page }) => {
            act(format!("Read page {} of the Hall of Fame", page + 1), cmd)
        }
        Some(cmd) => act("Look at a player for the scrapbook", cmd),
        None => nothing("all players of the server are known"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;
    use crate::settings::Speed;
    use sf_api::gamestate::social::HallOfFamePlayer;

    fn book() -> ScrapBook {
        ScrapBook {
            items: HashSet::new(),
            monster: HashSet::new(),
        }
    }
    fn ready() -> (GameState, Memory) {
        let mut gs = state();
        gs.character.level = 20;
        gs.character.rank = 120;
        gs.character.scrapbook = Some(book());
        let mem = Memory {
            players: Some(Cache::default()),
            ..Memory::default()
        };
        (gs, mem)
    }
    fn seen(gs: &GameState, level: u16, items: Vec<u16>) -> Seen {
        let other = OtherPlayer {
            level,
            class: gs.character.class,
            ..OtherPlayer::default()
        };
        Seen {
            items,
            health: 1.0,
            ..Seen::new(&other, Local::now().date_naive())
        }
    }

    #[test]
    fn the_book_has_1770_different_items() {
        assert_eq!((ALL.len(), NUMBER.len()), (1770, 1770));
        let mut b = book();
        assert_eq!(progress(&b).iter().map(|r| r.4).sum::<usize>(), 1770);
        b.items.extend(ALL.iter().copied());
        assert!(progress(&b).iter().all(|r| r.3 == r.4));
        assert!(Wanted::new(&b, &[]).none_left());
        b.items.retain(|i| i.typ != EquipmentSlot::Ring);
        assert!(!Wanted::new(&b, &[]).none_left());
        assert!(Wanted::new(&b, &[Part::Weapons, Part::Armor]).none_left());
    }

    #[test]
    fn reads_pages_and_players_once_and_goes_on_later() {
        let now = Local::now();
        let (mut gs, mut mem) = ready();
        let Decision::Do(a) = decide(&gs, &cfg(), &mem, now) else {
            panic!()
        };
        // Rank 120 is on the third page.
        let page = Command::HallOfFamePage { page: 2 };
        assert_eq!(a.command, page);
        let player = |name: &str, level| HallOfFamePlayer {
            name: name.into(),
            level,
            ..HallOfFamePlayer::default()
        };
        gs.hall_of_fames.players_total = 204;
        gs.hall_of_fames.players = vec![
            player("strong", 99),
            player("weak", 12),
            player("123", 5),
            player(&gs.character.name, 5),
        ];
        let cache = mem.players.as_mut().unwrap();
        assert!(cache.learn(&page, &gs, now));
        assert_eq!(cache.queue.len(), 2);
        let view = Command::ViewPlayer {
            ident: "weak".into(),
        };
        assert_eq!(cache.next(20, 120, now), Some(view.clone()));
        // Also survives the way through the file.
        let text = serde_json::to_string(&cache).unwrap();
        let mut cache: Cache = serde_json::from_str(&text).unwrap();
        // The player is gone, so the next page is due.
        cache.learn(&view, &gs, now);
        gs.hall_of_fames.players = vec![player("weak", 12)];
        cache.players.insert("weak".into(), seen(&gs, 12, vec![]));
        for page in [3, 1, 0] {
            let next = Command::HallOfFamePage { page };
            assert_eq!(cache.next(20, 120, now), Some(next.clone()));
            cache.learn(&next, &gs, now);
        }
        assert_eq!(cache.next(20, 120, now), None);
        assert!(cache.next(99, 120, now).is_some());
        let later = now + Duration::days(15);
        assert!(cache.next(20, 120, later).is_some());
    }

    #[test]
    fn jumps_over_pages_full_of_stronger_players() {
        let now = Local::now();
        let (mut gs, _) = ready();
        gs.hall_of_fames.players_total = 51 * 1000;
        let mut cache = Cache::default();
        let mut read = |gs: &GameState| {
            let Some(cmd @ Command::HallOfFamePage { page }) = cache.next(20, 120, now) else {
                panic!()
            };
            cache.learn(&cmd, gs, now);
            page
        };
        gs.hall_of_fames.players = vec![HallOfFamePlayer {
            name: "strong".into(),
            level: 300,
            ..HallOfFamePlayer::default()
        }];
        // Nobody above either, and the top is near.
        assert_eq!([0; 6].map(|_| read(&gs)), [2, 4, 0, 8, 16, 32]);
        // Someone within reach, so every page counts from here on.
        gs.hall_of_fames.players[0].level = 22;
        gs.hall_of_fames.players[0].name = gs.character.name.clone();
        assert_eq!([0; 3].map(|_| read(&gs)), [64, 65, 66]);
    }

    #[test]
    fn looks_further_on_the_side_with_weaker_players() {
        let now = Local::now();
        let (mut gs, _) = ready();
        gs.hall_of_fames.players_total = 51 * 1000;
        gs.character.rank = 51 * 100;
        let mut cache = Cache::default();
        let mut pages = Vec::new();
        for _ in 0..9 {
            let Some(cmd @ Command::HallOfFamePage { page }) = cache.next(20, 5100, now) else {
                panic!()
            };
            // Everyone above is too strong.
            gs.hall_of_fames.players = vec![HallOfFamePlayer {
                name: gs.character.name.clone(),
                level: if page < 99 { 300 } else { 20 },
                ..HallOfFamePlayer::default()
            }];
            cache.learn(&cmd, &gs, now);
            pages.push(page);
        }
        assert_eq!(pages, [99, 100, 98, 101, 102, 96, 103, 104, 105]);
        // Files of older versions begin a new round and keep what they know.
        let old = r#"{"first":3,"last":9,"step":1,"round":"2026-12-18T10:00:00+01:00"}"#;
        let old: Cache = serde_json::from_str(old).unwrap();
        assert!(old.next(20, 5100, now).is_some());
    }

    #[test]
    fn stops_with_enough_good_opponents() {
        let now = Local::now();
        let (gs, mut mem) = ready();
        let cfg = cfg();
        let need = enough(&cfg.play);
        let cache = mem.players.as_mut().unwrap();
        for n in 0..need + 5 {
            let items = if n < 5 { vec![0] } else { vec![0, 1, 2] };
            cache.players.insert(format!("p{n}"), seen(&gs, 5, items));
        }
        // One missing item is not good enough.
        let good = cache.good(&gs, &cfg.play, &HashSet::new());
        assert_eq!(good, need);
        mem.good = Some((good, 0));
        assert!(matches!(decide(&gs, &cfg, &mem, now), Decision::Nothing(_)));
        mem.good = Some((good - 1, 0));
        assert!(matches!(decide(&gs, &cfg, &mem, now), Decision::Do(_)));
    }

    #[test]
    fn keeps_to_the_hourly_limit() {
        let now = Local::now();
        let (gs, mut mem) = ready();
        let mut cfg = cfg();
        cfg.play.scrapbook_speed = Speed::Gentle;
        mem.lookups = vec![now; 59].into();
        mem.lookups.push_front(now - Duration::minutes(61));
        assert!(matches!(decide(&gs, &cfg, &mem, now), Decision::Do(_)));
        mem.lookups.push_back(now);
        assert!(matches!(decide(&gs, &cfg, &mem, now), Decision::Nothing(_)));
        mem.lookups.clear();
        mem.no_lookups_until = Some(now + Duration::minutes(1));
        assert!(matches!(decide(&gs, &cfg, &mem, now), Decision::Nothing(_)));
    }

    #[test]
    fn names_the_players_with_the_most_missing_items() {
        let (mut gs, _) = ready();
        let mut play = cfg().play;
        let ring = ALL
            .iter()
            .position(|i| i.typ == EquipmentSlot::Ring)
            .unwrap() as u16;
        let mut cache = Cache::default();
        for (name, level, items) in [
            ("two", 5, vec![0, 1]),
            ("three", 6, vec![0, 1, ring]),
            ("above", 24, vec![0, 1, 2, 3]),
            ("nothing", 5, vec![]),
        ] {
            cache.players.insert(name.into(), seen(&gs, level, items));
        }
        let names = |cache: &Cache, gs: &GameState, play: &Settings, skip: &HashSet<String>| {
            let list = cache.targets(gs, play, skip, false);
            list.into_iter().map(|t| t.name).collect::<Vec<_>>()
        };
        let mut skip = HashSet::new();
        assert_eq!(names(&cache, &gs, &play, &skip), ["three", "two"]);
        skip.insert("three".to_string());
        assert_eq!(names(&cache, &gs, &play, &skip), ["two"]);
        skip.clear();
        play.scrapbook_parts = vec![Part::Jewelry];
        gs.character
            .scrapbook
            .as_mut()
            .unwrap()
            .items
            .insert(ALL[usize::from(ring)]);
        assert_eq!(names(&cache, &gs, &play, &skip), ["two", "three"]);
        // Nobody who would probably win.
        for s in cache.players.values_mut() {
            s.health = 1e12;
        }
        assert!(names(&cache, &gs, &play, &skip).is_empty());
        assert_eq!(cache.targets(&gs, &play, &skip, true).len(), 2);
    }
}
