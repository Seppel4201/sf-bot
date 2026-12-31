//! The live loop: pick an action, pause, send it, check what it did.

use super::scrapbook::{Cache, Search};
use super::wheel::{self, Wheel};
use super::{
    arena, decide, gold, is_allowed, next_action_with, runs, scrapbook, spares_items, tasks,
    training,
    watch::{self, Stuck},
    Action, Decision, Lure, Memory, Module, Refusal,
};
use crate::player::Player;
use crate::{
    config::Config,
    login::Problem,
    mushrooms,
    settings::{dungeon_key, DungeonStyle},
    today::{Fought, Today, ACADEMY, STUCK, TASK_FIGHT, TIME_MACHINE},
};
use anyhow::bail;
use chrono::Local;
use sf_api::{
    command::{AttributeType, BlacksmithAction, Command, DiceType},
    gamestate::{
        character::Mount,
        dungeons::{Dungeon, LightDungeon},
        fortress::FortressResourceType,
        items::{GemSlot, ItemCommandIdent},
        legendary_dungeon::{DungeonEffect, LegendaryDungeonStatus},
        tavern::CurrentAction,
        underworld::UnderworldResourceType,
        unlockables::HellevatorStatus,
        GameState,
    },
};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    future::Future,
    io::Write,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::time::{sleep, Instant};

const MAX_SLEEP: Duration = Duration::from_secs(15 * 60);

/// The game as the loop sees it. Tests plug in a simulated one.
pub trait Game {
    fn state(&self) -> Option<&GameState>;
    async fn send(&mut self, cmd: &Command) -> Result<(), String>;
    /// What the last look at the wheel of fortune showed.
    fn wheels(&self) -> Vec<Wheel> {
        Vec::new()
    }
    /// Called after every successful command, so the GUI stays current.
    fn save(&self) {}
    /// The numbers of the gems on offer in the Legendary Dungeon.
    fn gem_offers(&self) -> Vec<u32> {
        Vec::new()
    }
    /// The monster that came out of a corpse or chest in the Legendary Dungeon.
    fn ambush(&self) -> Option<u16> {
        None
    }
    /// The last answers about the Legendary Dungeon, for the log.
    fn raw_dungeon(&self) -> String {
        String::new()
    }
    /// What is known about the other players of this server.
    fn players(&self) -> Cache {
        Cache::default()
    }
    fn keep_players(&self, _: &Cache) {}
    /// The right to look up players on this server, see `scrapbook::Search`.
    fn search(&self) -> Option<Search> {
        Arc::<tokio::sync::Mutex<_>>::default()
            .try_lock_owned()
            .ok()
    }
    /// Drops the players of this session, so the saved state stays small.
    fn forget_players(&mut self) {}
    /// What is written down about this day.
    fn today(&self) -> Today {
        Today::default()
    }
    /// False if it could not be written down.
    fn keep_today(&self, _: &Today) -> bool {
        true
    }
    /// Writes down a step in the Legendary Dungeon.
    fn note_dungeon(&self, _: &Command, _: Option<&runs::View>, _: Option<&runs::View>) {}
    /// What the runs so far taught.
    fn learned(&self) -> runs::Learned {
        runs::Learned::default()
    }
    /// The settings as they are on disk now. None keeps the old ones.
    fn config(&self) -> Option<anyhow::Result<Config>> {
        None
    }
}
impl Game for Player {
    fn state(&self) -> Option<&GameState> {
        self.game_state()
    }
    async fn send(&mut self, cmd: &Command) -> Result<(), String> {
        self.send_command(cmd)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn wheels(&self) -> Vec<Wheel> {
        Player::wheels(self).to_vec()
    }
    fn gem_offers(&self) -> Vec<u32> {
        Player::gem_offers(self)
    }
    fn ambush(&self) -> Option<u16> {
        Player::ambush(self)
    }
    fn raw_dungeon(&self) -> String {
        Player::raw_dungeon(self)
    }
    fn players(&self) -> Cache {
        Cache::load(self.server_url().host_str().unwrap_or("server"))
    }
    fn keep_players(&self, players: &Cache) {
        let host = self.server_url().host_str().unwrap_or("server");
        if let Err(e) = players.save(host) {
            log(&format!("could not save the list of players: {e}"));
        }
    }
    fn search(&self) -> Option<Search> {
        scrapbook::search(self.server_url().host_str().unwrap_or("server"))
    }
    fn forget_players(&mut self) {
        Player::forget_players(self);
    }
    fn today(&self) -> Today {
        Today::load(&self.id())
    }
    fn keep_today(&self, today: &Today) -> bool {
        today
            .save(&self.id())
            .inspect_err(|e| log(&format!("could not save the numbers of the day: {e}")))
            .is_ok()
    }
    fn note_dungeon(&self, cmd: &Command, before: Option<&runs::View>, after: Option<&runs::View>) {
        let mut book = runs::Book::load(&self.id());
        book.add(cmd, before, after, Local::now());
        if let Err(e) = book.save(&self.id()) {
            log(&format!("could not save the dungeon statistics: {e}"));
        }
    }
    fn learned(&self) -> runs::Learned {
        runs::learn(&runs::library(runs::known()), &self.id())
    }
    fn save(&self) {
        let host = self.server_url().host_str().unwrap_or("server").to_string();
        if let Some(gs) = self.game_state() {
            record(gs);
            if let Err(e) = crate::save_state(&host, gs) {
                log(&format!("could not save the state: {e}"));
            }
        }
    }
    fn config(&self) -> Option<anyhow::Result<Config>> {
        let host = self.server_url().host_str().unwrap_or("server").to_string();
        let id = crate::id(&host, &self.game_state()?.character.name);
        Some(crate::current_config(&id))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Limits {
    pub max_actions: Option<u32>,
    pub max_minutes: Option<u64>,
    /// Started by hand: only this area, and the end when nothing is due.
    pub only: Option<Module>,
    /// With `only`: stop after the first real step. Looking things up is free.
    pub once: bool,
    /// With `only` for the arena: fight this player.
    pub target: Option<String>,
    /// If not empty: only these areas, each with at most this many real steps.
    /// For supervised tests in the real game.
    pub steps: Vec<(Module, u32)>,
    /// Come back with the next timer instead of waiting for it, and give way if
    /// someone else is logged in.
    pub visit: bool,
    /// What is left of a limit that all characters share.
    pub budget: Option<Arc<AtomicU32>>,
    /// Set when the user pauses this character: no new step, but nothing is cut off.
    pub leave: Arc<AtomicBool>,
}
impl Limits {
    fn is_used_up(&self) -> bool {
        let left = self.budget.as_ref();
        left.is_some_and(|b| b.load(Ordering::Relaxed) == 0)
    }
    /// Takes one action. False if the others took the last one.
    fn take(&self) -> bool {
        let less = |n: u32| n.checked_sub(1);
        self.budget.as_ref().is_none_or(|b| {
            b.try_update(Ordering::Relaxed, Ordering::Relaxed, less)
                .is_ok()
        })
    }
}

/// Why a visit ended without an error.
#[derive(Debug, Default)]
pub struct Pause {
    /// The next timer, if there is one.
    pub until: Option<chrono::DateTime<Local>>,
    pub why: String,
    /// A limit ended the visit, there was more to do.
    pub more: bool,
    /// The watchdog ended the visit. `why` is the last action.
    pub stuck: Option<Stuck>,
}

pub fn tomorrow(now: chrono::DateTime<Local>) -> chrono::DateTime<Local> {
    let next = now.date_naive() + chrono::Duration::days(1);
    next.and_hms_opt(0, 1, 0)
        .and_then(|t| t.and_local_timezone(Local).earliest())
        .unwrap_or(now + chrono::Duration::days(1))
}

/// For the GUI: what a running bot waits for.
fn announce(until: chrono::DateTime<Local>, why: &str) {
    if !cfg!(test) {
        let doing = crate::gui::Doing {
            until: Some(until),
            why: why.into(),
            off: false,
        };
        if let Ok(id) = WHO.try_with(String::clone) {
            crate::gui::note_player(&id, Some(doing));
        }
    }
}

/// The server ends the old session when the same character logs in elsewhere.
fn is_conflict(error: &str) -> bool {
    error.to_lowercase().contains("session")
}

fn is_offline(error: &str) -> bool {
    error == sf_api::error::SFError::ConnectionError.to_string()
}
/// How long to wait in seconds after an answer got lost, and how often.
const RETRIES: [u64; 3] = [10, 30, 60];

/// For tests in the real game: keeps every state of the Legendary Dungeon in
/// the folder `SF_BOT_RECORD`, as material for regression tests.
fn record(gs: &GameState) {
    let Some(dir) = std::env::var_os("SF_BOT_RECORD") else {
        return;
    };
    let name = Local::now().format("%H%M%S%3f.json").to_string();
    let text = serde_json::to_string_pretty(&gs.legendary_dungeon).unwrap_or_default();
    if let Err(e) = fs::write(std::path::Path::new(&dir).join(name), text) {
        log(&format!("could not record the step: {e}"));
    }
}

/// What a step in the Legendary Dungeon changed.
fn dungeon_line(gs: &GameState) -> Option<String> {
    use LegendaryDungeonStatus as S;
    let d = match gs.legendary_dungeon.status() {
        S::DoorSelect { dungeon, .. }
        | S::Room { dungeon, .. }
        | S::PickGem { dungeon, .. }
        | S::TakeItem { dungeon, .. }
        | S::Healing { dungeon, .. } => dungeon,
        _ => return None,
    };
    let names = |list: &[Option<DungeonEffect>]| {
        list.iter()
            .flatten()
            .map(|e| format!("{:?} x{}", e.typ, e.remaining_uses))
            .collect::<Vec<_>>()
            .join(", ")
    };
    Some(format!(
        "  dungeon floor {}/{} hp {:.1}% keys {} blessings [{}] curses [{}] items {} {}",
        d.current_floor,
        d.max_floor,
        d.current_hp as f64 * 100.0 / d.max_hp.max(1) as f64,
        d.keys,
        names(&d.blessings),
        names(&d.curses),
        d.stats.items_found,
        gold(d.stats.silver_found),
    ))
}

/// Too many lookups for the server. They go on after this time.
const BUSY: chrono::Duration = chrono::Duration::minutes(10);
pub fn is_busy(error: &str) -> bool {
    let error = error.to_lowercase();
    error.contains("too many") || error.contains("cannot do this right now")
}
/// Shorter waits are part of a visit.
const VISIT_WAIT: Duration = Duration::from_secs(3 * 60);
/// About 50,000 lines, one old file is kept.
const MAX_LOG_BYTES: u64 = 5_000_000;

tokio::task_local! {
    /// The character that plays in this task.
    static WHO: String;
}
/// Every line that `f` logs carries the name of the character.
pub async fn as_character<F: Future>(id: &str, f: F) -> F::Output {
    WHO.scope(id.into(), f).await
}
pub fn log_as(id: &str, line: &str) {
    WHO.sync_scope(id.into(), || log(line));
}

pub fn log(line: &str) {
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock();
    let who = WHO.try_with(|id| format!("<{id}> ")).unwrap_or_default();
    let line = format!("{} {who}{line}", Local::now().format("%F %T"));
    println!("{line}");
    if cfg!(test) {
        return;
    }
    let written = fs::create_dir_all("logs").and_then(|()| {
        if fs::metadata("logs/bot.log").is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
            fs::rename("logs/bot.log", "logs/bot.old.log")?;
        }
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("logs/bot.log")?;
        writeln!(f, "{line}")
    });
    if let Err(e) = written {
        eprintln!("could not write logs/bot.log: {e}");
    }
}

/// The values we compare before and after each command.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    level: u16,
    xp: u64,
    silver: u64,
    mushrooms: u32,
    glasses: u32,
    thirst: u32,
    arena_fights: u8,
    basis: Vec<u32>,
    bought: Vec<u32>,
    backpack: usize,
    mount: Option<Mount>,
    /// "type/model" per equipment slot.
    worn: Vec<Option<String>>,
    sockets: Vec<Option<GemSlot>>,
    action: CurrentAction,
    /// Floor, items and encounters. Without this, taking the same road on two
    /// floors in a row looks like a command that did nothing.
    expedition: String,
    /// What the late areas change, without clocks that move by themselves.
    late: String,
}
const ATTRIBUTES: [AttributeType; 5] = [
    AttributeType::Strength,
    AttributeType::Dexterity,
    AttributeType::Intelligence,
    AttributeType::Constitution,
    AttributeType::Luck,
];
impl Snapshot {
    pub fn new(gs: &GameState) -> Self {
        let c = &gs.character;
        Self {
            level: c.level,
            xp: c.experience,
            silver: c.silver,
            mushrooms: c.mushrooms,
            glasses: gs.tavern.quicksand_glasses,
            thirst: gs.tavern.thirst_for_adventure_sec,
            arena_fights: gs.arena.fights_for_xp,
            basis: ATTRIBUTES.map(|a| c.attribute_basis[a]).to_vec(),
            bought: ATTRIBUTES.map(|a| c.attribute_times_bought[a]).to_vec(),
            backpack: c.inventory.backpack.iter().flatten().count(),
            mount: c.mount,
            worn: c
                .equipment
                .0
                .values()
                .map(|i| i.as_ref().map(|i| type_and_model(&i.command_ident())))
                .collect(),
            sockets: c
                .equipment
                .0
                .values()
                .map(|i| i.as_ref().and_then(|i| i.gem_slot))
                .collect(),
            action: gs.tavern.current_action,
            expedition: format!("{:?}", gs.tavern.expeditions.active()),
            late: late(gs),
        }
    }
}

fn late(gs: &GameState) -> String {
    let mut out = Vec::new();
    if let Some(f) = &gs.fortress {
        let levels: Vec<_> = f.buildings.values().map(|b| b.level).collect();
        let stock: Vec<_> = f.resources.values().map(|r| r.current).collect();
        let units: Vec<_> = f
            .units
            .values()
            .map(|u| (u.level, u.count, u.in_training))
            .collect();
        let (building, gem) = (f.building_upgrade.target, f.gem_search.finish);
        let hall = f.hall_of_knights_level;
        out.push(format!(
            "fortress {levels:?} {stock:?} {units:?} {building:?} {gem:?} {hall}"
        ));
    }
    if let Some(u) = &gs.underworld {
        let levels: Vec<_> = u.buildings.values().map(|b| b.level).collect();
        let units: Vec<_> = u.units.values().map(|u| u.level).collect();
        out.push(format!(
            "underworld {levels:?} {units:?} {} {:?} {} {:?}",
            u.souls_current, u.upgrade_building, u.lured_today, u.lure_suggestion
        ));
    }
    if let Some(p) = &gs.pets {
        for h in p.habitats.values() {
            let pets: Vec<_> = h.pets.iter().map(|p| (p.level, p.fruits_today)).collect();
            out.push(format!(
                "pets {} {} {:?} {pets:?}",
                h.fruits, h.battled_opponent, h.exploration
            ));
        }
    }
    if let Some(g) = &gs.guild {
        let me = g.members.iter().find(|m| m.name == gs.character.name);
        out.push(format!(
            "guild {:?} {}",
            me.map(|m| (m.battles_joined, m.portal_fought)),
            g.hydra.remaining_fights
        ));
    }
    if let Some(w) = &gs.witch {
        out.push(format!("witch {} {:?}", w.progress, w.required_item));
    }
    if let Some(i) = &gs.idle_game {
        let levels: Vec<_> = i.buildings.values().map(|b| b.level).collect();
        out.push(format!("idle {levels:?} {}", i.resets));
    }
    if let HellevatorStatus::Active(h) = gs.hellevator.status() {
        out.push(format!(
            "hellevator {} {} {}",
            h.key_cards, h.current_floor, h.points
        ));
    }
    if let Some(w) = &gs.world_boss {
        out.push(format!(
            "world boss {} {:?} {} {:?}",
            w.catalysts, w.current_segment, w.battle_reward_chests, w.projectile
        ));
    }
    out.push(format!("{:?}", gs.tavern.toilet));
    out.push(format!("{:?}", gs.legendary_dungeon.status()));
    out.join(", ")
}

fn type_and_model(ident: &ItemCommandIdent) -> String {
    ident
        .to_string()
        .split('/')
        .take(2)
        .collect::<Vec<_>>()
        .join("/")
}

fn check_mushrooms(cmd: &Command, old: &Snapshot, new: &Snapshot) -> Result<(), String> {
    // Only what was allowed and booked may go. Any other drop is an alarm.
    let cost = mushrooms::price(cmd).map_or(0, |(_, cost)| cost);
    if new.mushrooms.saturating_add(cost) < old.mushrooms {
        return Err(format!(
            "mushrooms fell from {} to {}",
            old.mushrooms, new.mushrooms
        ));
    }
    Ok(())
}

/// `Err` means the command did not do what it should have done.
fn check_effect(cmd: &Command, old: &Snapshot, new: &Snapshot) -> Result<(), String> {
    use Command as C;
    let ok = match cmd {
        C::IncreaseAttribute { .. } => {
            new.basis.iter().sum::<u32>() == old.basis.iter().sum::<u32>() + 1
        }
        C::Equip {
            to_slot,
            item_ident,
            ..
        } => {
            let slot = *to_slot as usize - 1;
            // A gem changes the socket of the worn item, not the item.
            new.worn[slot] == Some(type_and_model(item_ident))
                || new.sockets[slot] != old.sockets[slot]
        }
        C::BuyMount { mount } => new.mount == Some(*mount),
        C::BuyShop { .. } => {
            let paid = new.silver < old.silver || new.mushrooms < old.mushrooms;
            new.backpack > old.backpack && paid
        }
        C::PlayerItemMove { from, .. } => {
            new.backpack > old.backpack && new.worn.get(from.position) == Some(&None)
        }
        C::SellShop { .. } => new.backpack < old.backpack && new.silver > old.silver,
        C::UsePotion { .. }
        | C::WitchDropCauldron { .. }
        | C::Blacksmith {
            action: BlacksmithAction::Dismantle,
            ..
        } => new.backpack < old.backpack,
        C::StartQuest { .. } => matches!(new.action, CurrentAction::Quest { .. }),
        C::FinishQuest { .. } => !matches!(new.action, CurrentAction::Quest { .. }),
        C::StartWork { .. } => matches!(new.action, CurrentAction::CityGuard { .. }),
        C::FinishWork => !matches!(new.action, CurrentAction::CityGuard { .. }),
        C::ExpeditionStart { .. } => new.action == CurrentAction::Expedition,
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("unexpected effect: before {old:?}, after {new:?}"))
    }
}

