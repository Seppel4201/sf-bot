//! Local web GUI. Listens on this Mac only. It reads the saved state and the
//! log, edits config.toml and starts or stops `run` as its own process.
use crate::{
    account::Account,
    bot,
    config::Config,
    creds, login, profiles,
    settings::{self, CharacterFile, Settings, Store},
    startup,
    today::Today,
};
use anyhow::{bail, ensure, Context, Result};
use axum::{
    extract::{Path, Query, Request},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sf_api::gamestate::{
    character::Class,
    legendary_dungeon::LegendaryDungeonStatus,
    tavern::{AvailableTasks, CurrentAction, ExpeditionStage},
    unlockables::HellevatorStatus,
    GameState,
};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    process::Stdio,
    sync::{Mutex, OnceLock},
};

const PAGE: &str = include_str!("index.html");
const TEXTS: &str = include_str!("lang.js");
const SEARCH: &str = include_str!("search.js");
const LOCK: &str = "logs/run.lock";
const PLAYERS: &str = "logs/run.players.json";
const STOP: &str = "logs/stop";
/// One file for every character that should start over.
const RELOAD: &str = "logs/reload";

/// Held by `run` as long as it lives. Who plays is in a second file, because
/// Windows does not let others read a locked one.
pub fn lock_run() -> Result<fs::File> {
    fs::create_dir_all("logs")?;
    let f = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(LOCK)?;
    if f.try_lock().is_err() {
        bail!("another run is already active");
    }
    fs::write(PLAYERS, "{}")?;
    let _ = fs::remove_file(DAEMON);
    // A stop request for an earlier run does not count.
    let _ = fs::remove_file(STOP);
    let _ = fs::remove_dir_all(RELOAD);
    Ok(f)
}

/// Exists while everybody who is switched on plays.
const DAEMON: &str = "logs/run.daemon";
/// The bot was stopped for an update and goes on after it.
const RESUME: &str = "logs/run.resume";

pub fn note_daemon() {
    let _ = fs::write(DAEMON, "");
}
/// Not a single step by hand.
pub fn plays_by_itself() -> bool {
    is_running() && std::path::Path::new(DAEMON).exists()
}
pub fn resume_later() {
    let _ = fs::write(RESUME, "");
}
/// Goes on after an update. Otherwise the accounts with auto login play right away.
pub async fn begin() {
    crate::autostart::refresh();
    let wanted = fs::remove_file(RESUME).is_ok();
    let result = match crate::update::is_restart() {
        true if wanted => start_all().await,
        // The user had stopped it before the update.
        true => return,
        false => auto_login().await,
    };
    if let Err(e) = result {
        startup::note(&format!("the bot does not start by itself: {e:#}"));
    }
}

async fn start_all() -> Result<()> {
    let all = Start {
        characters: Vec::new(),
        only: None,
        once: false,
        target: None,
    };
    let started = start(Json(all)).await;
    started.map(drop).map_err(|(_, e)| anyhow::anyhow!(e))
}

/// Accounts without auto login pause, the switch on the overview brings them back.
async fn auto_login() -> Result<()> {
    let raw = fs::read_to_string("config.toml")?;
    let cfg = Config::parse(&raw)?;
    // The bot can outlive the window.
    if cfg.auto_accounts.is_empty() || is_running() {
        return Ok(());
    }
    let text = with_list(&raw, PAUSED, &others(&cfg))?;
    if crate::daemon::players(&Config::parse(&text)?, &[]).is_empty() {
        bail!("no character of the accounts with auto login can play");
    }
    save_config(&text)?;
    bot::runner::log(&format!("Auto login: {}", cfg.auto_accounts.join(", ")));
    start_all().await
}

fn others(cfg: &Config) -> Vec<String> {
    let ids = cfg.accounts.iter().map(Account::id);
    ids.filter(|id| !cfg.is_auto(id)).collect()
}

/// What a character of the active run does right now.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Doing {
    /// Waits until then. None while it plays.
    pub until: Option<DateTime<Local>>,
    /// The reason in the words of the log.
    pub why: String,
    /// Does not play again before the next start.
    pub off: bool,
}
type Players = BTreeMap<String, Doing>;

/// None takes the character off the list.
pub fn note_player(id: &str, doing: Option<Doing>) {
    static NOW: Mutex<Players> = Mutex::new(Players::new());
    let mut now = NOW.lock().unwrap_or_else(|e| e.into_inner());
    match doing {
        Some(d) => now.insert(id.into(), d),
        None => now.remove(id),
    };
    if cfg!(test) {
        return;
    }
    let text = json!(*now).to_string();
    let tmp = format!("{PLAYERS}.tmp");
    let renamed = fs::write(&tmp, &text).and_then(|()| fs::rename(tmp, PLAYERS));
    // Windows refuses while someone reads it.
    if renamed.is_err() {
        let _ = fs::write(PLAYERS, text);
    }
}

/// The characters of the active run. Empty while it starts.
fn running() -> Option<Players> {
    let f = fs::OpenOptions::new().write(true).open(LOCK).ok()?;
    if f.try_lock().is_ok() {
        return None;
    }
    let text = fs::read_to_string(PLAYERS).unwrap_or_default();
    Some(serde_json::from_str(&text).unwrap_or_default())
}

/// Returns once the GUI asks the run to stop. Works the same on every system.
pub async fn stop_requested() {
    while !std::path::Path::new(STOP).exists() {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let _ = fs::remove_file(STOP);
}

/// True once after a click on the button.
pub fn take_reload(id: &str) -> bool {
    fs::remove_file(std::path::Path::new(RELOAD).join(id)).is_ok()
}

#[derive(Deserialize)]
struct Reload {
    characters: Vec<String>,
}

/// Logs in again and forgets what the bot had in mind, for characters that are
/// stuck. No setting and no password changes.
async fn reload(Json(new): Json<Reload>) -> Answer {
    let all = known();
    if new.characters.is_empty()
        || !new
            .characters
            .iter()
            .all(|id| all.iter().any(|k| k.id == *id))
    {
        return Err(fail(StatusCode::BAD_REQUEST, "unknown character"));
    }
    if let Some(now) = running() {
        // Pauses are not touched.
        let playing: Vec<_> = new
            .characters
            .iter()
            .filter(|id| now.contains_key(*id))
            .collect();
        if playing.is_empty() {
            return Err(fail(StatusCode::CONFLICT, "this character is paused"));
        }
        let err = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, e);
        fs::create_dir_all(RELOAD).map_err(err)?;
        for id in playing {
            fs::write(std::path::Path::new(RELOAD).join(id), "").map_err(err)?;
        }
        return Ok(Json(json!({ "running": true })));
    }
    // Nothing to resume, so only a fresh login and state.
    let store = Store::new(".");
    let mut accounts: Vec<String> = Vec::new();
    for id in &new.characters {
        let Some(file) = store.character(id).ok().flatten() else {
            continue;
        };
        if login::is_out(&file.account) {
            return Err(fail(StatusCode::CONFLICT, login::Problem::LoggedOut));
        }
        if !accounts.contains(&file.account) {
            accounts.push(file.account);
        }
    }
    if accounts.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "unknown character"));
    }
    let mut args = vec!["explore".to_string()];
    args.extend(accounts);
    spawn(&args)
}

type Answer = std::result::Result<Json<Value>, (StatusCode, String)>;
fn fail(code: StatusCode, e: impl std::fmt::Display) -> (StatusCode, String) {
    (code, e.to_string())
}

/// Changes with every start. Without it nobody can talk to this server, not
/// another program and not another website in the browser.
fn key() -> &'static str {
    static KEY: OnceLock<String> = OnceLock::new();
    KEY.get_or_init(|| {
        let mut b = [0; 24];
        getrandom::fill(&mut b).expect("the system has no random numbers");
        b.iter().map(|x| format!("{x:02x}")).collect()
    })
}

