// No console window behind the own one. Debug builds keep it.
#![cfg_attr(
    all(windows, feature = "window", not(debug_assertions)),
    windows_subsystem = "windows"
)]
mod account;
mod autostart;
mod bot;
mod config;
mod creds;
mod daemon;
mod gui;
mod home;
mod login;
mod mushrooms;
mod player;
mod profiles;
mod settings;
mod startup;
mod today;
mod update;
#[cfg(all(windows, target_env = "gnu", feature = "window"))]
mod webview2;
#[cfg(feature = "window")]
mod window;

use account::Account;
use anyhow::{bail, Context, Result};
use bot::{runner::Limits, Decision};
use chrono::Local;
use config::Config;
use login::Problem;
use player::Player;
use settings::Store;
use sf_api::{command::Command, gamestate::GameState};
use std::{fs, path::PathBuf};

async fn log_in(cfg: &Config, account: &Account) -> Result<Vec<Player>, Problem> {
    let id = account.id();
    if login::is_out(&id) {
        return Err(Problem::LoggedOut);
    }
    let result = match creds::password_for(&id, cfg.accounts.len() == 1) {
        Ok(Some(pw)) => login::sessions(account, &pw).await,
        Ok(None) => Err(Problem::LoggedOut),
        Err(_) => Err(Problem::Keyring),
    };
    login::note(&id, result.as_ref().err());
    let mut sessions = result?;
    if !cfg.server.is_empty() {
        sessions.retain(|s| s.server_url().as_str().contains(&cfg.server));
    }
    if sessions.is_empty() {
        println!("No matching characters on the account {}.", account.id());
    }
    Ok(sessions)
}

/// Names the files of a character in state/ and characters/.
fn id(host: &str, name: &str) -> String {
    format!("{host}_{name}")
}

/// The config with the settings of this character. A new character gets the
/// preset of its class, so there is nothing to set up by hand.
fn config_for(cfg: &Config, account: &str, host: &str, gs: &GameState) -> Result<Config> {
    let c = &gs.character;
    let file = Store::new(".").ensure(&id(host, &c.name), account, c.class)?;
    Ok(Config {
        play: file.settings,
        mushrooms: file.mushrooms,
        ..cfg.clone()
    })
}

/// The settings as they are now, read again while the bot runs.
fn current_config(id: &str) -> Result<Config> {
    let file = Store::new(".").character(id)?;
    let file = file.context("the character has no settings")?;
    Ok(Config {
        play: file.settings,
        mushrooms: file.mushrooms,
        ..Config::load()?
    })
}

/// `copy FROM TO...`: gives TO the settings of FROM. No login needed.
fn copy(cfg: &Config, args: &[String]) -> Result<()> {
    let [from, to @ ..] = args else {
        bail!("usage: copy FROM TO [TO...]")
    };
    if to.is_empty() {
        bail!("usage: copy FROM TO [TO...]");
    }
    let store = Store::new(".");
    check_known(std::slice::from_ref(from))?;
    check_known(to)?;
    let settings = match store.character(from)? {
        Some(file) => file.settings,
        None => bail!("{from} has no settings yet, run `explore` or `preset {from}` first"),
    };
    store.apply(to, &cfg.first_account(), &settings)?;
    println!("Copied the settings of {from} to {}", to.join(", "));
    Ok(())
}

/// `preset CHARACTER...`: back to the preset of the class.
fn preset(cfg: &Config, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        bail!("usage: preset CHARACTER [CHARACTER...]");
    }
    check_known(ids)?;
    let store = Store::new(".");
    for k in gui::known().iter().filter(|k| ids.contains(&k.id)) {
        let class = k.gs.character.class;
        let ids = std::slice::from_ref(&k.id);
        store.apply(ids, &cfg.first_account(), &store.preset(class)?)?;
        println!("{} now has the {class:?} preset", k.id);
    }
    Ok(())
}

fn check_known(ids: &[String]) -> Result<()> {
    let known: Vec<String> = gui::known().into_iter().map(|k| k.id).collect();
    for id in ids {
        if !known.contains(id) {
            bail!(
                "{id} is unknown. Known: {}. `explore` finds new ones",
                known.join(", ")
            );
        }
    }
    Ok(())
}

