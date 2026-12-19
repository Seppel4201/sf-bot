//! Plays all chosen characters in turn, for days. It logs in once per account,
//! keeps the sessions and sleeps until something is due. If someone else is
//! logged in or the server has trouble, it backs off for longer every time.
use crate::player::Player;
use crate::{
    bot::{
        is_night, night_left,
        runner::{self, Limits},
        Memory,
    },
    config::Config,
    current_config, gui, host, id, login,
    login::Problem,
    settings::Store,
};
use anyhow::{bail, Result};
use chrono::{DateTime, Duration, Local, Timelike};
use std::collections::HashMap;

/// A visit ends by itself when nothing is due. This is only the emergency brake.
const MAX_ACTIONS: u32 = 300;
/// Never come back sooner than this.
const MIN_BREAK_MINUTES: i64 = 5;
const FIRST_BACKOFF_MINUTES: i64 = 15;
const MAX_BACKOFF_MINUTES: i64 = 4 * 60;
/// Then a human should look at it.
const MAX_FAILS: u32 = 8;
const MAX_LOGINS: u32 = 3;

#[derive(Debug, Default)]
struct Turn {
    due: Option<DateTime<Local>>,
    fails: u32,
    off: bool,
    mem: Memory,
    mem_day: Option<chrono::NaiveDate>,
    /// What it waits for, for the GUI.
    why: String,
    /// The settings of the last visit. New ones are tried right away.
    seen: Option<Config>,
}

/// 15, 30, 60, 120 and then 240 minutes.
fn backoff(fails: u32) -> Duration {
    let minutes = FIRST_BACKOFF_MINUTES << fails.saturating_sub(1).min(10);
    Duration::minutes(minutes.min(MAX_BACKOFF_MINUTES))
}

/// When to look again after a visit that had nothing left to do.
fn next_visit(
    wait: Option<DateTime<Local>>,
    cfg: &Config,
    now: DateTime<Local>,
    jitter: Duration,
) -> DateTime<Local> {
    let latest = now + Duration::minutes(i64::from(cfg.daemon_check_minutes));
    let mut t = match wait {
        // Nothing more today, so there is nothing to look at either.
        Some(t) if t == runner::tomorrow(now) => t,
        Some(t) => t.min(latest),
        None if is_night(cfg, now) => {
            // The guard has started its shift, the rest waits for the morning.
            let hours = night_left(cfg, now);
            let past = Duration::minutes(i64::from(now.minute()));
            now + Duration::hours(i64::from(hours)) - past
        }
        None => latest,
    };
    t = t.max(now + Duration::minutes(MIN_BREAK_MINUTES));
    t + jitter
}

fn jitter() -> Duration {
    Duration::seconds(fastrand::i64(0..=180))
}

/// The named characters, or all with "autoplay" on, if their account is set up.
fn players(cfg: &Config, only: &[String]) -> Vec<(String, String)> {
    let (store, out) = (Store::new("."), login::all());
    let mut list: Vec<_> = gui::known()
        .into_iter()
        .filter(|k| only.is_empty() || only.contains(&k.id))
        .filter_map(|k| {
            let file = store.character(&k.id).ok()??;
            let chosen = (!only.is_empty() || file.settings.autoplay)
                && cfg.account(&file.account).is_some()
                && !out
                    .get(&file.account)
                    .is_some_and(|s| s.state == login::State::Out);
            // The GUI hides nothing, but `server` can narrow the list.
            (chosen && k.id.contains(&cfg.server)).then_some((k.id, file.account))
        })
        .collect();
    // Named ones keep the order they were given in.
    list.sort_by_key(|(id, _)| (only.iter().position(|o| o == id), id.clone()));
    list
}

/// Runs until it is stopped. Ends by itself only when no character is left.
pub async fn run(only: &[String], limits: Limits) -> Result<()> {
    let _lock = gui::lock_run("")?;
    runner::log("Daemon started");
    let result = tokio::select! {
        r = play(only, limits.max_actions) => r,
        () = end_after(limits.max_minutes) => {
            runner::log("Time limit reached");
            Ok(())
        }
        why = stopped() => {
            runner::log(why);
            Ok(())
        }
    };
    if let Err(e) = &result {
        runner::log(&format!("STOPPED: {e:#}"));
    }
    runner::log("Daemon ended");
    result
}

async fn end_after(minutes: Option<u64>) {
    match minutes {
        Some(m) => sleep(m * 60).await,
        None => std::future::pending().await,
    }
}

async fn stopped() -> &'static str {
    #[cfg(unix)]
    let term = async {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => "Stopped with Ctrl-C",
        () = term => "Stopped by the system",
        () = gui::stop_requested() => "Stopped from the GUI",
    }
}