fn compare_training_cost(cmd: &Command, old: &Snapshot, new: &Snapshot, log_match: bool) {
    let Command::IncreaseAttribute { attribute, .. } = cmd else {
        return;
    };
    let Some(pos) = ATTRIBUTES.iter().position(|a| a == attribute) else {
        return;
    };
    let guess = training::cost(old.bought[pos]);
    let real = old.silver.saturating_sub(new.silver);
    if guess == real {
        if log_match {
            log(&format!(
                "  training cost {} matches the formula",
                gold(real)
            ));
        }
    } else {
        log(&format!(
            "  WARNING training cost was {}, formula said {} (n = {})",
            gold(real),
            gold(guess),
            old.bought[pos]
        ));
    }
}

fn remember(mem: &mut Memory, cmd: &Command) {
    let now = Local::now();
    match cmd {
        Command::CheckArena => mem.arena_checked = Some(now),
        Command::ViewPlayer { ident } => {
            mem.viewed.extend(ident.parse::<u32>());
            mem.hunted.insert(ident.clone());
        }
        // Both fights leave their old data behind.
        Command::Fight { name, .. } => {
            mem.arena_checked = None;
            mem.scrapbook_old = true;
            mem.hunted.clear();
            mem.good = None;
            mem.not_again.insert(name.clone());
        }
        // The first throw takes all five, the second one keeps some.
        Command::RollDice { dices, .. } => {
            mem.dice_over = dices.iter().any(|d| *d != DiceType::ReRoll);
        }
        Command::UpdateDungeons => mem.dungeons_checked = Some(now),
        Command::UpdateLureSuggestion => mem.lure = Lure::Asked,
        Command::ViewLureSuggestion { .. } => mem.lure = Lure::Found,
        Command::UnderworldAttack { .. } => mem.lure = Lure::Start,
        Command::IdleUpgrade { .. } => mem.idle_buys.push(now),
        Command::IdleSacrifice => mem.today.idle_reset = Some(now),
        Command::FortressGather {
            resource: FortressResourceType::Experience,
        } => {
            mem.today.collected.insert(ACADEMY.into(), now);
        }
        Command::UnderworldCollect {
            resource: UnderworldResourceType::ThirstForAdventure,
        } => {
            mem.today.collected.insert(TIME_MACHINE.into(), now);
        }
        // What was refused for a low level may work now.
        Command::FortressBuildFinish { .. } => {
            mem.refused.retain(|r| r.module != Module::Fortress);
        }
        Command::UnderworldUpgradeFinish { .. } => {
            mem.refused.retain(|r| r.module != Module::Underworld);
        }
        Command::ClaimableClaim { msg_id } => {
            mem.claimed.insert(*msg_id);
        }
        Command::WorldBossEnter | Command::WorldBossUpdate => {
            mem.asked.insert(Module::WorldBoss, now);
        }
        Command::FightDungeon { .. } | Command::FightTower { .. } => mem.dungeons_checked = None,
        _ => {}
    }
}