/// Logs in to every account in turn. One broken account does not stop the rest.
async fn login_all(cfg: &Config, only: &[String]) -> Result<Vec<(String, Player)>> {
    let (mut all, mut last_error) = (Vec::new(), None);
    let wanted = |a: &&Account| only.is_empty() || only.contains(&a.id());
    for (i, account) in cfg.accounts.iter().filter(wanted).enumerate() {
        if i > 0 {
            bot::runner::pause(cfg).await;
        }
        match log_in(cfg, account).await {
            Ok(list) => all.extend(list.into_iter().map(|s| (account.id(), s))),
            Err(e) => {
                bot::runner::log(&format!("Account {}: {e:#}", account.id()));
                last_error = Some(e);
            }
        }
    }
    match last_error {
        Some(e) if all.is_empty() => Err(e.into()),
        _ => Ok(all),
    }
}

/// Fetches the state. Retries once, because another login on the same character
/// (the browser, for example) makes the fresh session invalid. The library logs
/// in again on the next command after an error.
async fn update(s: &mut Player) -> Result<&GameState> {
    if let Err(e) = s.send_command(&Command::Update).await {
        eprintln!("First update failed ({e}), trying once more in 10 s");
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        s.send_command(&Command::Update)
            .await
            .map_err(|e| anyhow::anyhow!("update failed twice: {e:?}"))?;
    }
    s.game_state().context("no game state after the update")
}

/// Writes the full game state to state/<server>_<name>.json.
fn save_state(host: &str, gs: &GameState) -> Result<PathBuf> {
    fs::create_dir_all("state")?;
    let file = PathBuf::from(format!("state/{}.json", id(host, &gs.character.name)));
    // Write and rename, so the GUI never reads half a file.
    let tmp = file.with_extension("tmp");
    fs::write(&tmp, serde_json::to_string_pretty(gs)?)?;
    fs::rename(&tmp, &file)?;
    Ok(file)
}

fn host(s: &Player) -> String {
    s.server_url().host_str().unwrap_or("server").to_string()
}

fn headline(host: &str, gs: &GameState) -> String {
    let c = &gs.character;
    format!(
        "{} @ {host} | class {:?} | level {} | {} | mushrooms {} | main {:?}",
        c.name,
        c.class,
        c.level,
        bot::gold(c.silver),
        c.mushrooms,
        profiles::profile(c.class).main
    )
}

/// Tries the stored password of every account without entering the game.
async fn check(cfg: &Config) -> Result<()> {
    for (i, account) in cfg.accounts.iter().enumerate() {
        if i > 0 {
            bot::runner::pause(cfg).await;
        }
        let id = account.id();
        let result = match creds::password_for(&id, cfg.accounts.len() == 1) {
            Ok(Some(pw)) if !login::is_out(&id) => login::check(account, &pw).await,
            Err(_) => Err(Problem::Keyring),
            _ => Err(Problem::LoggedOut),
        };
        login::note(&id, result.as_ref().err());
        match result {
            Ok(names) => println!("{id}: the login works, {}", names.join(", ")),
            Err(e) => println!("{id}: {e}"),
        }
    }
    Ok(())
}

/// Phase 0: log in and save the full state of every character.
async fn explore(cfg: &Config, only: &[String]) -> Result<()> {
    for (i, (account, mut s)) in login_all(cfg, only).await?.into_iter().enumerate() {
        if i > 0 {
            bot::runner::pause(cfg).await;
        }
        let host = host(&s);
        let gs = match update(&mut s).await {
            Ok(gs) => gs,
            Err(e) => {
                // The GUI shows this, the other characters still get their turn.
                let name = s.username();
                bot::runner::log(&format!("Could not load {name}: {e:#}"));
                login::note(&account, Some(&Problem::Conflict));
                continue;
            }
        };
        println!("{}", headline(&host, gs));
        println!("  full state -> {}", save_state(&host, gs)?.display());
        config_for(cfg, &account, &host, gs)?;
    }
    Ok(())
}