fn is_trusted(headers: &HeaderMap, path: &str, query: Option<&str>) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let name = host.rsplit_once(':').map_or(host, |(n, _)| n);
    let allowed = match path {
        // Only texts.
        "/lang.js" | "/search.js" => true,
        // The page passes the key on. The answer does not contain it.
        "/" => query.is_some_and(|q| q.split('&').any(|p| p.strip_prefix("key=") == Some(key()))),
        _ => headers.get("x-sf-bot").is_some_and(|h| h == key()),
    };
    matches!(name, "127.0.0.1" | "localhost") && allowed
}

async fn guard(req: Request, next: Next) -> Response {
    if is_trusted(req.headers(), req.uri().path(), req.uri().query()) {
        next.run(req).await
    } else {
        let why = "Bitte über das Programm öffnen. / Please open this with the program.";
        (StatusCode::FORBIDDEN, why).into_response()
    }
}

/// What the page or another start wants from the window.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wish {
    Show,
    Hide,
    Close,
    Quit,
    /// After the bot has stopped.
    Exit,
}
type Listener = Box<dyn Fn(Wish) + Send + Sync>;
static WINDOW: OnceLock<Listener> = OnceLock::new();

#[cfg(feature = "window")]
pub fn on_wish(f: impl Fn(Wish) + Send + Sync + 'static) {
    let _ = WINDOW.set(Box::new(f));
}
/// False if there is no window, only the browser.
pub fn wish(w: Wish) -> bool {
    WINDOW.get().map(|f| f(w)).is_some()
}

async fn window(Json(w): Json<Wish>) -> Answer {
    Ok(Json(json!({ "window": wish(w) })))
}