/// What the area for tasks looked at and fought.
fn note_task(mem: &mut Memory, cmd: &Command) {
    match cmd {
        Command::HallOfFamePage { page } => mem.task_pages.push(*page),
        Command::ViewPlayer { ident } => {
            mem.task_looks.insert(ident.clone());
        }
        Command::Fight { .. } => {
            mem.task_pages.clear();
            mem.task_looks.clear();
            *mem.today.done.entry(TASK_FIGHT.into()).or_default() += 1;
        }
        _ => {
            if let Some(what) = tasks::errand_key(cmd) {
                *mem.today.done.entry(what).or_default() += 1;
            }
        }
    }
}

/// The program is about to end.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// Characters with something off for a fight.
static UNDRESSED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
fn note_undressed(yes: bool) {
    let id = WHO.try_with(String::clone).unwrap_or_default();
    let mut all = UNDRESSED.lock().unwrap_or_else(|e| e.into_inner());
    if yes {
        all.insert(id);
    } else {
        all.remove(&id);
    }
}
/// Gives characters that are about to fight without their gear the time to put it
/// on again. If it is not enough, the next start does it.
pub async fn dress_all() {
    CLOSING.store(true, Ordering::Relaxed);
    for _ in 0..100 {
        if UNDRESSED.lock().is_ok_and(|all| all.is_empty()) {
            return;
        }
        sleep(Duration::from_millis(500)).await;
    }
}

/// One request buys one point, whatever number it asks for, and several at the same
/// time are refused (both tried live). So the points of a series follow each other as
/// fast as the server answers, about 50 ms, and only this often the bot saves, reads
/// the settings and looks at the other areas.
const LOOK_UP: Duration = Duration::from_secs(1);

/// The server may find a series too fast. So often in a row the bot looks again and
/// goes on slower, then it counts as an error.
const TOO_FAST: u32 = 3;

/// Points of training in a row since the last look at everything else.
struct Series {
    since: Instant,
    /// Not in the log and not on the disk yet.
    points: u32,
    silver: u64,
}
impl Series {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            points: 0,
            silver: 0,
        }
    }
}

/// Saves what the points of a series left for later.
fn finish<G: Game>(s: &G, mem: &Memory, series: Option<Series>) {
    if let Some(Series { points, silver, .. }) = series.filter(|x| x.points > 0) {
        log(&format!("  {points} more points for {}", gold(silver)));
        s.keep_today(&mem.today);
        s.save();
    }
}

fn is_training(cmd: &Command) -> bool {
    matches!(cmd, Command::IncreaseAttribute { .. })
}

pub async fn pause(cfg: &Config) {
    pause_for(cfg.min_delay_secs, cfg.max_delay_secs).await;
}
async fn pause_for(min: u64, max: u64) {
    let ms = fastrand::u64(min * 1000..=max * 1000);
    sleep(Duration::from_millis(ms)).await;
}

/// Sleeps, but wakes up early if the settings change or the visit has to end.
async fn nap<G: Game>(s: &G, cfg: &Config, time: Duration, leave: &AtomicBool) {
    let end = Instant::now() + time;
    while Instant::now() < end {
        sleep(Duration::from_secs(5).min(end - Instant::now())).await;
        if leave.load(Ordering::Relaxed) {
            return;
        }
        if let Some(Ok(new)) = s.config() {
            if new != *cfg {
                return;
            }
        }
    }
}

/// Writes down for the GUI what does not work at the moment.
fn note_troubles<G: Game>(s: &G, mem: &mut Memory, now: chrono::DateTime<Local>) {
    let mut list = mem.troubles(now);
    if let Some(text) = mem.today.blocked.remove(STUCK) {
        list.insert(STUCK.into(), text);
    }
    if list != mem.today.blocked {
        mem.today.blocked = list;
        s.keep_today(&mem.today);
    }
}

/// A pause after trouble, and written down for the GUI.
fn block<G: Game>(
    s: &G,
    mem: &mut Memory,
    module: Module,
    why: String,
    now: chrono::DateTime<Local>,
) {
    mem.pause(module, why, now);
    note_troubles(s, mem, now);
}

fn is_lookup(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::Update
            | Command::UpdateDungeons
            | Command::CheckArena
            | Command::ViewPlayer { .. }
            | Command::ViewScrapbook
            | Command::HallOfFamePage { .. }
            | Command::UpdateLureSuggestion
            | Command::ViewLureSuggestion { .. }
            | Command::WorldBossUpdate
    )
}

pub async fn run<G: Game>(s: &mut G, cfg: &Config, limits: Limits) -> anyhow::Result<()> {
    run_with(s, cfg, limits, &mut Memory::default())
        .await
        .map(|_| ())
}