async fn play(only: &[String], mut actions_left: Option<u32>) -> Result<()> {
    let mut cfg = Config::load()?;
    let mut turns: HashMap<String, Turn> = HashMap::new();
    let mut sessions: HashMap<String, Player> = HashMap::new();
    let mut said = String::new();
    // Says something once, not every few seconds.
    let mut say = |text: String| {
        if said != text {
            runner::log(&text);
            said = text;
        }
    };
    loop {
        match Config::load() {
            Ok(new) => cfg = new,
            Err(e) => say(format!("Keeping the old settings: {e:#}")),
        }
        let list = players(&cfg, only);
        // A logout by the user ends the sessions too.
        sessions.retain(|s, _| list.iter().any(|(id, _)| id.eq_ignore_ascii_case(s)));
        if list.is_empty() {
            say("No character is set to play by itself, waiting".into());
            sleep(30).await;
            continue;
        }
        let now = Local::now();
        let next = list
            .iter()
            .filter(|(id, _)| !turns.get(id).is_some_and(|t| t.off))
            .min_by_key(|(id, _)| turns.get(id).and_then(|t| t.due).unwrap_or(now));
        let Some((id, account)) = next else {
            runner::log("No character is left to play");
            return Ok(());
        };
        let turn = turns.entry(id.clone()).or_default();
        // Someone who switches something on does not want to wait for it.
        let seen = current_config(id).ok();
        if turn.fails == 0 && turn.due.is_some() && turn.seen != seen {
            runner::log(&format!("Settings changed: {id}"));
            turn.due = None;
        }
        turn.seen = seen;
        if let Some(due) = turn.due.filter(|t| *t > now) {
            gui::set_player(id);
            gui::set_waiting(Some((due, &turn.why)));
            say(format!("Next visit: {id} at {}", due.format("%H:%M")));
            let wait = (due - now).num_seconds().clamp(1, 30);
            sleep(wait as u64).await;
            continue;
        }
        gui::set_player(id);
        gui::set_waiting(None);
        let most = actions_left.unwrap_or(MAX_ACTIONS).min(MAX_ACTIONS);
        let result = visit(&cfg, id, account, &mut sessions, turn, most).await;
        let problem = result.as_ref().err().and_then(|e| e.downcast_ref());
        if result.is_ok() || problem.is_some() {
            login::note(account, problem);
        }
        let max_fails = match problem {
            // The same password will not get better.
            Some(Problem::Credentials | Problem::NoCharacters) => MAX_LOGINS,
            _ => MAX_FAILS,
        };
        let now = Local::now();
        match result {
            Ok(wait) => {
                turn.fails = 0;
                turn.due = Some(if wait.more {
                    // The others first, then go on here.
                    now + Duration::seconds(5)
                } else {
                    // With the hours of this character.
                    let cfg = turn.seen.as_ref().unwrap_or(&cfg);
                    next_visit(wait.until, cfg, now, jitter())
                });
                turn.why = wait.why;
                if let Some(left) = &mut actions_left {
                    *left = left.saturating_sub(wait.actions);
                    if *left == 0 {
                        runner::log("Action limit reached");
                        return Ok(());
                    }
                }
            }
            Err(e) if e.is::<Problem>() => {
                sessions.remove(id);
                turn.fails += 1;
                turn.due = Some(now + backoff(turn.fails) + jitter());
                turn.why = e.to_string();
                runner::log(&format!("{id}: {e:#}"));
                if turn.fails >= max_fails {
                    turn.off = true;
                    runner::log(&format!("{id} is off, too many errors in a row"));
                } else {
                    let minutes = backoff(turn.fails).num_minutes();
                    runner::log(&format!("{id}: trying again in {minutes} minutes"));
                }
            }
            // Lost mushrooms or a step with a wrong effect. Never go on alone.
            Err(e) => {
                sessions.remove(id);
                turn.off = true;
                runner::log(&format!("STOPPED: {e:#}"));
                runner::log(&format!("{id} is off until the next start"));
            }
        }
    }
}

async fn sleep(secs: u64) {
    tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
}

async fn visit(
    cfg: &Config,
    want: &str,
    account: &str,
    sessions: &mut HashMap<String, Player>,
    turn: &mut Turn,
    most: u32,
) -> Result<runner::Pause> {
    if !sessions.contains_key(want) {
        let Some(entry) = cfg.account(account) else {
            bail!("the account {account} is not set up");
        };
        // One login gives all characters of an account.
        let all = crate::log_in(cfg, entry).await?;
        for s in all {
            // A session that still works is kept.
            sessions.entry(id(&host(&s), s.username())).or_insert(s);
        }
    }
    let key = sessions
        .keys()
        .find(|k| k.eq_ignore_ascii_case(want))
        .cloned();
    let Some(s) = key.and_then(|k| sessions.get_mut(&k)) else {
        bail!("{want} is not on the account {account}");
    };
    let today = Local::now().date_naive();
    if turn.mem_day != Some(today) {
        turn.mem = Memory::default();
        turn.mem_day = Some(today);
    }
    runner::log(&format!("Visit: {want}"));
    let limits = Limits {
        max_actions: Some(most),
        visit: true,
        ..Limits::default()
    };
    runner::run_with(s, &current_config(want)?, limits, &mut turn.mem).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_longer_every_time() {
        let minutes: Vec<_> = (1..=7).map(|n| backoff(n).num_minutes()).collect();
        assert_eq!(minutes, [15, 30, 60, 120, 240, 240, 240]);
        assert_eq!(backoff(1000).num_minutes(), 240);
    }

    #[test]
    fn the_next_visit_is_neither_too_soon_nor_too_late() {
        let none = Duration::zero();
        let now = Local::now();
        let cfg = Config {
            sleep_from_hour: 0,
            sleep_to_hour: 0,
            daemon_check_minutes: 30,
            ..Config::default()
        };
        let after = |wait| (next_visit(wait, &cfg, now, none) - now).num_minutes();
        assert_eq!(after(Some(now + Duration::minutes(1))), 5);
        assert_eq!(after(Some(now + Duration::minutes(12))), 12);
        assert_eq!(after(Some(now + Duration::hours(9))), 30);
        assert_eq!(after(None), 30);

        let night = now.with_hour(3).and_then(|t| t.with_minute(20)).unwrap();
        let cfg = Config {
            sleep_from_hour: 2,
            sleep_to_hour: 7,
            ..cfg
        };
        let t = next_visit(None, &cfg, night, none);
        assert_eq!((t.hour(), t.minute()), (7, 0));
    }
}