pub fn is_running() -> bool {
    running().is_some()
}
pub fn ask_to_stop() {
    if is_running() {
        let _ = fs::write(STOP, "");
    }
}
/// The bot finishes its step and saves before it ends.
pub fn stop_and_wait(longest: std::time::Duration) {
    ask_to_stop();
    let start = std::time::Instant::now();
    while is_running() && start.elapsed() < longest {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

#[cfg(feature = "window")]
/// Brings the window of the program that is already open to the front.
pub async fn show_other(url: &str) -> bool {
    let Some((base, key)) = url.split_once("/?key=") else {
        return false;
    };
    let sent = reqwest::Client::new()
        .post(format!("{base}/api/window"))
        .header("x-sf-bot", key)
        .header("content-type", "application/json")
        .body("\"show\"")
        .send()
        .await;
    match sent {
        Ok(r) => r.text().await.is_ok_and(|t| t.contains("true")),
        Err(_) => false,
    }
}

pub struct Known {
    pub id: String,
    saved: DateTime<Local>,
    raw: Value,
    pub gs: GameState,
}

/// Every character with a saved state, newest first.
pub fn known() -> Vec<Known> {
    let mut list: Vec<Known> = fs::read_dir("state")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|f| {
            let raw = fs::read_to_string(f.path()).ok()?;
            Some(Known {
                id: f.path().file_stem()?.to_str()?.to_string(),
                saved: f.metadata().ok()?.modified().ok()?.into(),
                raw: serde_json::from_str(&raw).ok()?,
                gs: serde_json::from_str(&raw).ok()?,
            })
        })
        .collect();
    list.sort_by_key(|k| std::cmp::Reverse(k.saved));
    list
}

/// Everything the page shows, in one answer. Works without a login.
async fn status(Query(q): Query<HashMap<String, String>>) -> Answer {
    let bad = |e: anyhow::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"));
    let cfg = Config::load().map_err(bad)?;
    let store = Store::new(".");
    let log = fs::read_to_string("logs/bot.log").unwrap_or_default();
    let lines: Vec<_> = log.lines().rev().take(600).collect();
    let all = known();
    let mut characters = Vec::new();
    for k in &all {
        let c = &k.gs.character;
        let file = match store.character(&k.id).map_err(bad)? {
            Some(f) => f,
            None => CharacterFile::new(&cfg.first_account(), store.preset(c.class).map_err(bad)?),
        };
        let today = today(k);
        characters.push(json!({
            "id": k.id, "name": c.name, "class": c.class, "level": c.level,
            "silver": c.silver, "mushrooms": c.mushrooms, "saved": k.saved,
            "server": k.id.split_once('_').map(|(host, _)| host),
            "account": file.account, "settings": file.settings, "mushrooms_paid": file.mushrooms,
            "tavern": tavern(&k.gs), "events": events_of(&k.gs, &file.settings),
            "today": {"steps": today.steps, "xp": today.xp, "silver": today.silver_earned},
            "lines": area_lines(k, &file.settings, &today),
            "blocked": blockers(&k.gs, &file.settings, &today),
        }));
    }
    let mut presets = serde_json::Map::new();
    for class in profiles::CLASSES {
        let own = store.own_preset(class).map_err(bad)?;
        presets.insert(
            format!("{class:?}"),
            json!({"builtin": Settings::builtin(class), "own": own}),
        );
    }
    let mut out = json!({
        "version": startup::version(), "update": crate::update::view(),
        "autostart": crate::autostart::is_on(),
        "experimental": settings::EXPERIMENTAL, "areas": settings::AREAS,
        "dungeons": settings::dungeon_keys(),
        "running": running(), "logins": login::all(),
        "config": cfg, "log": lines, "state": null,
        "characters": characters, "presets": presets,
    });
    let chosen = all
        .iter()
        .position(|k| Some(&k.id) == q.get("character"))
        .or((!all.is_empty()).then_some(0));
    if let Some(i) = chosen {
        let k = &all[i];
        let play = serde_json::from_value(out["characters"][i]["settings"].clone())
            .map_err(|e| bad(e.into()))?;
        let mushrooms = serde_json::from_value(out["characters"][i]["mushrooms_paid"].clone())
            .map_err(|e| bad(e.into()))?;
        let cfg = Config {
            play,
            mushrooms,
            ..cfg
        };
        out["id"] = json!(k.id);
        out["state"] = k.raw.clone();
        out["saved"] = json!(k.saved);
        let today = today(k);
        out["plan"] = plan(&k.gs, &cfg.for_now(&today, &k.gs));
        let events = bot::events::running(&k.gs, Local::now()).into_iter();
        let events = events.map(|(m, end)| json!({"module": format!("{m:?}"), "end": end}));
        out["events"] = events.collect();
        let bag = k.gs.character.inventory.iter().filter_map(|(_, i)| i);
        out["bag"] = bag
            .map(|i| bot::items::why_kept(&k.gs, i, &cfg.play))
            .collect();
        out["dance"] = json!(bot::witch::dance(&k.gs, Local::now()));
        out["reserve"] = json!(today.reserve(&cfg.play));
        out["today"] = json!(today);
        out["profile"] = profile(&k.gs);
    }
    Ok(Json(out))
}

/// The thirst for adventure and what the character is busy with.
fn tavern(gs: &GameState) -> Value {
    let t = &gs.tavern;
    let busy = |what: &str, start: DateTime<Local>, end: DateTime<Local>| json!({"what": what, "start": start, "end": end});
    let secs = |s: u32| chrono::Duration::seconds(s.into());
    let now = match &t.current_action {
        CurrentAction::Quest {
            quest_idx,
            busy_until,
        } => {
            let quest = t.quests.get(usize::from(*quest_idx));
            let length = quest.map_or(0, |q| q.base_length);
            busy("Quest", *busy_until - secs(length), *busy_until)
        }
        CurrentAction::CityGuard { hours, busy_until } => {
            let start = *busy_until - secs(u32::from(*hours) * 3600);
            busy("CityGuard", start, *busy_until)
        }
        _ => match t.expeditions.active() {
            Some(e) => match e.current_stage() {
                ExpeditionStage::Waiting {
                    busy_since,
                    busy_until,
                } => busy("Expedition", busy_since, busy_until),
                _ => json!({"what": "Expedition", "floor": e.current_floor}),
            },
            None => Value::Null,
        },
    };
    json!({
        "thirst": t.thirst_for_adventure_sec,
        "beer": t.beer_drunk, "beer_max": t.beer_max, "busy": now,
    })
}

/// For which state and settings, and the answer.
type Found = (DateTime<Local>, Settings, Value);

/// The next dungeon takes a thousand fights to work out, so only for a new state.
fn next_dungeon(k: &Known, play: &Settings) -> Value {
    static KNOWN: Mutex<BTreeMap<String, Found>> = Mutex::new(BTreeMap::new());
    let find = || {
        bot::dungeons::next_target(&k.gs, play).map_or(Value::Null, |(chance, d, good)| {
            json!({"name": settings::dungeon_key(d), "chance": chance, "good": good})
        })
    };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    match known.get(&k.id) {
        Some((saved, with, v)) if *saved == k.saved && with == play => v.clone(),
        _ => {
            let v = find();
            known.insert(k.id.clone(), (k.saved, play.clone(), v.clone()));
            v
        }
    }
}

/// What the overview says about each area that is unlocked and switched on.
fn area_lines(k: &Known, play: &Settings, today: &Today) -> Value {
    let (gs, now) = (&k.gs, Local::now());
    let mem = bot::Memory {
        today: today.clone(),
        ..Default::default()
    };
    let mut out = serde_json::Map::new();
    if play.dungeons || play.tower {
        let next = next_dungeon(k, play);
        if !next.is_null() || today.dungeon.is_some() {
            let until = gs.dungeons.next_free_fight;
            out.insert(
                "dungeons".into(),
                json!({"last": today.dungeon, "next": next, "until": until}),
            );
        }
    }
    let legendary = &gs.legendary_dungeon;
    let high = gs.character.level >= bot::legendary::MIN_LEVEL;
    if play.legendary && high && legendary.start.is_some_and(|t| t <= now) {
        use LegendaryDungeonStatus as L;
        let status = legendary.status();
        let at = bot::runs::view(gs);
        let what = match status {
            L::Unavailable => None,
            L::NotEntered(_) => Some(json!({"what": "new"})),
            L::Ended(_) => Some(json!({"what": "over"})),
            L::Healing { started, .. } => Some(json!({
                "what": "heals", "until": started + bot::legendary::HEALING,
            })),
            _ => Some(json!({"what": "runs"})),
        };
        if let Some(mut v) = what {
            v["floor"] = json!(at.as_ref().map(|a| a.floor));
            v["life"] = json!(at.as_ref().map(|a| a.hp));
            out.insert("legendary".into(), v);
        }
    }
    if play.arena {
        // The count in the state is the one of the day it was saved.
        let fresh = k.saved.date_naive() == now.date_naive();
        let seen = if fresh {
            gs.arena.fights_for_xp.into()
        } else {
            0
        };
        let done = today.times(crate::today::ARENA).max(seen);
        out.insert(
            "arena".into(),
            json!({"done": done, "of": play.arena_fights, "until": gs.arena.next_free_fight}),
        );
    }
    if let Some(p) = gs.pets.as_ref().filter(|_| play.pets && play.pets_explore) {
        out.insert("pets".into(), json!({"until": p.next_free_exploration}));
    }
    if let Some(f) = gs.fortress.as_ref().filter(|_| play.fortress) {
        let building = f.building_upgrade.target.and(f.building_upgrade.finish);
        let academy = play
            .fortress_collect
            .then(|| bot::fortress::academy(f, play, &mem, now));
        out.insert(
            "fortress".into(),
            json!({"building": building, "gem": f.gem_search.finish, "academy": academy.flatten()}),
        );
    }
    if let Some(u) = gs.underworld.as_ref().filter(|_| play.underworld) {
        let building = u.upgrade_building.and(u.upgrade_finish);
        let machine = bot::underworld::time_machine(u, play, &mem, now);
        out.insert(
            "underworld".into(),
            json!({"building": building, "machine": machine}),
        );
    }
    if let (true, HellevatorStatus::Active(h)) = (play.hellevator, gs.hellevator.status()) {
        out.insert(
            "hellevator".into(),
            json!({"floor": h.current_floor, "cards": h.key_cards, "until": h.next_card_generated}),
        );
    }
    Value::Object(out)
}

/// What keeps the character from playing and needs the user.
fn blockers(gs: &GameState, play: &Settings, today: &Today) -> Vec<Value> {
    use crate::today::SKIPPED;
    let mut out: Vec<Value> = today
        .blocked
        .iter()
        .map(|(area, why)| match area.as_str() {
            crate::today::STUCK => json!({"what": "stuck", "why": why}),
            _ if area.starts_with(SKIPPED) => {
                json!({"what": "skip", "module": area[SKIPPED.len()..], "why": why})
            }
            _ => json!({"what": "area", "module": area, "why": why}),
        })
        .collect();
    // Loot is lost then, so the bot leaves out what drops some.
    let loot = play.quests || play.expeditions || play.dungeons || play.tower;
    if loot && gs.character.inventory.free_slot().is_none() {
        let mut kept = std::collections::BTreeMap::<_, u32>::new();
        for item in gs.character.inventory.iter().filter_map(|(_, i)| i) {
            *kept
                .entry(bot::items::why_kept(gs, item, play))
                .or_default() += 1;
        }
        let sells = play.items && play.sell_items;
        out.push(json!({"what": "backpack", "sells": sells, "kept": kept}));
    }
    // The game offers only one of the two, and the choice holds for the day.
    let t = &gs.tavern;
    let (offers, on, other) = match t.available_tasks() {
        AvailableTasks::Quests(_) => ("Quests", play.quests, play.expeditions),
        AvailableTasks::Expeditions(_) => ("Expeditions", play.expeditions, play.quests),
    };
    let idle = t.is_idle() && t.thirst_for_adventure_sec > 0;
    if idle && !on && other && !t.can_change_questing_preference() {
        out.push(json!({"what": "mode", "offers": offers}));
    }
    out
}

/// The state on disk, without a login.
pub fn saved_state(id: &str) -> Option<GameState> {
    let raw = fs::read_to_string(format!("state/{id}.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

/// The running events a character could play, and if they are switched on.
fn events_of(gs: &GameState, play: &Settings) -> Value {
    let level = gs.character.level;
    let list = bot::events::running(gs, Local::now()).into_iter();
    let list =
        list.filter(|(m, _)| *m != bot::Module::Legendary || level >= bot::legendary::MIN_LEVEL);
    let on = |m| match m {
        bot::Module::Legendary => play.legendary,
        bot::Module::Hellevator => play.hellevator,
        _ => play.world_boss,
    };
    list.map(|(m, _)| json!({"module": format!("{m:?}"), "on": on(m)}))
        .collect()
}

fn today(k: &Known) -> Today {
    let mut today = Today::load(&k.id);
    today.see(&k.gs, Local::now());
    today
}

#[derive(Deserialize)]
struct SaveCharacters {
    ids: Vec<String>,
    /// Only the values to change.
    settings: serde_json::Map<String, Value>,
}

/// Changes settings of one or more characters. Copying is this call with all
/// settings of another character. A running bot notices by itself.
async fn save_characters(Json(new): Json<SaveCharacters>) -> Answer {
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
    let all = known();
    // Only known characters. This also keeps odd paths out.
    if let Some(id) = new.ids.iter().find(|id| !all.iter().any(|k| k.id == **id)) {
        return Err(fail(StatusCode::BAD_REQUEST, format!("{id} is unknown")));
    }
    let cfg = Config::load().map_err(bad)?;
    let store = Store::new(".");
    // Check everything first, so a bad value changes nobody.
    let mut files = Vec::new();
    for k in all.iter().filter(|k| new.ids.contains(&k.id)) {
        let mut file = store
            .character(&k.id)
            .and_then(|f| match f {
                Some(f) => Ok(f),
                None => Ok(CharacterFile::new(
                    &cfg.first_account(),
                    store.preset(k.gs.character.class)?,
                )),
            })
            .map_err(bad)?;
        file.settings = file.settings.with(&new.settings).map_err(bad)?;
        files.push((&k.id, file));
    }
    for (id, file) in files {
        store.save_character(id, &file).map_err(bad)?;
    }
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct SaveMushrooms {
    /// One at a time, so nothing that costs mushrooms is ever copied.
    id: String,
    changes: serde_json::Map<String, Value>,
}

async fn save_mushrooms(Json(new): Json<SaveMushrooms>) -> Answer {
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
    let Some(k) = known().into_iter().find(|k| k.id == new.id) else {
        return Err(fail(StatusCode::BAD_REQUEST, "unknown character"));
    };
    let (store, cfg) = (Store::new("."), Config::load().map_err(bad)?);
    let mut file = match store.character(&k.id).map_err(bad)? {
        Some(f) => f,
        None => {
            let play = store.preset(k.gs.character.class).map_err(bad)?;
            CharacterFile::new(&cfg.first_account(), play)
        }
    };
    file.mushrooms = file.mushrooms.with(&new.changes).map_err(bad)?;
    store.save_character(&k.id, &file).map_err(bad)?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct SavePreset {
    class: Class,
    /// None goes back to the built-in preset.
    settings: Option<Settings>,
}

async fn save_preset(Json(new): Json<SavePreset>) -> Answer {
    let store = Store::new(".");
    match new.settings {
        Some(s) => store.save_preset(new.class, &s),
        None => store.drop_preset(new.class),
    }
    .map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({})))
}

fn plan(gs: &GameState, cfg: &Config) -> Value {
    let now = Local::now();
    // The real list is too big to read every few seconds.
    let mem = bot::Memory {
        players: Some(Default::default()),
        ..Default::default()
    };
    let list: Vec<Value> = bot::order(gs, cfg, now)
        .into_iter()
        .map(|m| {
            let mut v = describe(bot::decide(m, gs, cfg, &mem, now));
            v["module"] = json!(format!("{m:?}"));
            v
        })
        .collect();
    json!(list)
}

/// Which area a main switch belongs to.
#[cfg(test)]
fn area(key: &str) -> Option<bot::Module> {
    use bot::Module::*;
    Some(match key {
        "quests" | "expeditions" | "guard" => Tavern,
        "arena" | "scrapbook" => Arena,
        "dungeons" | "tower" | "portal" => Dungeons,
        "training" => Training,
        "items" | "drink_potions" => Items,
        "buy_items" => Shop,
        "gems" => Gems,
        "mount" => Mount,
        "rewards" => Rewards,
        "legendary" => Legendary,
        "hellevator" => Hellevator,
        "world_boss" => WorldBoss,
        "fortress" => Fortress,
        "underworld" => Underworld,
        "pets" => Pets,
        "guild" => Guild,
        "witch" => Witch,
        "toilet" => Toilet,
        "idle" => Idle,
        "tasks" => Tasks,
        _ => return None,
    })
}

/// What the bot would do with only this switch on.
#[cfg(test)]
fn would_do(gs: &GameState, cfg: &Config, key: &str) -> Result<bot::Decision> {
    let module = area(key).context("unknown area")?;
    let mut change: serde_json::Map<_, _> = settings::AREAS
        .iter()
        // Parts of an area stay as they are.
        .filter(|k| area(k).is_some())
        .map(|k| (k.to_string(), false.into()))
        .collect();
    change.insert(key.into(), true.into());
    match key {
        "scrapbook" => drop(change.insert("arena".into(), true.into())),
        "drink_potions" => {
            change.insert("items".into(), true.into());
            change.insert("equip_items".into(), false.into());
            change.insert("sell_items".into(), false.into());
        }
        _ => {}
    }
    let cfg = Config {
        play: cfg.play.with(&change)?,
        sleep_from_hour: 0,
        sleep_to_hour: 0,
        ..cfg.clone()
    };
    let now = Local::now();
    // Otherwise the answer would only be to look something up first.
    let mem = bot::Memory {
        arena_checked: Some(now),
        dungeons_checked: Some(now),
        ..bot::Memory::default()
    };
    let d = bot::decide(module, gs, &cfg, &mem, now);
    if let bot::Decision::Do(a) = &d {
        if !bot::is_allowed(&a.command, &cfg) || !bot::spares_items(&a.command, gs, &cfg.play) {
            bail!("refused by the safety rules: {}", a.text);
        }
    }
    Ok(d)
}

/// All lives in the Legendary Dungeon and what can be learned from them.
async fn runs(Query(q): Query<HashMap<String, String>>) -> Answer {
    let ids = bot::runs::known();
    let me = q
        .get("character")
        .filter(|id| ids.contains(id))
        .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "unknown character"))?;
    let books = bot::runs::library(ids.clone());
    Ok(Json(bot::runs::report(&books, me)))
}

/// How full the scrapbook is and who has missing items.
async fn scrapbook(Query(q): Query<HashMap<String, String>>) -> Answer {
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
    let k = known()
        .into_iter()
        .find(|k| Some(&k.id) == q.get("character"))
        .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "unknown character"))?;
    let file = Store::new(".").character(&k.id).map_err(bad)?;
    let play = file.map_or_else(|| Settings::builtin(k.gs.character.class), |f| f.settings);
    let host = k.id.split('_').next().unwrap_or_default();
    let cache = bot::scrapbook::Cache::load(host);
    let book = k.gs.character.scrapbook.as_ref();
    let targets = cache.targets(&k.gs, &play, &Default::default(), true);
    let limit = f64::from(play.scrapbook_min_chance) / 100.0;
    let worth =
        |t: &&bot::scrapbook::Target| t.missing >= bot::scrapbook::GOOD && t.chance >= limit;
    let (good, need) = (
        targets.iter().filter(worth).count(),
        bot::scrapbook::enough(&play),
    );
    let (reach, waiting) = cache.in_reach(k.gs.character.level);
    // What was found so far tells how long the rest takes.
    let (min, max) = Config::load()
        .map(|c| (c.min_delay_secs, c.max_delay_secs))
        .map_err(bad)?;
    let (min, max) = play.scrapbook_speed.pause(min, max);
    let secs =
        (3600.0 / f64::from(play.scrapbook_speed.per_hour())).max((min + max) as f64 / 2.0 + 0.5);
    let minutes = (good > 0 && good < need && reach >= 20)
        .then(|| ((need - good) as f64 * reach as f64 / good as f64 * secs / 60.0).ceil());
    let parts: Vec<_> = book
        .map(bot::scrapbook::progress)
        .unwrap_or_default()
        .into_iter()
        .map(|(part, class, slot, have, all)| {
            json!({"part": part, "class": class, "slot": slot, "have": have, "all": all})
        })
        .collect();
    Ok(Json(json!({
        "parts": parts,
        "monsters": book.map(|b| b.monster.len()),
        "targets": targets, "good": good, "need": need, "minutes": minutes,
        "players": cache.players.len(),
        "waiting": waiting,
        "pages_done": cache.pages_done,
        "pages": cache.pages(),
        "changed": cache.changed,
    })))
}