pub async fn run_with<G: Game>(
    s: &mut G,
    cfg: &Config,
    limits: Limits,
    mem: &mut Memory,
) -> anyhow::Result<Pause> {
    let mut search = None;
    let mut series = None;
    let end = run_with_until_done(s, cfg, limits, mem, &mut search, &mut series).await;
    finish(s, mem, series);
    // However it ended, what was looked up last is kept.
    if let Some(players) = mem
        .players
        .as_ref()
        .filter(|_| mem.players_unsaved.is_some())
    {
        s.keep_players(players);
    }
    mem.players_unsaved = None;
    end
}
async fn run_with_until_done<G: Game>(
    s: &mut G,
    cfg: &Config,
    limits: Limits,
    mem: &mut Memory,
    search: &mut Option<Search>,
    series: &mut Option<Series>,
) -> anyhow::Result<Pause> {
    let mut on_disk = cfg.clone();
    let mut broken = false;
    let started = Instant::now();
    let time_left = || match limits.max_minutes {
        Some(m) => Duration::from_secs(m * 60).saturating_sub(started.elapsed()),
        None => Duration::MAX,
    };
    let mut errors: HashMap<Module, u32> = HashMap::new();
    let mut error_row = 0;
    // Answers that did not arrive since the last step that worked.
    let mut offline = 0;
    let mut lost: Option<Command> = None;
    // Between two points of training, once the server found it too fast.
    let mut gap = Duration::ZERO;
    let mut too_fast = 0;
    let mut actions = 0;
    let mut steps: HashMap<Module, u32> = limits.steps.iter().copied().collect();
    let mut last: Option<(Command, Snapshot)> = None;
    // The state of the last visit is old.
    let mut refresh = limits.visit;
    mem.target = limits.target.clone();
    // Another character of this server may have added something.
    mem.players = None;
    mem.good = None;

    loop {
        // Whatever ends the visit, what came off for a fight goes back on first.
        let dressing = mem.undressed(Local::now());
        note_undressed(dressing);
        let full = limits.max_actions.is_some_and(|m| actions >= m) || limits.is_used_up();
        let leaves = limits.leave.load(Ordering::Relaxed);
        mem.hurry = dressing
            && (full || leaves || time_left().is_zero() || CLOSING.load(Ordering::Relaxed));
        if full && !dressing {
            log("Action limit reached");
            return Ok(Pause {
                more: true,
                ..Pause::default()
            });
        }
        if leaves && !dressing {
            return Ok(Pause {
                more: true,
                ..Pause::default()
            });
        }
        if time_left().is_zero() && !dressing {
            log("Time limit reached");
            return Ok(Pause {
                more: true,
                ..Pause::default()
            });
        }
        if series
            .as_ref()
            .is_some_and(|x| x.since.elapsed() >= LOOK_UP)
        {
            finish(s, mem, series.take());
        }
        match series.is_none().then(|| s.config()).flatten() {
            Some(Ok(new)) => {
                if new != on_disk {
                    log("Settings changed");
                    mem.rest.clear();
                }
                on_disk = new;
                broken = false;
            }
            Some(Err(e)) if !broken => {
                log(&format!("Keeping the old settings: {e:#}"));
                broken = true;
            }
            _ => {}
        }
        let mut cfg = on_disk.clone();
        // A step by hand does not wait for the morning.
        if limits.only.is_some() {
            (cfg.sleep_from_hour, cfg.sleep_to_hour) = (0, 0);
        }
        let cfg = &cfg;
        // After an error the library drops the state and logs in again.
        if refresh || s.state().is_none() {
            pause(cfg).await;
            if let Err(e) = s.send(&Command::Update).await {
                log(&format!("Update failed: {e}"));
                if is_offline(&e) {
                    let Some(secs) = RETRIES.get(offline) else {
                        return Err(Problem::Network.into());
                    };
                    offline += 1;
                    log(&format!("  No connection, next try in {secs} seconds"));
                    let time = Duration::from_secs(*secs).min(time_left());
                    nap(s, cfg, time, &limits.leave).await;
                    refresh = true;
                    continue;
                }
                error_row += 1;
                if limits.visit {
                    let conflict = is_conflict(&e);
                    return Err(if conflict {
                        Problem::Conflict
                    } else {
                        Problem::Trouble
                    }
                    .into());
                }
                if error_row >= 2 {
                    let conflict = is_conflict(&e);
                    return Err(if conflict {
                        Problem::Conflict
                    } else {
                        Problem::Errors
                    }
                    .into());
                }
                sleep(Duration::from_secs(60).min(time_left())).await;
                continue;
            }
            refresh = false;
            s.save();
        }
        if !limits.steps.is_empty() {
            let done = |m: &Module| steps.get(m).is_none_or(|n| *n == 0);
            mem.disabled.extend(Module::ALL.into_iter().filter(done));
        }
        let Some(gs) = s.state() else { continue };
        let old = Snapshot::new(gs);
        let now = Local::now();
        if mem.today.date.is_none() {
            mem.today = s.today();
            // A fresh start tries everything again.
            mem.today.blocked.clear();
        }
        mem.gem_offers = s.gem_offers();
        mem.ambush = s.ambush();
        note_troubles(s, mem, now);
        let before = mem.today.clone();
        mem.today.see(gs, now);
        if mem.today != before {
            s.keep_today(&mem.today);
        }
        let fills = cfg.play.scrapbook && gs.character.level >= scrapbook::LEVEL;
        let enough = scrapbook::enough(&cfg.play);
        let searches = fills && mem.good.is_none_or(|(n, _)| n < enough);
        if searches && search.is_none() {
            *search = s.search();
            if let Some(asked) = search {
                // The one before may have added something.
                mem.players = None;
                mem.good = None;
                mem.lookups = asked.lookups.clone();
                mem.no_lookups_until = asked.no_lookups_until;
            }
        } else if !searches && mem.players_unsaved.is_none() {
            *search = None;
        }
        mem.search_taken = searches && search.is_none();
        if mem.players.is_none() && fills {
            mem.players = Some(s.players());
        }
        // Enough good opponents end the search, so count them now and then.
        if cfg.play.scrapbook && mem.good.is_none_or(|(_, n)| n >= scrapbook::COUNT_EVERY) {
            if let Some(players) = &mem.players {
                mem.good = Some((players.good(gs, &cfg.play, &mem.not_again), 0));
            }
        }
        let most = cfg.play.max_steps;
        if most > 0 && mem.today.steps >= most && !dressing {
            log("The actions of this character for today are used up");
            return Ok(Pause {
                until: Some(tomorrow(now)),
                why: "the actions for today are used up".into(),
                ..Pause::default()
            });
        }
        let cfg = &cfg.for_now(&mem.today, gs);
        let by_stats = cfg.play.legendary_style == DungeonStyle::Stats;
        if by_stats && cfg.play.legendary && mem.learned.is_none() && runs::view(gs).is_some() {
            mem.learned = Some(s.learned());
        }
        let mut idle = Vec::new();
        // An interrupted visit may have left something in the backpack.
        let dressing = mem.undressed(now);
        let only = dressing.then_some(Module::Tasks).or(limits.only);
        let (module, decision) = match only.or(series.as_ref().map(|_| Module::Training)) {
            Some(m) => (Some(m), decide(m, gs, cfg, mem, now)),
            None => next_action_with(gs, cfg, mem, now, |m, why, rest| idle.push((m, why, rest))),
        };
        if series.is_some() && !matches!(decision, Decision::Do(_)) {
            // Out of gold or at a limit, so it is the turn of the others.
            finish(s, mem, series.take());
            continue;
        }
        // Looking at enemies and then not fighting needs an explanation.
        for (m, why, rest) in idle {
            let fights = matches!(m, Module::Arena | Module::Dungeons);
            if fights && mem.said.get(&m) != Some(&why) {
                log(&format!("{m:?}: {why}"));
                mem.said.insert(m, why.clone());
            }
            if rest {
                mem.rest(m, why, now);
            }
        }
        if limits.only.is_some() || !limits.steps.is_empty() {
            if let Decision::WaitUntil(_, why) | Decision::Nothing(why) | Decision::Rest(why) =
                &decision
            {
                log(&format!("Nothing due: {why}"));
                return Ok(Pause {
                    why: why.clone(),
                    ..Pause::default()
                });
            }
        }
        // The list is big, so not after every player. Nothing is lost before a break.
        let more = module == Some(Module::Scrapbook) && matches!(decision, Decision::Do(_));
        let old_enough = |t| now - t >= chrono::Duration::seconds(20);
        if mem.players_unsaved.is_some_and(|t| !more || old_enough(t)) {
            if let Some(players) = &mem.players {
                s.keep_players(players);
            }
            mem.players_unsaved = None;
        }
        match (module, decision) {
            (Some(module), Decision::Do(Action { text, command })) => {
                if !is_allowed(&command, cfg) {
                    bail!("refused a command that is not on the allow list: {command:?}");
                }
                let back = tasks::puts_back(&command, gs, &mem.today.undressed);
                if !back && !spares_items(&command, gs, &cfg.play) {
                    log(&format!("{module:?} pauses, item protection: {text}"));
                    block(s, mem, module, format!("item protection: {text}"), now);
                    continue;
                }
                if last
                    .as_ref()
                    .is_some_and(|(c, o)| *c == command && *o == old)
                {
                    log(&format!(
                        "{module:?} repeats itself without effect, pause: {text}"
                    ));
                    block(s, mem, module, format!("no effect: {text}"), now);
                    continue;
                }
                if !dressing && !limits.take() {
                    continue;
                }
                // Those for tasks have a budget of their own.
                let cost = mushrooms::price(&command).map(|(what, cost)| match module {
                    Module::Tasks => (mushrooms::Spend::Task, cost),
                    _ => (what, cost),
                });
                if let Some((what, cost)) = cost {
                    mem.today.book(what, cost);
                    if !s.keep_today(&mem.today) {
                        bail!("the mushroom budget could not be written down");
                    }
                }
                // Before it is sent, so a crash can not forget it.
                if let Some(u) = tasks::takes_off(&command, gs) {
                    mem.today.undressed.push(u);
                    if !s.keep_today(&mem.today) {
                        bail!("what is taken off could not be written down");
                    }
                }
                if mem.hurry {
                    pause_for(cfg.min_delay_secs, cfg.min_delay_secs + 1).await;
                } else if module == Module::Scrapbook {
                    let (min, max) = (cfg.min_delay_secs, cfg.max_delay_secs);
                    let (min, max) = cfg.play.scrapbook_speed.pause(min, max);
                    pause_for(min, max).await;
                } else if is_training(&command)
                    && last.as_ref().is_some_and(|(before, _)| is_training(before))
                {
                    sleep(gap).await;
                } else {
                    pause(cfg).await;
                }
                actions += 1;
                if series.is_none() {
                    log(&format!("[{actions}] {module:?}: {text}"));
                }
                last = Some((command.clone(), old.clone()));
                if command == Command::ViewScrapbook {
                    mem.scrapbook_asked = true;
                    mem.scrapbook_old = false;
                }
                let who = gs.character.clone();
                let dungeon = (module == Module::Legendary).then(|| runs::view(gs));
                let mut s_saved = false;
                let mut stuck = false;
                let sent = s.send(&command).await;
                if sent.is_err() {
                    finish(s, mem, series.take());
                }
                match sent.and_then(|()| s.state().ok_or("no state".into())) {
                    Ok(gs) => {
                        (error_row, offline, lost) = (0, 0, None);
                        remember(mem, &command);
                        // Judged right away, because the scrapbook forgets players.
                        if let (Module::Arena, Command::ViewPlayer { ident }) = (module, &command) {
                            let by_hand = mem.target.as_ref() == Some(ident);
                            let enemy = ident.parse::<u32>().is_ok();
                            if !by_hand && !enemy && !arena::is_worth(gs, &cfg.play, ident) {
                                mem.not_again.insert(ident.clone());
                            }
                        }
                        if !is_lookup(&command) {
                            errors.remove(&module);
                        }
                        if module == Module::Legendary && command == Command::Update {
                            mem.asked.insert(module, now);
                        }
                        if module == Module::Tasks {
                            note_task(mem, &command);
                        }
                        // The scrapbook reads the pages in an order of its own.
                        let own_page = module == Module::Tasks
                            && matches!(command, Command::HallOfFamePage { .. });
                        if let Some(players) = mem.players.as_mut().filter(|_| !own_page) {
                            let new = players.learn(&command, gs, Local::now());
                            if new && search.is_some() {
                                mem.players_unsaved.get_or_insert(now);
                            }
                        }
                        if command == wheel::look() {
                            mem.wheels = Some((Local::now(), s.wheels()));
                        } else if wheel::is_free(&command)
                            || wheel::is_paid(&command)
                            || wheel::is_coin(&command)
                        {
                            mem.wheels = None;
                        }
                        s_saved = true;
                        let new = Snapshot::new(gs);
                        if (new.level, &new.worn, &new.sockets)
                            != (old.level, &old.worn, &old.sockets)
                            && module != Module::Tasks
                        {
                            mem.rest.clear();
                        }
                        if module == Module::Legendary {
                            if new != old {
                                mem.no_effect.clear();
                            } else if !is_lookup(&command) {
                                log(&format!("  no effect, raw: {}", s.raw_dungeon()));
                                mem.no_effect.push(command.clone());
                            }
                        }
                        if new != old {
                            mem.watch.calm();
                        } else if module != Module::Scrapbook {
                            // That one only reads, for hours if it has to.
                            stuck = mem.watch.idle_step(&command, cfg, Local::now());
                        }
                        if let Some((_, cost)) = cost {
                            mem.today.unbook(cost);
                        }
                        if !is_lookup(&command) {
                            mem.today.count(&who, &gs.character);
                            mem.today.note(&command);
                            mem.today.settle(gs);
                            let place = match &command {
                                Command::FightDungeon { dungeon, .. } => Some(*dungeon),
                                Command::FightTower { .. } => {
                                    Some(Dungeon::Light(LightDungeon::Tower))
                                }
                                _ => None,
                            };
                            if let Some(d) = place {
                                mem.today.dungeon = Some(Fought {
                                    at: Local::now(),
                                    name: dungeon_key(d),
                                    won: gs.last_fight.as_ref().is_some_and(|f| f.has_player_won),
                                });
                            }
                            if series.is_none() {
                                s.keep_today(&mem.today);
                            }
                        }
                        compare_training_cost(&command, &old, &new, series.is_none());
                        if let Some(series) = series {
                            series.points += 1;
                            series.silver += old.silver.saturating_sub(new.silver);
                        } else {
                            log(&format!(
                                "  level {} xp {} {} mushrooms {} glasses {} thirst {} basis {:?} mount {:?} {:?}",
                                new.level, new.xp, gold(new.silver), new.mushrooms,
                                new.glasses, new.thirst, new.basis, new.mount, new.action
                            ));
                        }
                        if module == Module::Legendary {
                            if let Some(line) = dungeon_line(gs) {
                                log(&line);
                            }
                        }
                        if let Err(why) = check_mushrooms(&command, &old, &new) {
                            bail!("{module:?}: {why}");
                        }
                        if let Err(why) = check_effect(&command, &old, &new) {
                            log(&format!("{module:?} pauses: {why}"));
                            block(s, mem, module, format!("no effect: {text}"), now);
                            finish(s, mem, series.take());
                        } else if is_training(&command) && module == Module::Training {
                            too_fast = 0;
                            series.get_or_insert_with(Series::new);
                        }
                    }
                    // The step may have worked or not, so look again before the next one.
                    Err(e) if is_offline(&e) && lost.as_ref() != Some(&command) => {
                        let Some(secs) = RETRIES.get(offline) else {
                            return Err(Problem::Network.into());
                        };
                        offline += 1;
                        log(&format!("  {e}, next try in {secs} seconds"));
                        let time = Duration::from_secs(*secs).min(time_left());
                        nap(s, cfg, time, &limits.leave).await;
                        (refresh, last, lost) = (true, None, Some(command));
                        continue;
                    }
                    Err(e) if is_training(&command) && is_busy(&e) && too_fast < TOO_FAST => {
                        too_fast += 1;
                        gap = (gap * 2).max(Duration::from_millis(250));
                        log(&format!("  {e}, training goes on slower"));
                        (refresh, last) = (true, None);
                        continue;
                    }
                    // A player who is gone, or too many questions. Nothing is wrong.
                    Err(e) if is_lookup(&command) && s.state().is_some() => {
                        log(&format!("  {e}"));
                        match &command {
                            Command::ViewPlayer { ident } if !is_busy(&e) => {
                                if let Some(players) = &mut mem.players {
                                    players.forget(ident);
                                    players.players.remove(ident);
                                    if search.is_some() {
                                        mem.players_unsaved.get_or_insert(now);
                                    }
                                }
                                mem.hunted.insert(ident.clone());
                                mem.not_again.insert(ident.clone());
                            }
                            _ => {
                                mem.no_lookups_until = Some(now + BUSY);
                                if let Some(asked) = search {
                                    asked.no_lookups_until = mem.no_lookups_until;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        error_row += 1;
                        let n = errors.entry(module).or_default();
                        *n += 1;
                        log(&format!("  ERROR {n} in {module:?}: {e}"));
                        let trouble = *n >= 2;
                        if module == Module::Legendary && !is_offline(&e) && !is_lookup(&command) {
                            mem.no_effect.push(command.clone());
                        }
                        if limits.visit && is_conflict(&e) {
                            return Err(Problem::Conflict.into());
                        }
                        // Lost twice, while the rest got through: this step is the reason.
                        refresh |= is_offline(&e);
                        mem.refuse(Refusal {
                            command: command.clone(),
                            module,
                            text: text.clone(),
                            why: e.clone(),
                            at: now,
                        });
                        note_troubles(s, mem, now);
                        if trouble {
                            log(&format!("{module:?} pauses"));
                            block(s, mem, module, e.clone(), now);
                        }
                        if error_row >= 3 {
                            return Err(Problem::Errors.into());
                        }
                        // The same command may be right after a new login.
                        last = None;
                    }
                }
                if module == Module::Scrapbook && command != Command::ViewScrapbook {
                    let hour = now - chrono::Duration::hours(1);
                    mem.lookups.retain(|t| *t > hour);
                    mem.lookups.push_back(now);
                    if let Some(asked) = search {
                        asked.lookups.clone_from(&mem.lookups);
                    }
                    if let Some((_, n)) = &mut mem.good {
                        *n += 1;
                    }
                    s.forget_players();
                    mem.viewed.clear();
                    // Who was judged does not need another look.
                    let Memory {
                        hunted, not_again, ..
                    } = &mut *mem;
                    hunted.retain(|name| not_again.contains(name));
                }
                if let Some(before) = dungeon.filter(|_| s_saved) {
                    let after = s.state().and_then(runs::view);
                    s.note_dungeon(&command, before.as_ref(), after.as_ref());
                    // Often enough: after every floor.
                    if matches!(command, Command::LegendaryDungeonPickDoor { .. }) {
                        mem.learned = None;
                    }
                }
                if s_saved {
                    if series.as_ref().is_none_or(|x| x.points == 0) {
                        s.save();
                    }
                    if let Some(n) = steps.get_mut(&module).filter(|_| !is_lookup(&command)) {
                        *n = n.saturating_sub(1);
                    }
                    if limits.once && !is_lookup(&command) && mem.today.undressed.is_empty() {
                        log("Step done");
                        return Ok(Pause { ..Pause::default() });
                    }
                }
                if stuck {
                    log(&format!("The state does not change any more: {text}"));
                    if !limits.visit {
                        bail!("stuck: {text}");
                    }
                    let answer = watch::answer(mem.reloaded, now);
                    if answer == Stuck::Off {
                        mem.today.blocked.insert(STUCK.into(), text.clone());
                        s.keep_today(&mem.today);
                    }
                    return Ok(Pause {
                        why: text,
                        stuck: Some(answer),
                        ..Pause::default()
                    });
                }
            }
            (Some(module), Decision::Halt(why)) => {
                log(&format!("{module:?} stops, unknown state: {why}"));
                if module == Module::Legendary {
                    // The next visit tries it all again.
                    mem.no_effect.clear();
                }
                block(s, mem, module, why, now);
            }
            (_, Decision::WaitUntil(t, why)) => {
                let wait = (t - Local::now()).to_std().unwrap_or_default();
                if wait >= Duration::from_secs(60) {
                    mem.watch.calm();
                }
                if limits.visit && wait > VISIT_WAIT {
                    log(&format!("Nothing due: {why}"));
                    return Ok(Pause {
                        until: Some(t),
                        why,
                        ..Pause::default()
                    });
                }
                let wait = wait.min(MAX_SLEEP).min(time_left());
                announce(t, &why);
                log(&format!("Waiting {} s ({why})", wait.as_secs()));
                nap(s, &on_disk, wait, &limits.leave).await;
                refresh = true;
            }
            (_, Decision::Nothing(why) | Decision::Rest(why) | Decision::Halt(why)) => {
                mem.watch.calm();
                if limits.visit {
                    log(&format!("Nothing due: {why}"));
                    return Ok(Pause {
                        why,
                        ..Pause::default()
                    });
                }
                let wait = MAX_SLEEP.min(time_left());
                announce(Local::now() + wait, &why);
                log(&format!("Waiting {} s ({why})", wait.as_secs()));
                nap(s, &on_disk, wait, &limits.leave).await;
                refresh = true;
            }
            (None, Decision::Do(_)) => bail!("action without a module"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;
    use sf_api::{command::ExpeditionSetting, gamestate::items::ItemType};

    /// A tiny stand-in for the server. Like the real session it drops the
    /// state after an error and restores it with the next command.
    struct Fake {
        gs: GameState,
        logged_in: bool,
        sent: Vec<Command>,
        fail: fn(&Command) -> bool,
        eat_mushroom: bool,
        broken_equip: bool,
        /// New settings that show up after this many commands.
        edit: Option<(usize, Config)>,
        /// What the server says when something fails.
        error: fn(usize) -> &'static str,
        /// Who can be looked at, and the list of the server.
        people: Vec<sf_api::gamestate::social::OtherPlayer>,
        list: String,
        /// How many players were known when the list was last kept.
        kept: std::cell::Cell<usize>,
        /// How often the state was saved, and after how many commands.
        saved: std::cell::Cell<(usize, usize)>,
        /// How long an answer takes.
        answer: Duration,
        /// Training fails from this command on.
        fail_from: Option<usize>,
        /// Training is refused at this command, but the session goes on.
        busy: fn(usize) -> bool,
    }
    impl Fake {
        fn new() -> Self {
            let mut gs = state();
            gs.tavern.questing_preference = ExpeditionSetting::PreferQuests;
            Self {
                gs,
                logged_in: true,
                sent: vec![],
                fail: |_| false,
                eat_mushroom: false,
                broken_equip: false,
                edit: None,
                error: |_| "fake error",
                people: vec![],
                list: "{}".into(),
                kept: Default::default(),
                saved: Default::default(),
                answer: Duration::ZERO,
                fail_from: None,
                busy: |_| false,
            }
        }
        fn count(&self, f: fn(&Command) -> bool) -> usize {
            self.sent.iter().filter(|c| f(c)).count()
        }
    }
    impl Game for Fake {
        fn players(&self) -> Cache {
            serde_json::from_str(&self.list).unwrap()
        }
        fn forget_players(&mut self) {
            self.gs.lookup = Default::default();
        }
        fn keep_players(&self, players: &Cache) {
            self.kept.set(players.queue.len());
        }
        fn save(&self) {
            self.saved.set((self.saved.get().0 + 1, self.sent.len()));
        }
        fn state(&self) -> Option<&GameState> {
            self.logged_in.then_some(&self.gs)
        }
        fn config(&self) -> Option<anyhow::Result<Config>> {
            let (after, cfg) = self.edit.as_ref()?;
            (self.sent.len() >= *after).then(|| Ok(cfg.clone()))
        }
        async fn send(&mut self, cmd: &Command) -> Result<(), String> {
            sleep(self.answer).await;
            self.sent.push(cmd.clone());
            let late = self.fail_from.is_some_and(|n| self.sent.len() >= n);
            if is_training(cmd) && (self.busy)(self.sent.len()) {
                return Err((self.error)(self.sent.len()).into());
            }
            if (self.fail)(cmd) || late && is_training(cmd) {
                let error = (self.error)(self.sent.len());
                self.logged_in = is_offline(error);
                return Err(error.into());
            }
            self.logged_in = true;
            let gs = &mut self.gs;
            let now = Local::now();
            match cmd {
                Command::ViewPlayer { ident } => {
                    if let Some(p) = self.people.iter().find(|p| p.name == *ident) {
                        let mut raw = serde_json::to_value(&gs.lookup).unwrap();
                        let id = p.player_id;
                        raw["players"][id.to_string()] = serde_json::to_value(p).unwrap();
                        raw["name_to_id"][ident] = id.into();
                        gs.lookup = serde_json::from_value(raw).unwrap();
                    }
                }
                Command::BuyBeer => {
                    gs.character.mushrooms -= 1;
                    gs.tavern.beer_drunk += 1;
                }
                Command::IncreaseAttribute { attribute, .. } => {
                    let c = &mut gs.character;
                    c.silver -= training::cost(c.attribute_times_bought[*attribute]);
                    c.attribute_times_bought[*attribute] += 1;
                    c.attribute_basis[*attribute] += 1;
                }
                Command::BuyMount { mount } => {
                    gs.character.silver -= mount.cost().silver;
                    gs.character.mount = Some(*mount);
                }
                Command::BuyShop {
                    shop_pos, new_pos, ..
                } => {
                    let offer = &mut gs.shops[shop_pos.typ].items[shop_pos.pos];
                    let item = offer.clone();
                    offer.mushroom_price = 1;
                    gs.character.silver -= u64::from(item.price);
                    gs.character.inventory.backpack[new_pos.position] = Some(item);
                }
                Command::Equip {
                    from_pos, to_slot, ..
                } if !self.broken_equip => {
                    let c = &mut gs.character;
                    std::mem::swap(
                        &mut c.inventory.backpack[from_pos.position],
                        &mut c.equipment.0[*to_slot],
                    );
                }
                Command::PlayerItemMove { from, to, .. } => {
                    let c = &mut gs.character;
                    let slot = c.equipment.0.values_mut().nth(from.position).unwrap();
                    c.inventory.backpack[to.position] = slot.take();
                }
                Command::Fight { .. } => {
                    gs.arena.next_free_fight = Some(now + chrono::Duration::minutes(10));
                }
                Command::SellShop { item_pos, .. } => {
                    gs.character.inventory.backpack[item_pos.position] = None;
                    gs.character.silver += 1;
                }
                Command::UsePotion { from, .. } => {
                    let c = &mut gs.character;
                    let item = c.inventory.backpack[from.position].take();
                    if let Some(ItemType::Potion(p)) = item.map(|i| i.typ) {
                        c.active_potions[0] = Some(p);
                    }
                }
                Command::StartQuest { quest_pos, .. } => {
                    let secs = gs.tavern.quests[*quest_pos].base_length;
                    gs.tavern.thirst_for_adventure_sec -= secs;
                    gs.tavern.current_action = CurrentAction::Quest {
                        quest_idx: *quest_pos as u8,
                        busy_until: now,
                    };
                }
                Command::FinishQuest { .. } => {
                    gs.character.silver += 60;
                    gs.character.experience += 200;
                    gs.tavern.current_action = CurrentAction::Idle;
                }
                Command::StartWork { hours } => {
                    gs.tavern.current_action = CurrentAction::CityGuard {
                        hours: *hours,
                        busy_until: now + chrono::Duration::hours(1),
                    };
                }
                _ => {}
            }
            if self.eat_mushroom {
                gs.character.mushrooms -= 1;
            }
            Ok(())
        }
    }
    fn live() -> Config {
        let mut cfg = cfg();
        cfg.play.silver_reserve_pct = 0;
        cfg
    }
    fn limits(actions: u32, minutes: u64) -> Limits {
        Limits {
            max_actions: Some(actions),
            max_minutes: Some(minutes),
            ..Limits::default()
        }
    }
    #[tokio::test(start_paused = true)]
    async fn the_list_of_players_is_kept_at_the_limit() {
        let mut g = Fake::new();
        g.gs.character.level = 20;
        g.gs.character.scrapbook = Some(sf_api::gamestate::unlockables::ScrapBook {
            items: Default::default(),
            monster: Default::default(),
        });
        g.gs.hall_of_fames.players_total = 51;
        g.gs.hall_of_fames.players = vec![sf_api::gamestate::social::HallOfFamePlayer {
            name: "someone".into(),
            level: 5,
            ..Default::default()
        }];
        let limits = Limits {
            only: Some(Module::Scrapbook),
            ..limits(1, 10)
        };
        g.gs.character.rank = 1;
        run(&mut g, &live(), limits).await.unwrap();
        assert_eq!(g.sent.last(), Some(&Command::HallOfFamePage { page: 0 }));
        assert_eq!(g.kept.get(), 1);
    }

    /// The weapon comes off, the fight is won, the weapon goes back on. Also if the
    /// visit is over in the middle of it.
    #[tokio::test(start_paused = true)]
    async fn fights_bare_handed_and_gets_dressed_again() {
        use super::super::tasks::tests as tasks;
        use sf_api::gamestate::{items::EquipmentSlot, rewards::TaskType};
        let is_fight = |c: &Command| matches!(c, Command::Fight { .. });
        for (most, fights) in [(20, 1), (2, 0)] {
            let mut g = Fake::new();
            g.gs = tasks::with_task(TaskType::WinFightsBareHands, 1);
            g.people = vec![tasks::weak(&g.gs)];
            let weapon = g.gs.character.equipment.0[EquipmentSlot::Weapon].clone();
            let mut cfg = live();
            cfg.play.tasks = true;
            cfg.play.order = vec![Module::Tasks];
            // The first step looks at the opponent, the second takes the weapon off.
            let limits = Limits {
                visit: true,
                ..limits(most, 60)
            };
            run(&mut g, &cfg, limits).await.unwrap();
            assert_eq!(g.count(is_fight), fights, "{:?}", g.sent);
            assert_eq!(g.count(|c| matches!(c, Command::PlayerItemMove { .. })), 1);
            let c = &g.gs.character;
            assert_eq!(
                c.equipment.0[EquipmentSlot::Weapon]
                    .as_ref()
                    .map(|i| i.command_ident()),
                weapon.map(|i| i.command_ident())
            );
            assert!(matches!(g.sent.last(), Some(Command::Equip { .. })));
        }
    }

    /// After a crash the next visit starts with getting dressed, even at night and
    /// with the area off.
    #[tokio::test(start_paused = true)]
    async fn what_an_interrupted_visit_took_off_goes_back_on() {
        use sf_api::gamestate::items::EquipmentSlot;
        let mut g = Fake::new();
        g.gs.character.inventory.backpack.fill(None);
        let item = g.gs.character.equipment.0[EquipmentSlot::Weapon].take();
        let item = item.unwrap();
        g.gs.character.inventory.backpack[1] = Some(item.clone());
        let mut mem = Memory::default();
        mem.today.date = Some(Local::now().date_naive());
        mem.today
            .undressed
            .push(crate::today::Undressed::new(EquipmentSlot::Weapon, &item));
        let mut cfg = live();
        cfg.play.tasks = false;
        (cfg.play.items, cfg.play.equip_items) = (false, false);
        cfg.play.play_days.clear();
        let visit = Limits {
            visit: true,
            ..Limits::default()
        };
        run_with(&mut g, &cfg, visit, &mut mem).await.unwrap();
        assert_eq!(
            g.count(|c| matches!(c, Command::Equip { .. })),
            1,
            "{:?}",
            g.sent
        );
        assert!(mem.today.undressed.is_empty());
    }

    /// Seen live: every look of the scrapbook made the arena forget whom it had
    /// looked at, so it asked for the same eight players for hours.
    #[tokio::test(start_paused = true)]
    async fn nobody_is_looked_at_again_and_again() {
        use sf_api::gamestate::{social::OtherPlayer, unlockables::ScrapBook};
        let mut g = Fake::new();
        g.gs.character.level = 20;
        g.gs.character.rank = 1;
        g.gs.character.scrapbook = Some(ScrapBook {
            items: Default::default(),
            monster: Default::default(),
        });
        g.gs.arena.next_free_fight = Some(Local::now() - chrono::Duration::minutes(1));
        // On the list they are weak, but they have grown since.
        let mut cache = Cache::default();
        for n in 0..30 {
            let mut p = OtherPlayer {
                player_id: 100 + n,
                name: format!("player{n}"),
                level: 1,
                class: g.gs.character.class,
                ..OtherPlayer::default()
            };
            p.equipment = g.gs.character.equipment.clone();
            for i in p.equipment.0.values_mut().flatten() {
                i.attributes = Default::default();
            }
            let mut seen = Fake::new();
            seen.people = vec![p.clone()];
            let look = Command::ViewPlayer {
                ident: p.name.clone(),
            };
            seen.send(&look).await.unwrap();
            assert!(cache.learn(&look, &seen.gs, Local::now()));
            p.level = 500;
            for a in p.attribute_basis.values_mut() {
                *a = 100_000;
            }
            g.people.push(p);
        }
        for n in 0..500 {
            cache.queue.push_back((format!("stranger{n}"), 5));
        }
        g.list = serde_json::to_string(&cache).unwrap();
        let mut cfg = live();
        cfg.play.order = vec![Module::Arena, Module::Scrapbook];
        cfg.play.scrapbook_crawl = true;
        cfg.play.scrapbook = true;
        run(&mut g, &cfg, limits(400, 60)).await.unwrap();
        let looks = |start: &str| {
            let mut all: Vec<_> = g
                .sent
                .iter()
                .filter_map(|c| match c {
                    Command::ViewPlayer { ident } if ident.starts_with(start) => Some(ident),
                    _ => None,
                })
                .collect();
            let n = all.len();
            all.sort();
            all.dedup();
            (n, all.len())
        };
        let (asked, different) = looks("player");
        assert!((1..=24).contains(&asked), "{asked}");
        assert_eq!(asked, different, "{:?}", g.sent);
        assert!(looks("stranger").0 > 20, "the scrapbook goes on");
        assert!(g.count(|c| *c == Command::CheckArena) <= 3);
    }

    #[tokio::test(start_paused = true)]
    async fn the_watchdog_reloads_once_and_then_stops() {
        let cfg = live();
        let mut mem = Memory::default();
        for stuck in [Stuck::Reload, Stuck::Off] {
            let mut g = Fake::new();
            g.gs.tavern.thirst_for_adventure_sec = 0;
            let mut cfg = cfg.clone();
            cfg.play.order = vec![Module::Arena];
            for _ in 0..cfg.watchdog_repeats {
                mem.watch
                    .idle_step(&Command::CheckArena, &cfg, Local::now());
            }
            let visit = Limits {
                visit: true,
                ..limits(50, 60)
            };
            let end = run_with(&mut g, &cfg, visit, &mut mem).await.unwrap();
            assert_eq!(end.stuck, Some(stuck), "{:?}", g.sent);
            assert_eq!(end.why, "Look at the arena");
            let shown = mem.today.blocked.get(STUCK).map(String::as_str);
            assert_eq!(shown.is_some(), stuck == Stuck::Off);
            // What the daemon does.
            mem = Memory {
                reloaded: Some(Local::now()),
                ..Memory::default()
            };
        }
    }

    #[tokio::test(start_paused = true)]
    async fn trouble_is_written_down_for_the_user() {
        let mut g = Fake::new();
        g.fail = is_training;
        let mut mem = Memory::default();
        run_with(&mut g, &live(), limits(20, 600), &mut mem)
            .await
            .unwrap();
        assert_eq!(mem.today.blocked["Training"], "fake error");
        assert_eq!(mem.today.blocked.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_ends_the_visit_before_the_next_step() {
        let mut g = Fake::new();
        let l = limits(10, 10);
        l.leave.store(true, Ordering::Relaxed);
        assert!(run(&mut g, &live(), l).await.is_ok());
        assert!(g.sent.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn points_in_a_row_are_bought_quickly() {
        let mut g = Fake::new();
        g.gs.character.silver = 10_000;
        let only = Limits {
            only: Some(Module::Training),
            ..limits(21, 60)
        };
        let start = Instant::now();
        run(&mut g, &live(), only).await.unwrap();
        assert_eq!(g.count(is_training), 21);
        // The first one after a normal pause, the others as fast as the server.
        let secs = start.elapsed().as_secs_f32();
        assert!((3.0..=9.0).contains(&secs), "{secs}");
        assert_eq!(g.saved.get().1, 21, "the last point is saved");
    }

    #[tokio::test(start_paused = true)]
    async fn a_long_series_looks_up_every_second() {
        let mut g = Fake::new();
        g.gs.character.silver = 50_000_000;
        g.answer = Duration::from_millis(100);
        let mut new = live();
        new.play.training = false;
        g.edit = Some((25, new));
        let only = Limits {
            only: Some(Module::Training),
            ..limits(500, 60)
        };
        let mut mem = Memory::default();
        run_with(&mut g, &live(), only, &mut mem).await.unwrap();
        // Switched off in the middle, noticed at the next look.
        let points = g.count(is_training);
        assert!((25..=36).contains(&points), "{points}");
        let (saves, sent) = g.saved.get();
        assert!(saves <= 10, "{saves}");
        assert_eq!(sent, g.sent.len());
        assert_eq!(mem.today.steps as usize, points);
    }

    #[tokio::test(start_paused = true)]
    async fn an_error_ends_the_series() {
        let mut g = Fake::new();
        g.gs.character.silver = 50_000_000;
        g.fail_from = Some(10);
        let only = Limits {
            only: Some(Module::Training),
            ..limits(500, 60)
        };
        let mut mem = Memory::default();
        run_with(&mut g, &live(), only, &mut mem).await.unwrap();
        // Two errors pause the area, with nine points before them.
        assert_eq!(g.count(is_training), 11);
        assert_eq!(mem.today.steps, 9);
        assert_eq!(mem.today.blocked["Training"], "fake error");
    }

    #[tokio::test(start_paused = true)]
    async fn too_fast_for_the_server_means_slower_not_a_pause() {
        let run_busy = |busy: fn(usize) -> bool| async move {
            let mut g = Fake::new();
            g.gs.character.silver = 50_000_000;
            g.busy = busy;
            g.error = |_| "Server responded with error: cannot do this right now";
            let only = Limits {
                only: Some(Module::Training),
                ..limits(100, 60)
            };
            let mut mem = Memory::default();
            run_with(&mut g, &live(), only, &mut mem).await.unwrap();
            (g, mem)
        };
        let (g, mem) = run_busy(|n| n % 20 == 0).await;
        assert!(mem.today.blocked.is_empty(), "{:?}", mem.today.blocked);
        assert!(mem.today.steps >= 90, "{}", mem.today.steps);
        let at = g.sent.iter().position(|c| *c == Command::Update);
        assert_eq!(at, Some(20), "looks again first");
        // If it never gets through, it is an error like any other.
        let (g, mem) = run_busy(|_| true).await;
        assert!(mem.today.blocked.contains_key("Training"));
        assert_eq!(g.count(is_training), TOO_FAST as usize + 2);
    }

    fn is_quest(c: &Command) -> bool {
        matches!(c, Command::FinishQuest { .. })
    }

    #[tokio::test(start_paused = true)]
    async fn many_small_purchases_leave_the_daily_share() {
        let mut cfg = live();
        cfg.play.silver_reserve_pct = 50;
        let mut g = Fake::new();
        g.gs.character.silver = 5_000;
        let only = Limits {
            only: Some(Module::Training),
            ..limits(500, 6000)
        };
        run(&mut g, &cfg, only).await.unwrap();
        assert!(g.count(is_training) > 1);
        assert!(g.gs.character.silver >= 2_500, "{}", g.gs.character.silver);
    }

    #[tokio::test(start_paused = true)]
    async fn beers_stop_at_the_budget_and_at_the_floor() {
        let beers = |per_day, keep| async move {
            let mut g = Fake::new();
            g.gs.tavern.thirst_for_adventure_sec = 0;
            g.gs.tavern.beer_max = 10;
            let mut cfg = live();
            cfg.mushrooms = crate::mushrooms::Mushrooms {
                per_day,
                keep,
                beer: 10,
                ..Default::default()
            };
            let only = Limits {
                only: Some(Module::Tavern),
                ..limits(60, 600)
            };
            let mut mem = Memory::default();
            run_with(&mut g, &cfg, only, &mut mem).await.unwrap();
            let n = g.count(|c| *c == Command::BuyBeer);
            assert_eq!(mem.today.mushrooms_spent as usize, n);
            assert_eq!(g.gs.character.mushrooms as usize, 30 - n);
            n
        };
        assert_eq!(beers(0, 0).await, 0);
        assert_eq!(beers(4, 0).await, 4);
        assert_eq!(beers(100, 27).await, 3);
    }

    #[test]
    fn a_higher_price_than_booked_is_an_alarm() {
        let old = Snapshot::new(&state());
        let mut new = old.clone();
        new.mushrooms -= 1;
        assert!(check_mushrooms(&Command::BuyBeer, &old, &new).is_ok());
        new.mushrooms -= 1;
        assert!(check_mushrooms(&Command::BuyBeer, &old, &new).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn steps_keep_every_area_within_its_number() {
        let mut g = Fake::new();
        let steps = Limits {
            steps: vec![(Module::Training, 2)],
            ..limits(100, 600)
        };
        run(&mut g, &live(), steps).await.unwrap();
        assert_eq!(g.count(is_training), 2);
        assert_eq!(g.sent.len(), 2, "no other area: {:?}", g.sent);
    }

    #[tokio::test(start_paused = true)]
    async fn a_visit_ends_with_the_next_timer_and_gives_way() {
        let visit = Limits {
            visit: true,
            ..limits(100, 600)
        };
        let mut g = Fake::new();
        // Nothing but a quest that takes longer than a visit.
        let end = Local::now() + chrono::Duration::hours(1);
        g.gs.tavern.current_action = CurrentAction::Quest {
            quest_idx: 0,
            busy_until: end,
        };
        let mut cfg = live();
        cfg.play.order.rotate_right(2);
        cfg.play.use_glasses = false;
        let mut mem = Memory::default();
        let next = run_with(&mut g, &cfg, visit.clone(), &mut mem)
            .await
            .unwrap();
        assert!(
            next.until.is_some_and(|t| t >= end) && !next.more,
            "{next:?}"
        );
        assert_eq!(g.sent[0], Command::Update, "the old state is refreshed");

        // Someone else plays: one try, then leave.
        let mut g = Fake::new();
        g.fail = |_| true;
        let e = run_with(&mut g, &cfg, visit.clone(), &mut mem)
            .await
            .unwrap_err();
        assert!(e.is::<Problem>());
        assert_eq!(g.sent.len(), 1);

        // Lost mushrooms are no reason to try again.
        let mut g = Fake::new();
        g.eat_mushroom = true;
        let e = run_with(&mut g, &live(), visit, &mut Memory::default()).await;
        assert!(!e.unwrap_err().is::<Problem>());
    }

    const OFFLINE: &str = "Could not communicate with the server";

    /// Reported by a user: a lost answer stopped the Legendary Dungeon.
    #[tokio::test(start_paused = true)]
    async fn a_lost_answer_is_tried_again() {
        assert!(is_offline(OFFLINE));
        let visit = Limits {
            visit: true,
            ..limits(20, 600)
        };
        let problem = |e: anyhow::Error| e.downcast::<Problem>().unwrap();

        // One step that never gets through. The others go on.
        let mut g = Fake::new();
        g.fail = is_training;
        g.error = |_| OFFLINE;
        let mut mem = Memory::default();
        run_with(&mut g, &live(), visit.clone(), &mut mem)
            .await
            .unwrap();
        let at = g.sent.iter().position(is_training).unwrap();
        assert_eq!(g.sent[at + 1], Command::Update, "look again first");
        // Once for the line, then the two errors that pause every area.
        assert_eq!(g.count(is_training), 3);
        assert!(mem.today.blocked.contains_key("Training"));
        assert!(g.count(is_quest) > 0);

        // The whole line is dead: some tries, then the next visit.
        let mut g = Fake::new();
        g.fail = |_| true;
        g.error = |_| OFFLINE;
        let start = Instant::now();
        let mut mem = Memory::default();
        let e = run_with(&mut g, &live(), visit.clone(), &mut mem).await;
        assert_eq!(problem(e.unwrap_err()), Problem::Network);
        assert_eq!(g.sent, vec![Command::Update; 4]);
        assert!(start.elapsed() >= Duration::from_secs(100));
        assert!(mem.today.blocked.is_empty());

        // Somebody else logged in meanwhile: give way at once.
        let mut g = Fake::new();
        g.fail = |_| true;
        g.error = |n| if n == 1 { OFFLINE } else { "sessionid invalid" };
        let e = run_with(&mut g, &live(), visit, &mut Memory::default()).await;
        assert_eq!(problem(e.unwrap_err()), Problem::Conflict);
        assert_eq!(g.sent.len(), 2);
    }

    /// The state does not tell every requirement of the late areas, so the bot
    /// must get past a refused building and must see that a step did something.
    #[tokio::test(start_paused = true)]
    async fn late_areas_try_the_next_thing_after_a_refusal() {
        use sf_api::gamestate::fortress::*;
        let mut g = Fake::new();
        g.gs.character.level = 30;
        let mut f = Fortress::default();
        f.buildings[FortressBuildingType::Fortress].level = 1;
        for b in f.buildings.values_mut() {
            b.upgrade_cost.wood = 1;
        }
        f.resources[FortressResourceType::Wood].current = 10;
        g.gs.fortress = Some(f);
        g.fail = |c| {
            let f_type = FortressBuildingType::LaborersQuarters;
            *c == Command::FortressBuild { f_type }
        };
        let only = Limits {
            only: Some(Module::Fortress),
            ..limits(20, 60)
        };
        run(&mut g, &live(), only).await.unwrap();
        let built: Vec<_> = g
            .sent
            .iter()
            .filter_map(|c| match c {
                Command::FortressBuild { f_type } => Some(*f_type),
                _ => None,
            })
            .collect();
        use FortressBuildingType::{LaborersQuarters, WoodcuttersHut};
        // The fake never really builds. The second try of the same command
        // without any change pauses the area.
        assert_eq!(built, [LaborersQuarters, WoodcuttersHut]);
        assert_eq!(g.count(|c| matches!(c, Command::Update)), 1);
    }

    /// Reported by a user: one refused step of the fortress must not stop the rest.
    #[tokio::test(start_paused = true)]
    async fn a_refused_step_is_left_out_and_the_area_goes_on() {
        use sf_api::gamestate::fortress::*;
        let mut g = Fake::new();
        g.gs.character.level = 30;
        let mut f = Fortress::default();
        f.buildings[FortressBuildingType::Smithy].level = 5;
        f.resources[FortressResourceType::Wood].current = 10;
        for u in f.units.values_mut() {
            (u.count, u.level, u.upgrade_next_lvl) = (1, 60, 70);
            u.upgrade_cost.wood = 1;
        }
        f.hall_of_knights_upgrade_price.wood = 1;
        g.gs.fortress = Some(f);
        g.gs.guild = Some(Default::default());
        g.fail = |c| matches!(c, Command::FortressUpgradeUnit { .. });
        let only = Limits {
            only: Some(Module::Fortress),
            ..limits(20, 60)
        };
        let mut mem = Memory::default();
        // The fake does nothing for the hall either, so stop right after it.
        let one = Limits {
            max_actions: Some(2),
            ..only
        };
        let mut cfg = live();
        cfg.play.fortress_hall = true;
        run_with(&mut g, &cfg, one, &mut mem).await.unwrap();
        assert_eq!(
            g.count(|c| matches!(c, Command::FortressUpgradeUnit { .. })),
            1
        );
        assert_eq!(g.sent.last(), Some(&Command::FortressUpgradeHallOfKnights));
        let keys: Vec<_> = mem.today.blocked.keys().collect();
        assert_eq!(keys, ["skip Fortress"]);
        assert!(!mem.rests(Module::Fortress, Local::now()));
        // A finished building may be what was missing.
        let f_type = FortressBuildingType::Smithy;
        let done = Command::FortressBuildFinish {
            f_type,
            mushrooms: 0,
        };
        remember(&mut mem, &done);
        assert!(mem.refused.is_empty());
    }

    /// Reported by a user: one ignored step in a room paused the whole dungeon.
    #[tokio::test(start_paused = true)]
    async fn an_ignored_step_in_the_dungeon_is_followed_by_another_one() {
        use sf_api::gamestate::legendary_dungeon::LegendaryDungeon;
        let mut active = serde_json::to_value(LegendaryDungeon::default()).unwrap();
        for (key, value) in [
            ("stage", serde_json::json!("RoomInteracted")),
            ("room_type", serde_json::json!("Encounter")),
            ("encounter", serde_json::json!("WarriorSkeleton")),
            ("max_hp", serde_json::json!(100)),
        ] {
            active[key] = value;
        }
        let mut g = Fake::new();
        g.gs.legendary_dungeon = serde_json::from_value(serde_json::json!({
            "theme": "LordOfTheThings",
            "start": "2026-01-01T00:00:00+01:00",
            "end": "2099-01-01T00:00:00+01:00",
            "close": "2099-01-02T00:00:00+01:00",
            "active": active,
        }))
        .unwrap();
        let only = Limits {
            only: Some(Module::Legendary),
            ..limits(5, 60)
        };
        let mut mem = Memory::default();
        run_with(&mut g, &live(), only, &mut mem).await.unwrap();
        // The fake ignores everything, so each one is tried once.
        assert_eq!(
            g.sent,
            [
                Command::LegendaryDungeonMonsterCollectKey,
                Command::LegendaryDungeonForcedContinue,
                Command::LegendaryDungeonMonsterEscape,
                Command::LegendaryDungeonEncounterLeave,
                Command::LegendaryDungeonRoomLeave,
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn plays_until_the_action_limit() {
        let mut g = Fake::new();
        run(&mut g, &live(), limits(60, 600)).await.unwrap();
        assert!(g.count(is_training) >= 5, "{:?}", g.sent);
        assert!(g.count(is_quest) >= 5, "{:?}", g.sent);
        assert_eq!(g.sent[0], Command::BuyMount { mount: Mount::Cow });
        assert_eq!(g.gs.character.mushrooms, 30);
    }

    #[tokio::test(start_paused = true)]
    async fn works_when_thirst_is_gone_and_respects_the_time_limit() {
        let mut g = Fake::new();
        g.gs.tavern.thirst_for_adventure_sec = 0;
        g.gs.character.level = 12;
        let start = Instant::now();
        run(&mut g, &live(), limits(1000, 40)).await.unwrap();
        assert_eq!(g.count(|c| matches!(c, Command::StartWork { .. })), 1);
        let minutes = start.elapsed().as_secs_f64() / 60.0;
        assert!((39.9..41.0).contains(&minutes), "{minutes}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_module_pauses_and_the_rest_goes_on() {
        let mut g = Fake::new();
        g.fail = is_training;
        run(&mut g, &live(), limits(20, 600)).await.unwrap();
        assert_eq!(g.count(is_training), 2);
        assert!(g.count(is_quest) >= 5);
    }

    #[tokio::test(start_paused = true)]
    async fn stops_on_a_dead_server_and_a_lost_mushroom() {
        let mut g = Fake::new();
        g.fail = |_| true;
        assert!(run(&mut g, &live(), limits(50, 600)).await.is_err());
        assert!(g.sent.len() <= 4, "{:?}", g.sent);

        let mut g = Fake::new();
        g.eat_mushroom = true;
        assert!(run(&mut g, &live(), limits(50, 600)).await.is_err());
        assert_eq!(g.sent.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn wears_bought_gear_and_pauses_if_that_fails() {
        let rich = || {
            let mut g = Fake::new();
            g.gs.character.silver = 5_000;
            for n in g.gs.character.attribute_times_bought.values_mut() {
                *n = 60;
            }
            g
        };
        let mut g = rich();
        run(&mut g, &live(), limits(40, 600)).await.unwrap();
        assert!(
            g.count(|c| matches!(c, Command::Equip { .. })) >= 1,
            "{:?}",
            g.sent
        );

        let mut g = rich();
        g.broken_equip = true;
        let mut mem = Memory::default();
        let end = run_with(&mut g, &live(), limits(40, 600), &mut mem).await;
        assert!(end.is_ok());
        assert_eq!(g.count(|c| matches!(c, Command::Equip { .. })), 1);
        assert!(mem.today.blocked["Items"].starts_with("no effect: "));
        assert!(g.count(is_quest) >= 5, "the rest goes on: {:?}", g.sent);
    }

    #[test]
    fn expedition_progress_is_a_visible_effect() {
        let on_floor = |floor: u8| {
            let mut v = serde_json::to_value(state()).unwrap();
            v["tavern"]["expeditions"]["active"] = serde_json::json!({
                "items": [null, null, null, null],
                "target_thing": "ToiletPaper", "target_current": 0,
                "target_amount": 3, "current_floor": floor, "heroism": 0,
                "floor_stage": 1, "rewards": [], "halftime_for_boss_id": 0,
                "boss": {"id": 0, "items": 0},
                "encounters": [{"typ": "ToiletPaper", "heroism": 0}],
                "busy_until": null, "busy_since": null
            });
            Snapshot::new(&serde_json::from_value(v).unwrap())
        };
        assert_eq!(on_floor(1), on_floor(1));
        assert_ne!(on_floor(1), on_floor(2));
    }

    #[test]
    fn notices_lost_mushrooms_and_missing_effects() {
        let old = Snapshot::new(&state());
        let train = Command::IncreaseAttribute {
            attribute: AttributeType::Luck,
            increase_to: 14,
        };
        assert!(check_effect(&Command::Update, &old, &old).is_ok());
        assert!(check_effect(&train, &old, &old).is_err());
        let mut new = old.clone();
        new.basis[4] += 1;
        assert!(check_effect(&train, &old, &new).is_ok());
        new.mushrooms -= 1;
        assert!(check_mushrooms(&train, &old, &new).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn new_settings_count_without_a_restart() {
        let mut new = live();
        new.play.training = false;
        let mut g = Fake::new();
        g.gs.character.silver = 100_000;
        g.edit = Some((0, new));
        run(&mut g, &live(), limits(30, 600)).await.unwrap();
        assert_eq!(g.count(is_training), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_step_by_hand_stays_in_its_area() {
        let only = |once| Limits {
            only: Some(Module::Training),
            once,
            ..limits(25, 20)
        };
        let mut g = Fake::new();
        g.gs.character.silver = 500;
        run(&mut g, &live(), only(true)).await.unwrap();
        assert_eq!((g.sent.len(), g.count(is_training)), (1, 1));

        let mut g = Fake::new();
        g.gs.character.silver = 500;
        run(&mut g, &live(), only(false)).await.unwrap();
        assert!(g.sent.len() > 1 && g.count(is_training) == g.sent.len());
        // Nothing to do is an end, not a wait.
        g.sent.clear();
        g.gs.character.silver = 0;
        run(&mut g, &live(), only(false)).await.unwrap();
        assert!(g.sent.is_empty());
    }
}