/// Shows what every module would do next. Sends only `Update`.
async fn plan(cfg: &Config) -> Result<()> {
    for (account, mut s) in login_all(cfg, &[]).await? {
        let host = host(&s);
        let gs = update(&mut s).await?;
        println!("{}", headline(&host, gs));
        let cfg = &config_for(cfg, &account, &host, gs)?;
        let (mem, now) = (bot::Memory::default(), Local::now());
        for module in bot::Module::ALL {
            let line = match bot::decide(module, gs, cfg, &mem, now) {
                Decision::Do(a) => format!("would do: {} | {:?}", a.text, a.command),
                Decision::WaitUntil(t, why) => {
                    format!("waits until {}: {why}", t.format("%F %T"))
                }
                Decision::Nothing(why) | Decision::Rest(why) => format!("nothing: {why}"),
                Decision::Halt(why) => format!("STOP: {why}"),
            };
            println!("  {module:?}: {line}");
        }
        let (first, _) = bot::next_action(gs, cfg, &mem, now);
        println!("  first in line: {first:?}");
        save_state(&host, gs)?;
    }
    Ok(())
}

/// Shows the next Legendary Dungeon move, for all characters or only for those
/// named like `f8.sfgame.net_name`. Never sends a dungeon command.
async fn dungeon(cfg: &Config, only: &[String]) -> Result<()> {
    for (_, mut s) in login_all(cfg, &[]).await? {
        let host = host(&s);
        let name = id(&host, s.username()).to_lowercase();
        // The others stay logged in wherever they play right now.
        if !only.is_empty() && !only.iter().any(|o| o.to_lowercase() == name) {
            continue;
        }
        update(&mut s).await?;
        println!("  raw: {}", s.raw_dungeon());
        let gs = s.game_state().context("no game state after the update")?;
        let ld = &gs.legendary_dungeon;
        let ctx = bot::legendary::Ctx::new(gs, cfg, None);
        let plan = bot::legendary::plan(&ld.status(), &ctx);
        println!("{}", headline(&host, gs));
        println!("  theme {:?}, new runs until {:?}", ld.theme, ld.end);
        println!("  status: {:?}", ld.status());
        println!("  [only shown, not sent] next move: {:?}", plan.next);
        println!("  reason: {}", plan.reason);
        save_state(&host, gs)?;
    }
    Ok(())
}

async fn run(cfg: &Config, limits: Limits, character: Option<String>) -> Result<()> {
    // Two runs at once would log each other out.
    let _lock = gui::lock_run()?;
    let account = match &character {
        Some(want) => match Store::new(".").character(want)? {
            Some(file) => file.account,
            None => bail!("{want} is unknown, run `explore` first"),
        },
        None => cfg.first_account(),
    };
    let Some(entry) = cfg.account(&account) else {
        bot::runner::log(&format!("STOPPED: the account {account} is not set up"));
        bail!("the account {account} is not set up");
    };
    let mut sessions = match log_in(cfg, entry).await {
        Ok(s) => s,
        Err(e) => {
            bot::runner::log(&format!("STOPPED: {e:#}"));
            return Err(e.into());
        }
    };
    if let Some(want) = &character {
        sessions.retain(|s| id(&host(s), s.username()).to_lowercase() == want.to_lowercase());
        if sessions.is_empty() {
            bot::runner::log(&format!("STOPPED: {want} is not on the account {account}"));
            bail!("{want} is not on the account {account}");
        }
    }
    if sessions.len() > 1 {
        bail!("more than one character, choose one with --character");
    }
    let Some(s) = sessions.first_mut() else {
        return Ok(());
    };
    let id = id(&host(s), s.username());
    gui::note_player(&id, Some(gui::Doing::default()));
    bot::runner::as_character(&id, run_one(cfg, limits, s, &account)).await
}

async fn run_one(cfg: &Config, limits: Limits, s: &mut Player, account: &str) -> Result<()> {
    let host = host(s);
    let line = match update(s).await {
        Ok(gs) => headline(&host, gs),
        Err(e) => {
            // The login worked, so someone else is in the game or the server has trouble.
            login::note(account, Some(&Problem::Conflict));
            bot::runner::log(&format!("STOPPED: {e:#}"));
            return Err(e);
        }
    };
    bot::runner::log(&format!("Start: {line}"));
    let cfg = &match s.game_state() {
        Some(gs) => config_for(cfg, account, &host, gs)?,
        None => bail!("no game state after the update"),
    };
    // Ctrl-C ends the run cleanly, so the state below still gets saved.
    let result = tokio::select! {
        r = bot::runner::run(s, cfg, limits) => r,
        () = async {
            let _ = tokio::signal::ctrl_c().await;
            bot::runner::dress_all().await;
        } => {
            bot::runner::log("Stopped with Ctrl-C");
            Ok(())
        }
        () = async {
            gui::stop_requested().await;
            bot::runner::dress_all().await;
        } => {
            bot::runner::log("Stopped from the GUI");
            Ok(())
        }
    };
    if let Err(e) = &result {
        if let Some(p) = e.downcast_ref() {
            login::note(account, Some(p));
        }
        bot::runner::log(&format!("STOPPED: {e}"));
    }
    if let Some(gs) = s.game_state() {
        bot::runner::log(&format!("End: {}", headline(&host, gs)));
        save_state(&host, gs)?;
    }
    result
}