fn describe(d: bot::Decision) -> Value {
    let (kind, text, until) = match d {
        bot::Decision::Do(a) => ("do", a.text, None),
        bot::Decision::WaitUntil(t, why) => ("wait", why, Some(t)),
        bot::Decision::Nothing(why) | bot::Decision::Rest(why) => ("nothing", why, None),
        bot::Decision::Halt(why) => ("halt", why, None),
    };
    json!({"kind": kind, "text": text, "until": until})
}

fn profile(gs: &GameState) -> Value {
    let c = &gs.character;
    let p = profiles::profile(c.class);
    let costs: serde_json::Map<_, _> = c
        .attribute_times_bought
        .iter()
        .map(|(a, n)| (format!("{a:?}"), json!(bot::training::cost(*n))))
        .collect();
    json!({"main": p.main, "costs": costs})
}

/// Changes single values in config.toml and keeps the comments.
async fn set_config(Json(new): Json<serde_json::Map<String, Value>>) -> Answer {
    let raw = fs::read_to_string("config.toml")
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let text =
        edit_config(&raw, &new).map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    save_config(&text).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({})))
}

fn edit_config(raw: &str, new: &serde_json::Map<String, Value>) -> Result<String> {
    const EDITABLE: [&str; 15] = [
        "server",
        "min_delay_secs",
        "max_delay_secs",
        "sleep_from_hour",
        "sleep_to_hour",
        "limit_actions",
        "limit_minutes",
        "gui_port",
        "update_check",
        "watchdog",
        "watchdog_minutes",
        "watchdog_repeats",
        "daemon_check_minutes",
        "parallel",
        "max_parallel",
    ];
    let mut doc: toml_edit::DocumentMut = raw.parse()?;
    // Switches of older versions.
    for old in [
        "dry_run",
        "spend_mushrooms",
        "max_beers_with_mushrooms",
        "allow_dragon",
    ] {
        doc.remove(old);
    }
    // The old limits, under their new names.
    let now = Config::parse(raw)?;
    for (old, name, value) in [
        ("max_actions", "limit_actions", i64::from(now.limit_actions)),
        ("max_minutes", "limit_minutes", now.limit_minutes as i64),
    ] {
        if doc.remove(old).is_some() {
            doc[name] = toml_edit::value(value);
        }
    }
    for (key, value) in new {
        if !EDITABLE.contains(&key.as_str()) {
            bail!("{key} can not be changed here");
        }
        let mut v: toml_edit::Value = match value {
            Value::Bool(b) => (*b).into(),
            Value::Number(n) => n.as_i64().context("whole numbers only")?.into(),
            Value::String(s) => s.as_str().into(),
            _ => bail!("{key} has the wrong type"),
        };
        if let Some(old) = doc.get(key).and_then(|i| i.as_value()) {
            *v.decor_mut() = old.decor().clone();
        }
        doc[key] = toml_edit::Item::Value(v);
    }
    let text = doc.to_string();
    Config::parse(&text)?;
    Ok(text)
}

