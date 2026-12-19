//! Local web GUI. Listens on this Mac only. It reads the saved state and the
//! log, edits config.toml and starts or stops `run` as its own process.
use crate::{
    bot,
    config::Config,
    profiles,
    settings::{Settings, Store},
};
use anyhow::{bail, Context, Result};
use axum::{
    extract::{Query, Request},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::{json, Value};
use sf_api::gamestate::{character::Class, GameState};
use std::{collections::HashMap, fs, process::Stdio};

const PORT: u16 = 8787;
const PAGE: &str = include_str!("index.html");
const LOCK: &str = "logs/run.lock";
const PLAYER: &str = "logs/run.player";
const STOP: &str = "logs/stop";

/// Held by `run` as long as it lives. Who plays is in a second file, because
/// Windows does not let others read a locked one.
pub fn lock_run(character: &str) -> Result<fs::File> {
    fs::create_dir_all("logs")?;
    let f = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(LOCK)?;
    if f.try_lock().is_err() {
        bail!("another run is already active");
    }
    fs::write(PLAYER, character)?;
    // A stop request for an earlier run does not count.
    let _ = fs::remove_file(STOP);
    Ok(f)
}

/// The character of the active run. Empty if the run was started without one.
fn running() -> Option<String> {
    let f = fs::OpenOptions::new().write(true).open(LOCK).ok()?;
    if f.try_lock().is_ok() {
        return None;
    }
    Some(fs::read_to_string(PLAYER).unwrap_or_default())
}

/// Returns once the GUI asks the run to stop. Works the same on every system.
pub async fn stop_requested() {
    while !std::path::Path::new(STOP).exists() {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let _ = fs::remove_file(STOP);
}

type Answer = std::result::Result<Json<Value>, (StatusCode, String)>;
fn fail(code: StatusCode, e: impl std::fmt::Display) -> (StatusCode, String) {
    (code, e.to_string())
}

/// Other websites must not be able to use this server through the browser:
/// the host has to be local, and changes need a header that foreign pages can
/// not send.
fn is_trusted(headers: &HeaderMap, is_get: bool) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let name = host.rsplit_once(':').map_or(host, |(n, _)| n);
    matches!(name, "127.0.0.1" | "localhost") && (is_get || headers.contains_key("x-sf-bot"))
}

async fn guard(req: Request, next: Next) -> Response {
    if is_trusted(req.headers(), req.method() == "GET") {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, "refused").into_response()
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
    let lines: Vec<_> = log.lines().rev().take(300).collect();
    let all = known();
    let mut characters = Vec::new();
    for k in &all {
        let c = &k.gs.character;
        let (account, play) = match store.character(&k.id).map_err(bad)? {
            Some(f) => (f.account, f.settings),
            None => (cfg.username.clone(), store.preset(c.class).map_err(bad)?),
        };
        characters.push(json!({
            "id": k.id, "name": c.name, "class": c.class, "level": c.level,
            "server": k.id.split_once('_').map(|(host, _)| host),
            "account": account, "settings": play,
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
        "running": running(),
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
        let cfg = Config { play, ..cfg };
        out["id"] = json!(k.id);
        out["state"] = k.raw.clone();
        out["saved"] = json!(k.saved);
        out["plan"] = plan(&k.gs, &cfg);
        out["profile"] = profile(&k.gs);
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
struct SaveCharacters {
    ids: Vec<String>,
    settings: Settings,
}

/// Saves the same settings for one or more characters. Copying is this call
/// with the settings of another character.
async fn save_characters(Json(new): Json<SaveCharacters>) -> Answer {
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
    if running().is_some() {
        return Err(fail(StatusCode::CONFLICT, "stop the bot first"));
    }
    new.settings.check().map_err(bad)?;
    let all = known();
    // Only known characters. This also keeps odd paths out.
    if let Some(id) = new.ids.iter().find(|id| !all.iter().any(|k| k.id == **id)) {
        return Err(fail(StatusCode::BAD_REQUEST, format!("{id} is unknown")));
    }
    let cfg = Config::load().map_err(bad)?;
    Store::new(".")
        .apply(&new.ids, &cfg.username, &new.settings)
        .map_err(bad)?;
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
    let (mem, now) = (bot::Memory::default(), Local::now());
    let mut list: Vec<Value> = bot::Module::ALL
        .into_iter()
        .map(|m| {
            let (kind, text, until) = match bot::decide(m, gs, cfg, &mem, now) {
                bot::Decision::Do(a) => ("do", a.text, None),
                bot::Decision::WaitUntil(t, why) => ("wait", why, Some(t)),
                bot::Decision::Nothing(why) => ("nothing", why, None),
                bot::Decision::Halt(why) => ("halt", why, None),
            };
            json!({"module": format!("{m:?}"), "kind": kind, "text": text, "until": until})
        })
        .collect();
    let c = &gs.character;
    let ld = &gs.legendary_dungeon;
    let move_ = bot::legendary::plan(
        &ld.status(),
        &bot::legendary::Ctx {
            class: c.class,
            level: c.level,
            theme: ld.theme,
            silver: c.silver,
            free_slot: c.inventory.free_slot(),
        },
    );
    list.push(json!({
        "module": "Legendary", "kind": "preview", "until": null,
        "text": format!("{:?}: {}", move_.next, move_.reason),
    }));
    json!(list)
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
    if running().is_some() {
        return Err(fail(StatusCode::CONFLICT, "stop the bot first"));
    }
    let raw = fs::read_to_string("config.toml")
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let text =
        edit_config(&raw, &new).map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    fs::write("config.toml.tmp", text)
        .and_then(|()| fs::rename("config.toml.tmp", "config.toml"))
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({})))
}

fn edit_config(raw: &str, new: &serde_json::Map<String, Value>) -> Result<String> {
    const EDITABLE: [&str; 10] = [
        "more_accounts",
        "server",
        "dry_run",
        "spend_mushrooms",
        "max_beers_with_mushrooms",
        "allow_dragon",
        "min_delay_secs",
        "max_delay_secs",
        "sleep_from_hour",
        "sleep_to_hour",
    ];
    let mut doc: toml_edit::DocumentMut = raw.parse()?;
    for (key, value) in new {
        if !EDITABLE.contains(&key.as_str()) {
            bail!("{key} can not be changed here");
        }
        let mut v: toml_edit::Value = match value {
            Value::Bool(b) => (*b).into(),
            Value::Number(n) => n.as_i64().context("whole numbers only")?.into(),
            Value::String(s) => s.as_str().into(),
            Value::Array(list) => {
                let mut a = toml_edit::Array::new();
                for v in list {
                    a.push(v.as_str().context("only names in a list")?);
                }
                a.into()
            }
            _ => bail!("{key} has the wrong type"),
        };
        if let Some(old) = doc.get(key).and_then(|i| i.as_value()) {
            *v.decor_mut() = old.decor().clone();
        }
        doc[key] = toml_edit::Item::Value(v);
    }
    let text = doc.to_string();
    toml::from_str::<Config>(&text)?.check()?;
    Ok(text)
}

#[derive(Deserialize)]
struct Start {
    character: String,
    max_actions: Option<u32>,
    max_minutes: Option<u64>,
}

async fn start(Json(limits): Json<Start>) -> Answer {
    if running().is_some() {
        return Err(fail(StatusCode::CONFLICT, "the bot is already running"));
    }
    let cfg = Config::load().map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    if cfg.dry_run {
        return Err(fail(StatusCode::CONFLICT, "dry_run is on"));
    }
    if !known().iter().any(|k| k.id == limits.character) {
        return Err(fail(StatusCode::BAD_REQUEST, "unknown character"));
    }
    let mut args = vec!["run".into(), "--character".into(), limits.character];
    if let Some(n) = limits.max_actions {
        args.extend(["--max-actions".into(), n.to_string()]);
    }
    if let Some(n) = limits.max_minutes {
        args.extend(["--max-minutes".into(), n.to_string()]);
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

/// The process outlives the GUI on purpose.
fn spawn(args: &[String]) -> Answer {
    let err = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, e);
    let exe = std::env::current_exe().map_err(err)?;
    let mut child = tokio::process::Command::new(exe)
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

pub async fn serve(port: Option<u16>) -> Result<()> {
    let app = Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route("/api/status", get(status))
        .route("/api/config", post(set_config))
        .route("/api/characters", post(save_characters))
        .route("/api/preset", post(save_preset))
        .route("/api/start", post(start))
        .route("/api/stop", post(stop))
        .route("/api/refresh", post(refresh))
        .layer(middleware::from_fn(guard));
    // Only this computer can connect. A taken default port is no problem.
    let local = std::net::Ipv4Addr::LOCALHOST;
    let listener = match port {
        Some(p) => tokio::net::TcpListener::bind((local, p)).await,
        None => match tokio::net::TcpListener::bind((local, PORT)).await {
            Ok(l) => Ok(l),
            Err(_) => tokio::net::TcpListener::bind((local, 0)).await,
        },
    }
    .context("could not open a local port")?;
    println!(
        "GUI: http://{}  (Ctrl-C ends it, a running bot goes on)",
        listener.local_addr()?
    );
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(key: &str, value: Value) -> Result<String> {
        let new = serde_json::Map::from_iter([(key.to_string(), value)]);
        edit_config(include_str!("../../config.example.toml"), &new)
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
        let text = change("more_accounts", json!(["second"])).unwrap();
        let cfg: Config = toml::from_str(&text).unwrap();
        assert_eq!(cfg.accounts(), ["your-account", "second"]);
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
        assert!(is_trusted(&h(&[("host", "127.0.0.1:8787")]), true));
        assert!(!is_trusted(&h(&[("host", "evil.example:8787")]), true));
        assert!(!is_trusted(&h(&[("host", "localhost:8787")]), false));
        assert!(is_trusted(
            &h(&[("host", "localhost:8787"), ("x-sf-bot", "1")]),
            false
        ));
    }
}