fn parse_run(args: &[String]) -> Result<(Limits, Option<String>)> {
    let (mut limits, mut character) = (Limits::default(), None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--once" {
            limits.once = true;
            continue;
        }
        let value = it.next().with_context(|| format!("{arg} needs a number"))?;
        match arg.as_str() {
            "--max-actions" => limits.max_actions = Some(value.parse()?),
            "--max-minutes" => limits.max_minutes = Some(value.parse()?),
            "--target" => limits.target = Some(value.clone()),
            "--only" => {
                limits.only = Some(
                    serde_json::from_value(serde_json::json!(value))
                        .with_context(|| format!("unknown area {value}"))?,
                );
            }
            // For example Arena=2,Pets=1
            "--steps" => {
                for part in value.split(',') {
                    let (area, n) = part.split_once('=').context("--steps needs AREA=N")?;
                    let area = serde_json::from_value(serde_json::json!(area))
                        .with_context(|| format!("unknown area {area}"))?;
                    limits.steps.push((area, n.parse()?));
                }
            }
            "--character" => character = Some(value.clone()),
            other => bail!("unknown option {other}"),
        }
    }
    if limits.once && limits.only.is_none() {
        bail!("--once needs --only AREA");
    }
    Ok((limits, character))
}

fn main() -> Result<()> {
    startup::console();
    autostart::enter();
    #[cfg(all(windows, target_env = "gnu", feature = "window"))]
    webview2::protect();
    env_logger::init();
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("sf-bot {}", startup::version());
        return Ok(());
    }
    startup::run(|| {
        #[cfg(feature = "window")]
        if startup::by_itself() {
            home::enter()?;
            return window::run();
        }
        tokio::runtime::Runtime::new()?.block_on(start())
    })
}

/// The commands are boxed. Otherwise all of them lie on the stack side by side,
/// which was too much for the 1 MB that Windows gives the main thread.
async fn start() -> Result<()> {
    home::enter()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = Config::load()?;
    match args.first().map(String::as_str) {
        // A double click starts the program without arguments.
        None | Some("--browser") => Box::pin(gui::serve(None, true)).await,
        Some(autostart::FLAG) => Box::pin(gui::serve(None, false)).await,
        Some("--self-test") => Box::pin(gui::self_test()).await,
        Some("check") => Box::pin(check(&cfg)).await,
        Some("explore") => Box::pin(explore(&cfg, &args[1..])).await,
        Some("plan") => Box::pin(plan(&cfg)).await,
        Some("dungeon") => Box::pin(dungeon(&cfg, &args[1..])).await,
        Some("password") => match &args[1..] {
            [account] => {
                creds::ask_and_store(account)?;
                login::set(account, None)?;
                Ok(())
            }
            _ => bail!("usage: password ACCOUNT"),
        },
        Some("copy") => copy(&cfg, &args[1..]),
        Some("preset") => preset(&cfg, &args[1..]),
        Some("gui") => {
            let port = match &args[1..] {
                [] => None,
                [flag, port] if flag == "--port" => Some(port.parse()?),
                _ => bail!("usage: gui [--port N]"),
            };
            Box::pin(gui::serve(port, false)).await
        }
        Some("run") => {
            let (limits, character) = parse_run(&args[1..])?;
            Box::pin(run(&cfg, limits, character)).await
        }
        Some("daemon") => {
            let names = args[1..]
                .iter()
                .take_while(|a| !a.starts_with("--"))
                .count();
            let (limits, _) = parse_run(&args[1 + names..])?;
            Box::pin(daemon::run(&args[1..=names], limits)).await
        }
        Some(other) => bail!(
            "unknown command {other}. Available: \
             check, explore, plan, dungeon, run, daemon, copy, preset, password, gui"
        ),
    }
}