/// Writes the list of accounts and drops the old spelling.
fn with_accounts(raw: &str, accounts: &[Account]) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = raw.parse()?;
    doc.remove("username");
    doc.remove("more_accounts");
    let mut list = toml_edit::ArrayOfTables::new();
    for a in accounts {
        list.push(toml_edit::ser::to_document(a)?.as_table().clone());
    }
    if list.is_empty() {
        doc.remove("accounts");
    } else {
        doc["accounts"] = toml_edit::Item::ArrayOfTables(list);
    }
    // One that comes back later starts out like a new one.
    let old = Config::parse(raw)?;
    let mut text = doc.to_string();
    for (key, mut ids) in [(PAUSED, old.paused_accounts), (AUTO, old.auto_accounts)] {
        ids.retain(|id| accounts.iter().any(|a| a.id() == *id));
        text = with_list(&text, key, &ids)?;
    }
    Ok(text)
}

/// Lists of accounts in config.toml.
const PAUSED: &str = "paused_accounts";
const AUTO: &str = "auto_accounts";

#[derive(Deserialize)]
struct PauseAccounts {
    /// All that rest from now on. The others play.
    paused: Vec<String>,
}

/// A running bot notices by itself and ends its step first.
async fn pause_accounts(Json(new): Json<PauseAccounts>) -> Answer {
    save_list(PAUSED, &new.paused)
}

#[derive(Deserialize)]
struct AutoLogin {
    /// All that play as soon as the program starts.
    accounts: Vec<String>,
}

async fn auto_accounts(Json(new): Json<AutoLogin>) -> Answer {
    save_list(AUTO, &new.accounts)
}

/// Start the program with the computer or not.
async fn set_autostart(Json(on): Json<bool>) -> Answer {
    crate::autostart::set(on)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    Ok(Json(json!({})))
}

fn save_list(key: &str, ids: &[String]) -> Answer {
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
    let raw = fs::read_to_string("config.toml").map_err(|e| bad(e.into()))?;
    let text = with_list(&raw, key, ids).map_err(bad)?;
    save_config(&text).map_err(|e| bad(e.into()))?;
    Ok(Json(json!({})))
}

fn with_list(raw: &str, key: &str, ids: &[String]) -> Result<String> {
    let cfg = Config::parse(raw)?;
    if let Some(id) = ids.iter().find(|id| cfg.account(id).is_none()) {
        bail!("{id} is unknown");
    }
    let mut doc: toml_edit::DocumentMut = raw.parse()?;
    if ids.is_empty() {
        doc.remove(key);
    } else {
        let list: toml_edit::Array = ids.iter().map(String::as_str).collect();
        doc[key] = toml_edit::value(list);
    }
    let text = doc.to_string();
    Config::parse(&text)?;
    Ok(text)
}

fn save_config(text: &str) -> std::io::Result<()> {
    fs::write("config.toml.tmp", text)?;
    fs::rename("config.toml.tmp", "config.toml")
}

/// No `Debug` on purpose, so the password can not end up in a log.
#[derive(Deserialize)]
struct NewAccount {
    account: Account,
    /// Goes into the system keyring if the login works.
    password: String,
}

/// Tries the login right away. Only a password that works is stored, and a new
/// account is added only then. Does not start the bot.
async fn log_in(Json(new): Json<NewAccount>) -> Answer {
    static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Ok(_busy) = BUSY.try_lock() else {
        return Err(fail(StatusCode::CONFLICT, "a login is already under way"));
    };
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
    if running().is_some() {
        return Err(fail(StatusCode::CONFLICT, "stop the bot first"));
    }
    let account = new.account.normalized();
    account.check().map_err(bad)?;
    if new.password.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "the password is missing"));
    }
    let id = account.id();
    let names = login::check(&account, &new.password).await.map_err(|e| {
        bot::runner::log(&format!("Account {id}: {e}"));
        fail(StatusCode::BAD_REQUEST, e)
    })?;
    let raw = fs::read_to_string("config.toml").map_err(|e| bad(e.into()))?;
    let mut all = Config::parse(&raw).map_err(bad)?.accounts;
    let is_new = !all.iter().any(|a| a.id() == id);
    let key = id.clone();
    tokio::task::spawn_blocking(move || creds::store(&key, &new.password))
        .await
        .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "keyring failed"))?
        .map_err(bad)?;
    if is_new {
        all.push(account);
        let text = with_accounts(&raw, &all).map_err(bad)?;
        save_config(&text).map_err(|e| bad(e.into()))?;
    }
    login::set(&id, Some((login::State::Ok, String::new()))).map_err(|e| bad(e.into()))?;
    bot::runner::log(&format!("Account {id}: logged in"));
    // Fills the pages. Reads only.
    let _ = spawn(&["explore".to_string(), id]);
    Ok(Json(json!({ "characters": names })))
}

/// Stops the bot if it plays with this account and deletes the password. The
/// account and the settings of its characters stay.
async fn log_out(Json(old): Json<OldAccount>) -> Answer {
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
    if Config::load().map_err(bad)?.account(&old.id).is_none() {
        return Err(fail(StatusCode::BAD_REQUEST, "unknown account"));
    }
    // First, so nothing logs in again in the meantime. With other accounts the
    // daemon notices this and goes on without it.
    login::set(&old.id, Some((login::State::Out, String::new()))).map_err(|e| bad(e.into()))?;
    let plays = |id: &str| {
        let file = Store::new(".").character(id).ok().flatten();
        file.is_none_or(|f| f.account == old.id)
    };
    let busy = || running().is_some_and(|p| p.is_empty() || p.keys().any(|id| plays(id)));
    if busy() {
        if running().is_some_and(|p| p.keys().all(|id| plays(id))) {
            fs::write(STOP, "").map_err(|e| bad(e.into()))?;
        }
        for _ in 0..100 {
            if !busy() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        if busy() {
            return Err(fail(StatusCode::CONFLICT, "the bot did not stop in time"));
        }
    }
    let id = old.id.clone();
    tokio::task::spawn_blocking(move || creds::forget(&id))
        .await
        .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "keyring failed"))?
        .map_err(bad)?;
    bot::runner::log(&format!("Account {}: logged out", old.id));
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct OldAccount {
    id: String,
}

/// Forgets the account and its password. The settings of its characters stay.
async fn remove_account(Json(old): Json<OldAccount>) -> Answer {
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
    if running().is_some() {
        return Err(fail(StatusCode::CONFLICT, "stop the bot first"));
    }
    let raw = fs::read_to_string("config.toml").map_err(|e| bad(e.into()))?;
    let mut all = Config::parse(&raw).map_err(bad)?.accounts;
    let before = all.len();
    all.retain(|a| a.id() != old.id);
    if all.len() == before {
        return Err(fail(StatusCode::BAD_REQUEST, "unknown account"));
    }
    save_config(&with_accounts(&raw, &all).map_err(bad)?).map_err(|e| bad(e.into()))?;
    let gone = old.id.clone();
    tokio::task::spawn_blocking(move || creds::forget(&old.id))
        .await
        .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "keyring failed"))?
        .map_err(bad)?;
    login::set(&gone, None).map_err(|e| bad(e.into()))?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Start {
    /// They play until the bot is stopped. Empty: everybody who is switched on.
    characters: Vec<String>,
    /// Only this area of one character, until nothing is due there.
    only: Option<bot::Module>,
    /// With `only`: a single step.
    #[serde(default)]
    once: bool,
    /// With `only` for the arena: fight this player.
    target: Option<String>,
}

async fn start(Json(new): Json<Start>) -> Answer {
    if running().is_some() {
        return Err(fail(StatusCode::CONFLICT, "the bot is already running"));
    }
    let cfg = Config::load().map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    if new.characters.is_empty() && new.only.is_some() {
        return Err(fail(StatusCode::BAD_REQUEST, "no character chosen"));
    }
    let (all, store) = (known(), Store::new("."));
    for id in &new.characters {
        if !all.iter().any(|k| k.id == *id) {
            return Err(fail(StatusCode::BAD_REQUEST, "unknown character"));
        }
        let file = store.character(id).ok().flatten();
        if file.is_some_and(|f| login::is_out(&f.account)) {
            return Err(fail(StatusCode::CONFLICT, login::Problem::LoggedOut));
        }
    }
    // Who plays is decided by the switches, also while it runs.
    if new.characters.is_empty() && crate::daemon::players(&cfg, &[]).is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "no character chosen"));
    }
    let mut args: Vec<String> = match new.only {
        Some(module) => {
            let (id, only) = (new.characters[0].clone(), format!("{module:?}"));
            vec![
                "run".into(),
                "--character".into(),
                id,
                "--only".into(),
                only,
            ]
        }
        None => std::iter::once("daemon".into())
            .chain(new.characters)
            .collect(),
    };
    if new.once {
        args.push("--once".into());
    }
    if let Some(name) = new.target {
        args.extend(["--target".into(), name]);
    }
    if cfg.limit_actions > 0 {
        args.extend(["--max-actions".into(), cfg.limit_actions.to_string()]);
    }
    if cfg.limit_minutes > 0 {
        args.extend(["--max-minutes".into(), cfg.limit_minutes.to_string()]);
    }
    spawn(&args)
}

/// Logs in and saves a fresh state without playing.
async fn refresh() -> Answer {
    if running().is_some() {
        return Err(fail(
            StatusCode::CONFLICT,
            "the bot is running, the state is current",
        ));
    }
    spawn(&["explore".to_string()])
}

fn script(text: &'static str) -> impl axum::response::IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        text,
    )
}

/// The process outlives the GUI on purpose.
fn spawn(args: &[String]) -> Answer {
    let err = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, e);
    let exe = std::env::current_exe().map_err(err)?;
    let mut command = tokio::process::Command::new(exe);
    // Without a window of its own this is a console program, and closing the
    // console must not end the bot. The other one has no console anyway.
    #[cfg(all(windows, not(feature = "window")))]
    command.creation_flags(0x0800_0000);
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(err)?;
    tokio::spawn(async move { child.wait().await });
    Ok(Json(json!({})))
}

/// Same as Ctrl-C: the run ends cleanly and saves its state.
async fn stop() -> Answer {
    if running().is_none() {
        return Err(fail(StatusCode::CONFLICT, "the bot is not running"));
    }
    fs::write(STOP, "").map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({})))
}

/// `check`, `install` and `restart`, each after a click.
async fn update(Path(step): Path<String>) -> Answer {
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_GATEWAY, format!("{e:#}"));
    match step.as_str() {
        "check" => {
            let found = crate::update::check().await.map_err(bad)?;
            return Ok(Json(json!({ "found": found })));
        }
        "install" => crate::update::install().await.map_err(bad)?,
        "restart" => crate::update::restart().map_err(bad)?,
        _ => return Err(fail(StatusCode::NOT_FOUND, "unknown step")),
    }
    Ok(Json(json!({})))
}

const GUI_LOCK: &str = "logs/gui.lock";
const GUI_ADDRESS: &str = "logs/gui.address";
const GUI_VERSION: &str = "logs/gui.version";

pub struct Server {
    /// With the key.
    pub url: String,
    listener: tokio::net::TcpListener,
    app: Router,
    _lock: fs::File,
}
impl Server {
    pub async fn serve(self) -> Result<()> {
        axum::serve(self.listener, self.app).await?;
        Ok(())
    }
}
pub enum Opened {
    New(Server),
    /// Someone started the program before. The address of the first one.
    Old(String),
}

/// False if someone else still has the lock after that time. Windows refuses a
/// second lock on the same file even to its owner, so never lock again after this.
async fn lock_within(file: &fs::File, longest: std::time::Duration) -> bool {
    let start = std::time::Instant::now();
    while file.try_lock().is_err() {
        if start.elapsed() >= longest {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    true
}

pub async fn open(port: Option<u16>) -> Result<Opened> {
    let version = startup::version();
    let folder = std::env::current_dir()?;
    startup::note(&format!("sf-bot {version}, data in {}", folder.display()));
    fs::create_dir_all("logs")?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(GUI_LOCK)?;
    // After an update the old program needs a moment to end.
    let patience = std::time::Duration::from_secs(match crate::update::is_restart() {
        true => 20,
        false => 0,
    });
    if !lock_within(&lock, patience).await {
        // Otherwise a new download would show the old program without a word.
        if fs::read_to_string(GUI_VERSION).unwrap_or_default() != version {
            bail!("another version of sf-bot is still open. Close its window, then start this one again");
        }
        return Ok(Opened::Old(fs::read_to_string(GUI_ADDRESS)?));
    }
    let app = Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route("/lang.js", get(|| async { script(TEXTS) }))
        .route("/search.js", get(|| async { script(SEARCH) }))
        .route("/api/status", get(status))
        .route("/api/scrapbook", get(scrapbook))
        .route("/api/runs", get(runs))
        .route("/api/config", post(set_config))
        .route("/api/pause", post(pause_accounts))
        .route("/api/auto", post(auto_accounts))
        .route("/api/autostart", post(set_autostart))
        .route("/api/login", post(log_in))
        .route("/api/logout", post(log_out))
        .route("/api/account/remove", post(remove_account))
        .route("/api/characters", post(save_characters))
        .route("/api/mushrooms", post(save_mushrooms))
        .route("/api/preset", post(save_preset))
        .route("/api/start", post(start))
        .route("/api/stop", post(stop))
        .route("/api/reload", post(reload))
        .route("/api/refresh", post(refresh))
        .route("/api/window", post(window))
        .route("/api/update/{step}", post(update))
        .layer(middleware::from_fn(guard))
        // A new version must never show the page of the old one.
        .layer(middleware::map_response(|mut r: Response| async {
            r.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r
        }));
    let wanted = Config::load()?.gui_port;
    // Only this computer can connect. The same port each time keeps the choice
    // of language and colors, but a taken one is no problem.
    let local = std::net::Ipv4Addr::LOCALHOST;
    let listener = match port {
        Some(p) => tokio::net::TcpListener::bind((local, p)).await,
        None => match tokio::net::TcpListener::bind((local, wanted)).await {
            Ok(l) => Ok(l),
            Err(_) => tokio::net::TcpListener::bind((local, 0)).await,
        },
    }
    .context("could not open a local port")?;
    let address = format!("http://{}", listener.local_addr()?);
    let url = format!("{address}/?key={}", key());
    fs::write(GUI_ADDRESS, &url)?;
    fs::write(GUI_VERSION, &version)?;
    startup::note(&format!("GUI ready at {address}"));
    Ok(Opened::New(Server {
        url,
        listener,
        app,
        _lock: lock,
    }))
}

/// Without a window of its own: `--browser` and `gui`.
/// Starts in an empty folder, asks its own page for an answer and ends. Needs
/// neither an account nor a screen, so a release can be tried out anywhere.
pub async fn self_test() -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Opened::New(server) = open(Some(0)).await? else {
        bail!("the folder for the test is in use");
    };
    let address = server.listener.local_addr()?;
    tokio::spawn(server.serve());
    let ask = |path: &'static str, key: String| async move {
        let mut s = tokio::net::TcpStream::connect(address).await?;
        let text = format!(
            "GET {path} HTTP/1.1\r\nHost: {address}\r\nX-SF-Bot: {key}\r\nConnection: close\r\n\r\n"
        );
        s.write_all(text.as_bytes()).await?;
        let mut answer = String::new();
        s.read_to_string(&mut answer).await?;
        anyhow::Ok(answer)
    };
    for class in crate::profiles::CLASSES {
        Settings::builtin(class).check()?;
    }
    ensure!(
        ask("/api/status", key().to_string())
            .await?
            .starts_with("HTTP/1.1 200"),
        "the status page does not answer"
    );
    ensure!(
        ask("/api/status", String::new())
            .await?
            .starts_with("HTTP/1.1 403"),
        "the page answers without its key"
    );
    println!("self-test passed");
    Ok(())
}

pub async fn serve(port: Option<u16>, open_browser: bool) -> Result<()> {
    println!("sf-bot {}", startup::version());
    let server = match open(port).await? {
        Opened::New(server) => server,
        Opened::Old(url) => {
            println!("The GUI is already open: {url}");
            if open_browser {
                open::that(url)?;
            }
            return Ok(());
        }
    };
    let url = &server.url;
    println!("GUI: {url}");
    println!("Keep this window open. Closing it ends the GUI, a running bot goes on.");
    if open_browser {
        if let Err(e) = open::that(url) {
            startup::note(&format!("could not open the browser: {e}"));
            println!("Could not open the browser ({e}), please open the address yourself.");
        }
    }
    tokio::spawn(crate::update::watch());
    server.serve().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(key: &str, value: Value) -> Result<String> {
        let new = serde_json::Map::from_iter([(key.to_string(), value)]);
        edit_config(include_str!("../../config.example.toml"), &new)
    }

    #[tokio::test]
    async fn waits_until_the_old_program_has_ended() {
        use std::time::Duration;
        let path = std::env::temp_dir().join(format!("sf-bot-lock-{}", std::process::id()));
        let file = || fs::File::create(&path).unwrap();
        let (old, new) = (file(), file());
        assert!(lock_within(&old, Duration::ZERO).await);
        assert!(!lock_within(&new, Duration::from_millis(150)).await);
        let end = async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            drop(old);
        };
        let (got, ()) = tokio::join!(lock_within(&new, Duration::from_secs(20)), end);
        assert!(got);
        // It really has the lock.
        assert!(!lock_within(&file(), Duration::ZERO).await);
        drop(new);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn says_what_keeps_a_character_from_playing() {
        let (mut gs, mut play) = (crate::bot::tests::state(), Settings::all_on());
        let mut today = Today::default();
        let what = |gs: &GameState, play: &Settings, today: &Today| -> Vec<String> {
            let list = blockers(gs, play, today).into_iter();
            list.map(|b| b["what"].as_str().unwrap().into()).collect()
        };
        assert!(what(&gs, &play, &today).is_empty());
        let item = gs.character.equipment.0.values().flatten().next().cloned();
        assert!(item.is_some());
        for place in &mut gs.character.inventory.backpack {
            *place = item.clone();
        }
        assert_eq!(what(&gs, &play, &today), ["backpack"]);
        let places = gs.character.inventory.backpack.len();
        let full = &blockers(&gs, &play, &today)[0];
        assert_eq!(full["sells"], true);
        assert_eq!(full["kept"], json!({"spare": places}));
        // The bot makes room by itself before anything else that needs it.
        let cfg = Config {
            play: play.clone(),
            ..crate::bot::tests::cfg()
        };
        let (_, next) = bot::next_action(&gs, &cfg, &Default::default(), Local::now());
        assert!(
            matches!(&next, bot::Decision::Do(a)
            if matches!(a.command, sf_api::command::Command::SellShop { .. }
                | sf_api::command::Command::Equip { .. }
                | sf_api::command::Command::Blacksmith { .. })),
            "{next:?}"
        );
        play.sell_items = false;
        assert_eq!(blockers(&gs, &play, &today)[0]["sells"], false);
        (play.quests, play.expeditions, play.dungeons, play.tower) = (false, false, false, false);
        assert!(what(&gs, &play, &today).is_empty());
        today.blocked.insert("Tavern".into(), "unknown".into());
        today.blocked.insert("skip Fortress".into(), "x: y".into());
        today.blocked.insert(crate::today::STUCK.into(), "x".into());
        assert_eq!(what(&gs, &play, &today), ["area", "skip", "stuck"]);
        assert_eq!(blockers(&gs, &play, &today)[1]["module"], "Fortress");
    }

    #[test]
    fn config_edits_keep_comments_and_reject_nonsense() {
        let text = change("sleep_from_hour", json!(4)).unwrap();
        assert!(text.contains("sleep_from_hour = 4"));
        assert!(text.contains("# bot pauses between these local hours"));
        assert!(change("username", json!("x")).is_err());
        assert!(change("min_delay_secs", json!(0)).is_err());
        assert!(change("sleep_to_hour", json!(24)).is_err());
        assert!(change("sleep_from_hour", json!("late")).is_err());
    }

    #[test]
    fn account_changes_replace_the_old_spelling_and_keep_the_rest() {
        let raw =
            "# top\nusername = \"a\"\nmore_accounts = [\"b\"]\n\n# pace\nmin_delay_secs = 4\n";
        let mut all = Config::parse(raw).unwrap().accounts;
        all.push(Account {
            name: "c".into(),
            typ: crate::account::AccountType::Local,
            server: "s1.sfgame.eu".into(),
        });
        let text = with_accounts(raw, &all).unwrap();
        assert!(text.contains("# pace\nmin_delay_secs = 4") && !text.contains("username"));
        let cfg = Config::parse(&text).unwrap();
        assert_eq!(cfg.accounts, all);
        assert_eq!(cfg.min_delay_secs, 4);
        // Single values still land above the tables.
        let new = serde_json::Map::from_iter([("server".to_string(), json!("s1"))]);
        assert_eq!(
            Config::parse(&edit_config(&text, &new).unwrap())
                .unwrap()
                .server,
            "s1"
        );
        let none = with_accounts(&text, &[]).unwrap();
        assert!(Config::parse(&none).unwrap().accounts.is_empty());
    }

    #[test]
    fn tells_the_thirst_and_the_progress() {
        let (mut gs, now) = (bot::tests::state(), Local::now());
        gs.tavern.thirst_for_adventure_sec = 3600;
        gs.tavern.beer_drunk = 2;
        assert_eq!(tavern(&gs)["busy"], Value::Null);
        gs.tavern.quests[1].base_length = 300;
        let length = |gs: &GameState| {
            let t = tavern(gs);
            assert_eq!((&t["thirst"], &t["beer"]), (&json!(3600), &json!(2)));
            let at = |k: &str| -> DateTime<Local> {
                serde_json::from_value(t["busy"][k].clone()).unwrap()
            };
            (at("end") - at("start")).num_seconds()
        };
        gs.tavern.current_action = CurrentAction::Quest {
            quest_idx: 1,
            busy_until: now,
        };
        assert_eq!(length(&gs), 300);
        gs.tavern.current_action = CurrentAction::CityGuard {
            hours: 3,
            busy_until: now,
        };
        assert_eq!(length(&gs), 3 * 3600);
    }

    #[test]
    fn a_paused_account_stays_paused() {
        let raw = "# mine\nmin_delay_secs = 4\n\n[[accounts]]\nname = \"a\"\n\n[[accounts]]\nname = \"b\"\n";
        let text = with_list(raw, PAUSED, &["b".into()]).unwrap();
        let cfg = Config::parse(&text).unwrap();
        assert!(cfg.is_paused("b") && !cfg.is_paused("a"));
        assert!(text.contains("# mine") && cfg.accounts.len() == 2);
        assert_eq!(with_list(&text, PAUSED, &[]).unwrap(), raw);
        assert!(with_list(raw, PAUSED, &["c".into()]).is_err());
    }

    #[test]
    fn only_accounts_with_auto_login_start_by_themselves() {
        let raw = "[[accounts]]\nname = \"a\"\n\n[[accounts]]\nname = \"b\"\n";
        assert!(Config::parse(raw).unwrap().auto_accounts.is_empty());
        let text = with_list(raw, AUTO, &["b".into()]).unwrap();
        let cfg = Config::parse(&text).unwrap();
        assert!(cfg.is_auto("b") && !cfg.is_auto("a"));
        assert_eq!(others(&cfg), ["a"]);
        // A removed account does not come back with it.
        let less = with_accounts(&text, &cfg.accounts[..1]).unwrap();
        assert!(Config::parse(&less).unwrap().auto_accounts.is_empty());
    }

    #[test]
    fn has_a_line_for_each_area_that_is_on() {
        let mut gs = bot::tests::state();
        gs.arena.fights_for_xp = 3;
        gs.fortress = Some(Default::default());
        gs.dungeons.light[sf_api::gamestate::dungeons::LightDungeon::DesecratedCatacombs] =
            sf_api::gamestate::dungeons::DungeonProgress::Open { finished: 0 };
        let mut k = Known {
            id: "lines".into(),
            saved: Local::now(),
            raw: Value::Null,
            gs,
        };
        let (mut play, mut today) = (Settings::default(), Today::default());
        let keys = |k: &Known, play: &Settings, today: &Today| -> Vec<String> {
            let v = area_lines(k, play, today);
            v.as_object().unwrap().keys().cloned().collect()
        };
        assert_eq!(keys(&k, &play, &today), ["arena", "dungeons", "fortress"]);
        assert_eq!(area_lines(&k, &play, &today)["arena"]["done"], 3);
        let next = &area_lines(&k, &play, &today)["dungeons"]["next"];
        assert_eq!(next["name"], "Light_DesecratedCatacombs");
        k.saved -= chrono::Duration::days(1);
        assert_eq!(area_lines(&k, &play, &today)["arena"]["done"], 0);
        (play.arena, play.fortress, play.dungeons, play.tower) = (false, false, false, false);
        today.steps = 1;
        assert!(keys(&k, &play, &today).is_empty());
    }

    #[test]
    fn tells_who_misses_an_event() {
        let (mut gs, now) = (bot::tests::state(), Local::now());
        let hours = chrono::Duration::hours;
        gs.legendary_dungeon.start = Some(now - hours(1));
        gs.legendary_dungeon.end = Some(now + hours(9));
        gs.legendary_dungeon.close = Some(now + hours(30));
        gs.legendary_dungeon.theme =
            Some(sf_api::gamestate::legendary_dungeon::LegendaryDungeonEventTheme::LordOfTheThings);
        gs.character.level = 60;
        let mut play = Settings::default();
        for on in [true, false] {
            play.legendary = on;
            let want = json!([{"module": "Legendary", "on": on}]);
            assert_eq!(events_of(&gs, &play), want);
        }
        gs.character.level = 12;
        assert_eq!(events_of(&gs, &play), json!([]));
    }

    /// No setting may exist only in a file.
    #[test]
    fn the_page_has_a_control_for_every_setting() {
        let mut keys = Vec::new();
        for v in [json!(Settings::default()), json!(Config::default())] {
            keys.extend(v.as_object().unwrap().keys().cloned());
        }
        keys.extend(
            json!(crate::mushrooms::Mushrooms::default())
                .as_object()
                .unwrap()
                .keys()
                .cloned(),
        );
        for key in keys.iter().filter(|k| !k.ends_with("accounts")) {
            let field = ["['", "N('"].map(|start| format!("{key}:{start}"));
            assert!(field.iter().any(|f| PAGE.contains(f)), "{key} has no field");
            let used = ["'", "'~"].map(|start| format!("{start}{key}'"));
            assert!(used.iter().any(|f| PAGE.contains(f)), "{key} is on no page");
        }
    }

    #[test]
    fn every_main_switch_has_a_preview() {
        let gs = crate::bot::tests::state();
        // Only shown as part of another page.
        let parts = ["dungeons_shadow"];
        for key in settings::AREAS.iter() {
            let d = would_do(&gs, &Config::default(), key);
            assert_eq!(d.is_ok(), !parts.contains(key), "{key}: {d:?}");
        }
    }

    /// Real characters never go into the repository. But if there are some in
    /// state/, no area may crash or plan something forbidden with them.
    #[test]
    fn saved_characters_are_safe_in_every_area() {
        for k in known() {
            let class = k.gs.character.class;
            let cfg = Config {
                play: Settings {
                    extract_gems: true,
                    ..Settings::builtin(class)
                },
                ..Config::default()
            };
            for key in settings::AREAS.iter() {
                if area(key).is_some() {
                    would_do(&k.gs, &cfg, key).unwrap_or_else(|e| panic!("{}, {key}: {e}", k.id));
                }
            }
        }
    }

    #[test]
    fn foreign_pages_are_refused() {
        let h = |list: &[(&'static str, &str)]| {
            let mut m = HeaderMap::new();
            for (k, v) in list {
                m.insert(*k, v.parse().unwrap());
            }
            m
        };
        let key = key();
        let page = format!("a=b&key={key}");
        let local = h(&[("host", "127.0.0.1:8787")]);
        assert!(is_trusted(&local, "/lang.js", None));
        assert!(is_trusted(&local, "/search.js", None));
        assert!(is_trusted(&local, "/", Some(&page)));
        assert!(!is_trusted(&local, "/", None));
        assert!(!is_trusted(&local, "/", Some("key=")));
        let evil = h(&[("host", "evil.example:8787"), ("x-sf-bot", key)]);
        assert!(!is_trusted(&evil, "/api/status", None));
        for (value, ok) in [(key, true), ("1", false), ("", false)] {
            let x = h(&[("host", "localhost:8787"), ("x-sf-bot", value)]);
            assert_eq!(is_trusted(&x, "/api/status", None), ok);
        }
        assert!(!is_trusted(&local, "/api/start", Some(&page)));
    }
}
