//! Plays all chosen characters for days, each in a task of its own. It logs in
//! once per account, keeps the sessions and sleeps until something is due. If someone else is
//! logged in or the server has trouble, it backs off for longer every time.
use crate::player::Player;
use crate::{
    bot::{
        event_waits, is_night, night_left,
        runner::{self, Limits},
        watch::Stuck,
        Memory,
    },
    config::Config,
    current_config, gui, host, id, login,
    login::Problem,
    settings::Store,
};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, Local, Timelike};
use std::{
    collections::HashMap,
    future::Future,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    time::Duration as StdDuration,
};
use tokio::{
    task::{self, AbortHandle, JoinSet},
    time::Instant,
};

/// A visit ends by itself when nothing is due. This is only the emergency brake.
const MAX_ACTIONS: u32 = 300;
/// Never come back sooner than this.
const MIN_BREAK_MINUTES: i64 = 5;
const FIRST_BACKOFF_MINUTES: i64 = 15;
const MAX_BACKOFF_MINUTES: i64 = 4 * 60;
/// Nobody waits longer for a server that is back.
const MAX_SERVER_MINUTES: i64 = 60;
/// Only for trouble that does not pass by itself, like a wrong password.
const MAX_LOGINS: u32 = 3;
/// Settings, logouts and timers are noticed this fast.
const LOOK_AGAIN: StdDuration = StdDuration::from_secs(3);
/// So long the others may finish a step at the end.
const LAST_STEPS: StdDuration = StdDuration::from_secs(30);

#[derive(Debug, Default)]
struct Turn {
    account: String,
    /// A task plays it right now.
    playing: bool,
    /// Tells the visit to end after its step.
    leave: Arc<AtomicBool>,
    due: Option<DateTime<Local>>,
    fails: u32,
    /// How many of the last failures in a row will not pass by themselves.
    refused: u32,
    off: bool,
    /// The user wants a fresh start, the visit has to end first.
    reload: bool,
    /// The next visit logs in again.
    fresh: bool,
    mem: Memory,
    mem_day: Option<chrono::NaiveDate>,
    /// What it waits for, for the GUI.
    why: String,
    /// The settings of the last visit. New ones are tried right away.
    seen: Option<Config>,
}

impl Turn {
    /// Forgets everything but the limits of the day, which are on disk, and
    /// logs in again. Settings and the password stay.
    fn start_over(&mut self, mem: Memory) {
        self.mem = mem;
        self.fresh = true;
        self.due = None;
        self.fails = 0;
        self.refused = 0;
        self.off = false;
        self.reload = false;
        self.why.clear();
    }
}

/// 15, 30, 60, 120 and then 240 minutes. Sooner if the server is down, and
/// without internet always 15, because then no server notices the tries.
fn backoff(fails: u32, problem: &Problem) -> Duration {
    let most = match problem {
        Problem::Network => FIRST_BACKOFF_MINUTES,
        Problem::Server(_) | Problem::Trouble => MAX_SERVER_MINUTES,
        _ => MAX_BACKOFF_MINUTES,
    };
    let minutes = FIRST_BACKOFF_MINUTES << fails.saturating_sub(1).min(10);
    Duration::minutes(minutes.min(most))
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

/// The named characters, or all with "autoplay" on, if their account is set up
/// and not paused.
pub fn players(cfg: &Config, only: &[String]) -> Vec<(String, String)> {
    let (store, out) = (Store::new("."), login::all());
    let mut list: Vec<_> = gui::known()
        .into_iter()
        .filter(|k| only.is_empty() || only.contains(&k.id))
        .filter_map(|k| {
            let file = store.character(&k.id).ok()??;
            let chosen = (!only.is_empty() || file.settings.autoplay)
                && cfg.account(&file.account).is_some()
                && !cfg.is_paused(&file.account)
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
    let _lock = gui::lock_run()?;
    if only.is_empty() {
        gui::note_daemon();
    }
    runner::log("Daemon started");
    let world = Real {
        only,
        pools: Mutex::default(),
    };
    let result = tokio::select! {
        r = play(&world, limits.max_actions) => r,
        () = end_after(limits.max_minutes) => {
            runner::log("Time limit reached");
            Ok(())
        }
        why = async {
            let why = stopped().await;
            runner::dress_all().await;
            why
        } => {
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

/// One visit to a character, as a task of its own.
struct Job {
    id: String,
    account: String,
    cfg: Config,
    mem: Memory,
    /// What is left of the limit for all characters.
    budget: Option<Arc<AtomicU32>>,
    leave: Arc<AtomicBool>,
    /// With a new session.
    fresh: bool,
}
struct Done {
    mem: Memory,
    result: Result<runner::Pause>,
}

/// Where the characters come from and how one is played. Tests make up both.
trait World {
    fn config(&self) -> Result<Config>;
    /// The characters and their accounts.
    fn players(&self, cfg: &Config) -> Vec<(String, String)>;
    fn settings(&self, id: &str) -> Option<Config>;
    /// An event that closes soon has something to do for this character.
    fn event_waits(&self, id: &str, mem: &Memory) -> bool;
    /// The user switched off this character or its account. Not if the file is
    /// just unreadable, because a pause also forgets why a character was stopped.
    fn is_paused(&self, cfg: &Config, id: &str, account: &str) -> bool;
    /// The user asked for a fresh start of this character. True only once.
    fn wants_reload(&self, id: &str) -> bool;
    /// False after a logout.
    fn may_play(&self, cfg: &Config, account: &str) -> bool;
    fn visit(&self, job: Job) -> impl Future<Output = Done> + Send + 'static;
}

/// The sessions of one account. A character takes its own along and brings it
/// back, so nobody waits for another one except during a login.
#[derive(Default)]
struct Pool {
    sessions: HashMap<String, Player>,
    failed: Option<(DateTime<Local>, Problem)>,
}
type Shared = Arc<tokio::sync::Mutex<Pool>>;

impl Pool {
    /// One failed login counts for all characters of the account for a while.
    /// Otherwise each of them would send the same wrong password.
    fn recent_failure(&self, now: DateTime<Local>) -> Option<Problem> {
        let (at, problem) = self.failed.as_ref()?;
        let fresh = now - *at < Duration::minutes(FIRST_BACKOFF_MINUTES - 1);
        fresh.then(|| problem.clone())
    }
    /// A reload by the user tries the login again at once. The characters that
    /// were reloaded together still share one try.
    fn forget_failure(&mut self, now: DateTime<Local>) {
        let old = |(at, _): &(DateTime<Local>, _)| now - *at >= Duration::minutes(1);
        if self.failed.as_ref().is_some_and(old) {
            self.failed = None;
        }
    }

    async fn take(&mut self, cfg: &Config, want: &str, account: &str) -> Result<Player> {
        if !self.has(want) {
            if let Some(problem) = self.recent_failure(Local::now()) {
                return Err(problem.into());
            }
            let Some(entry) = cfg.account(account) else {
                bail!("the account {account} is not set up");
            };
            // One login gives all characters of an account.
            match crate::log_in(cfg, entry).await {
                Ok(all) => {
                    self.failed = None;
                    for s in all {
                        // A session that still works is kept.
                        let id = id(&host(&s), s.username());
                        self.sessions.entry(id).or_insert(s);
                    }
                }
                Err(problem) => {
                    if problem != Problem::LoggedOut {
                        self.failed = Some((Local::now(), problem.clone()));
                    }
                    return Err(problem.into());
                }
            }
        }
        let key = self.key(want);
        key.and_then(|k| self.sessions.remove(&k))
            .with_context(|| format!("{want} is not on the account {account}"))
    }
    fn key(&self, want: &str) -> Option<String> {
        let mut keys = self.sessions.keys();
        keys.find(|k| k.eq_ignore_ascii_case(want)).cloned()
    }
    fn has(&self, want: &str) -> bool {
        self.key(want).is_some()
    }
}

struct Real<'a> {
    only: &'a [String],
    pools: Mutex<HashMap<String, Shared>>,
}
impl World for Real<'_> {
    fn config(&self) -> Result<Config> {
        Config::load()
    }
    fn players(&self, cfg: &Config) -> Vec<(String, String)> {
        players(cfg, self.only)
    }
    fn settings(&self, id: &str) -> Option<Config> {
        current_config(id).ok()
    }
    fn event_waits(&self, id: &str, mem: &Memory) -> bool {
        let (Some(cfg), Some(gs)) = (self.settings(id), gui::saved_state(id)) else {
            return false;
        };
        event_waits(&gs, &cfg, mem, Local::now())
    }
    fn is_paused(&self, cfg: &Config, id: &str, account: &str) -> bool {
        let by_itself = || match Store::new(".").character(id) {
            Ok(Some(file)) => file.settings.autoplay,
            _ => true,
        };
        cfg.is_paused(account) || (self.only.is_empty() && !by_itself())
    }
    fn wants_reload(&self, id: &str) -> bool {
        gui::take_reload(id)
    }
    fn may_play(&self, cfg: &Config, account: &str) -> bool {
        cfg.account(account).is_some() && !login::is_out(account)
    }
    fn visit(&self, job: Job) -> impl Future<Output = Done> + Send + 'static {
        let mut pools = self.pools.lock().unwrap_or_else(|e| e.into_inner());
        let pool = pools.entry(job.account.clone()).or_default().clone();
        visit(pool, job)
    }
}

async fn visit(pool: Shared, mut job: Job) -> Done {
    let result = visit_with(&pool, &mut job).await;
    Done {
        mem: job.mem,
        result,
    }
}
async fn visit_with(pool: &Shared, job: &mut Job) -> Result<runner::Pause> {
    let want = &job.id;
    let mut s = {
        let mut pool = pool.lock().await;
        if job.fresh {
            pool.forget_failure(Local::now());
            if let Some(key) = pool.key(want) {
                pool.sessions.remove(&key);
            }
        }
        pool.take(&job.cfg, want, &job.account).await?
    };
    runner::log("Visit");
    let limits = Limits {
        max_actions: Some(MAX_ACTIONS),
        visit: true,
        budget: job.budget.clone(),
        leave: job.leave.clone(),
        ..Limits::default()
    };
    let pause = runner::run_with(&mut s, &current_config(want)?, limits, &mut job.mem).await?;
    // After an error the session is gone.
    pool.lock().await.sessions.insert(want.clone(), s);
    Ok(pause)
}

fn doing(until: Option<DateTime<Local>>, why: &str, off: bool) -> Option<gui::Doing> {
    Some(gui::Doing {
        until,
        why: why.into(),
        off,
    })
}

/// Who comes next: first those with a running event, then the one that is due for
/// the longest time.
fn next<'a>(
    list: &'a [(String, String)],
    turns: &HashMap<String, Turn>,
    now: DateTime<Local>,
    event: impl Fn(&str, Option<&Turn>) -> bool,
) -> Option<&'a (String, String)> {
    let due = |id: &String| turns.get(id).and_then(|t| t.due).unwrap_or(now);
    list.iter()
        .filter(|(id, _)| turns.get(id).is_none_or(|t| !t.off && !t.playing))
        .filter(|(id, _)| due(id) <= now)
        .min_by_key(|(id, _)| (!event(id, turns.get(id)), due(id)))
}

/// Starts a task for every character that is due, as many at once as allowed,
/// and takes the results. No character waits for another one.
async fn play<W: World>(world: &W, max_actions: Option<u32>) -> Result<()> {
    let budget = max_actions.map(|n| Arc::new(AtomicU32::new(n)));
    let used_up = || {
        let left = budget.as_ref().map(|b| b.load(Ordering::Relaxed));
        left == Some(0)
    };
    let mut cfg = world.config()?;
    let mut turns: HashMap<String, Turn> = HashMap::new();
    let mut visits: JoinSet<Done> = JoinSet::new();
    let mut tasks: HashMap<task::Id, (String, AbortHandle)> = HashMap::new();
    // Not all in the same second.
    let mut next_start = Instant::now();
    let mut said = String::new();
    // Says something once, not every few seconds.
    let mut say = |text: String| {
        if said != text {
            runner::log(&text);
            said = text;
        }
    };
    loop {
        match world.config() {
            Ok(new) => cfg = new,
            Err(e) => say(format!("Keeping the old settings: {e:#}")),
        }
        // A logout by the user ends the sessions too.
        turns.retain(|id, turn| {
            let stays = world.may_play(&cfg, &turn.account);
            if !stays {
                for (_, task) in tasks.values().filter(|(x, _)| x == id) {
                    task.abort();
                }
                gui::note_player(id, None);
            }
            stays
        });
        // A pause waits for the step that is under way.
        turns.retain(|id, turn| {
            let paused = world.is_paused(&cfg, id, &turn.account);
            if world.wants_reload(id) {
                runner::log_as(id, "Reloading, as you asked");
                turn.reload = true;
            }
            if turn.reload && !turn.playing {
                turn.start_over(Memory::default());
                gui::note_player(id, doing(None, "", false));
            }
            turn.leave.store(paused || turn.reload, Ordering::Relaxed);
            let stays = !paused || turn.playing;
            if !stays {
                runner::log_as(id, "Paused");
                gui::note_player(id, None);
            }
            stays
        });
        let list = world.players(&cfg);
        if used_up() {
            // The others finish their step.
            let rest = async { while visits.join_next().await.is_some() {} };
            let _ = tokio::time::timeout(LAST_STEPS, rest).await;
            runner::log("Action limit reached");
            return Ok(());
        }
        if list.is_empty() && visits.is_empty() {
            say("No character is set to play by itself, waiting".into());
        } else if visits.is_empty()
            && list
                .iter()
                .all(|(id, _)| turns.get(id).is_some_and(|t| t.off))
        {
            runner::log("No character is left to play");
            return Ok(());
        }
        let now = Local::now();
        for (id, _) in &list {
            let Some(turn) = turns.get_mut(id).filter(|t| !t.off && !t.playing) else {
                continue;
            };
            // Someone who switches something on does not want to wait for it.
            let seen = world.settings(id);
            if turn.fails == 0 && turn.seen != seen {
                runner::log_as(id, "Settings changed");
                turn.due = None;
                turn.mem.rest.clear();
            }
            turn.seen = seen;
        }
        let free = visits.len() < cfg.at_once() && Instant::now() >= next_start;
        let none = Memory::default();
        let event = |id: &str, t: Option<&Turn>| world.event_waits(id, t.map_or(&none, |t| &t.mem));
        let chosen = free.then(|| next(&list, &turns, now, event)).flatten();
        if let Some((id, account)) = chosen {
            let turn = turns.entry(id.clone()).or_default();
            let today = now.date_naive();
            if turn.mem_day != Some(today) {
                turn.mem = Memory {
                    reloaded: turn.mem.reloaded,
                    ..Memory::default()
                };
                turn.mem_day = Some(today);
            }
            turn.account.clone_from(account);
            turn.playing = true;
            turn.seen = world.settings(id);
            gui::note_player(id, doing(None, "", false));
            let job = Job {
                id: id.clone(),
                account: account.clone(),
                cfg: cfg.clone(),
                mem: std::mem::take(&mut turn.mem),
                budget: budget.clone(),
                leave: turn.leave.clone(),
                fresh: std::mem::take(&mut turn.fresh),
            };
            let work = world.visit(job);
            let name = id.clone();
            let task = visits.spawn(async move { runner::as_character(&name, work).await });
            tasks.insert(task.id(), (id.clone(), task));
            next_start = Instant::now() + StdDuration::from_millis(fastrand::u64(2000..=6000));
            continue;
        }
        let ended = tokio::select! {
            Some(r) = visits.join_next_with_id() => r,
            () = tokio::time::sleep(LOOK_AGAIN) => continue,
        };
        let (task, done) = match ended {
            Ok((task, done)) => (task, Some(done)),
            Err(e) => (e.id(), None),
        };
        let Some((id, _)) = tasks.remove(&task) else {
            continue;
        };
        // Gone after a logout.
        let Some(turn) = turns.get_mut(&id) else {
            continue;
        };
        turn.playing = false;
        match done {
            Some(done) => {
                turn.mem = done.mem;
                after_visit(&id, turn, done.result, &cfg);
            }
            None => {
                turn.off = true;
                runner::log_as(&id, "STOPPED: an error in the program");
                runner::log_as(&id, "Off until the next start");
            }
        }
        gui::note_player(&id, doing(turn.due, &turn.why, turn.off));
    }
}

/// When the character is due again. An error concerns only this one.
fn after_visit(id: &str, turn: &mut Turn, result: Result<runner::Pause>, cfg: &Config) {
    let log = |text: &str| runner::log_as(id, text);
    let problem = result
        .as_ref()
        .err()
        .and_then(|e| e.downcast_ref::<Problem>())
        .cloned();
    if (result.is_ok() || problem.is_some()) && !cfg!(test) {
        login::note(&turn.account, problem.as_ref());
    }
    let now = Local::now();
    match (result, problem) {
        (Ok(wait), _) => {
            turn.fails = 0;
            turn.refused = 0;
            let due = if wait.more {
                // The others first, then go on here.
                now + Duration::seconds(5)
            } else {
                // With the hours of this character.
                let cfg = turn.seen.as_ref().unwrap_or(cfg);
                next_visit(wait.until, cfg, now, jitter())
            };
            turn.due = Some(due);
            turn.why = wait.why;
            match wait.stuck {
                Some(Stuck::Reload) => {
                    log("Stuck, logging in again once");
                    turn.start_over(Memory {
                        reloaded: Some(now),
                        ..Memory::default()
                    });
                }
                Some(Stuck::Off) => {
                    turn.off = true;
                    turn.why = format!("stuck: {}", turn.why);
                    log("Still stuck after the reload, paused");
                }
                None => log(&format!("Next visit at {}", due.format("%H:%M"))),
            }
        }
        (Err(e), Some(problem)) => {
            turn.fails += 1;
            let pause = backoff(turn.fails, &problem);
            turn.due = Some(now + pause + jitter());
            turn.why = e.to_string();
            log(&format!("Problem: {e:#}"));
            // Nobody may be there to start it again, so it keeps trying. Only the
            // same wrong password will not get better.
            turn.refused = if problem.passes() {
                0
            } else {
                turn.refused + 1
            };
            if turn.refused >= MAX_LOGINS {
                turn.off = true;
                log("Off, too many errors in a row");
            } else {
                let minutes = pause.num_minutes();
                log(&format!("Trying again in {minutes} minutes"));
            }
        }
        // Lost mushrooms or a step with a wrong effect. Never go on alone.
        (Err(e), None) => {
            turn.off = true;
            // The numbers before and after are only for the log.
            let why = e.to_string();
            turn.why = why.split(": before ").next().unwrap_or(&why).into();
            log(&format!("STOPPED: {e:#}"));
            log("Off until the next start");
        }
    }
}

async fn sleep(secs: u64) {
    tokio::time::sleep(StdDuration::from_secs(secs)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::watch;

    #[test]
    fn backs_off_longer_every_time() {
        let minutes = |problem: Problem| {
            let all = (1..=6).chain([1000]);
            all.map(|n| backoff(n, &problem).num_minutes())
                .collect::<Vec<_>>()
        };
        assert_eq!(minutes(Problem::Conflict), [15, 30, 60, 120, 240, 240, 240]);
        assert_eq!(minutes(Problem::Trouble), [15, 30, 60, 60, 60, 60, 60]);
        assert_eq!(minutes(Problem::Network), [15; 7]);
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

    /// Made-up characters. Every visit takes ten seconds.
    struct Fake {
        cfg: Config,
        ids: Vec<&'static str>,
        out: Mutex<Vec<&'static str>>,
        fails: fn(&str) -> Option<anyhow::Error>,
        events: Vec<&'static str>,
        paused: Mutex<Vec<&'static str>>,
        reload: Mutex<Vec<&'static str>>,
        /// These always go round in circles.
        stuck: Vec<&'static str>,
        seen: Arc<Mutex<Seen>>,
    }
    #[derive(Default)]
    struct Seen {
        now: Vec<String>,
        most: usize,
        visits: Vec<(String, Instant)>,
        /// Visits with a new login.
        fresh: Vec<String>,
        actions: u32,
    }
    impl Fake {
        fn new(parallel: bool, max_parallel: u32) -> Self {
            Self {
                cfg: Config {
                    parallel,
                    max_parallel,
                    ..Config::default()
                },
                ids: vec!["s1_a", "s1_b", "s2_c", "s2_d"],
                out: Mutex::default(),
                fails: |_| None,
                events: Vec::new(),
                paused: Mutex::default(),
                reload: Mutex::default(),
                stuck: Vec::new(),
                seen: Arc::default(),
            }
        }
        async fn run(&self, minutes: u64, actions: Option<u32>) -> Option<Result<()>> {
            let time = StdDuration::from_secs(minutes * 60);
            tokio::time::timeout(time, play(self, actions)).await.ok()
        }
        fn visits(&self, id: &str) -> usize {
            let seen = self.seen.lock().unwrap();
            seen.visits.iter().filter(|(x, _)| x == id).count()
        }
    }
    impl World for Fake {
        fn config(&self) -> Result<Config> {
            Ok(self.cfg.clone())
        }
        fn players(&self, cfg: &Config) -> Vec<(String, String)> {
            let all = self.ids.iter().map(|id| (id.to_string(), id.to_string()));
            all.filter(|(id, a)| self.may_play(cfg, a) && !self.is_paused(cfg, id, a))
                .collect()
        }
        fn settings(&self, _: &str) -> Option<Config> {
            Some(self.cfg.clone())
        }
        fn event_waits(&self, id: &str, _: &Memory) -> bool {
            self.events.contains(&id)
        }
        fn is_paused(&self, _: &Config, id: &str, _: &str) -> bool {
            self.paused.lock().unwrap().contains(&id)
        }
        fn wants_reload(&self, id: &str) -> bool {
            let mut list = self.reload.lock().unwrap();
            let before = list.len();
            list.retain(|x| *x != id);
            list.len() < before
        }
        fn may_play(&self, _: &Config, account: &str) -> bool {
            !self.out.lock().unwrap().contains(&account)
        }
        fn visit(&self, job: Job) -> impl Future<Output = Done> + Send + 'static {
            let (seen, fails) = (self.seen.clone(), self.fails);
            let stuck = self.stuck.contains(&job.id.as_str());
            async move {
                {
                    let mut s = seen.lock().unwrap();
                    assert!(!s.now.contains(&job.id), "twice at the same time");
                    s.now.push(job.id.clone());
                    s.most = s.most.max(s.now.len());
                    s.visits.push((job.id.clone(), Instant::now()));
                    if job.fresh {
                        s.fresh.push(job.id.clone());
                    }
                }
                tokio::time::sleep(StdDuration::from_secs(10)).await;
                let failure = fails(&job.id);
                let mut s = seen.lock().unwrap();
                s.now.retain(|x| *x != job.id);
                if let Some(b) = &job.budget {
                    if b.load(Ordering::Relaxed) > 0 {
                        b.fetch_sub(1, Ordering::Relaxed);
                        s.actions += 1;
                    }
                }
                let result = match failure {
                    Some(e) => Err(e),
                    None => Ok(runner::Pause {
                        more: job.budget.is_some(),
                        stuck: stuck.then(|| watch::answer(job.mem.reloaded, Local::now())),
                        why: "Look at someone".into(),
                        ..Default::default()
                    }),
                };
                Done {
                    mem: job.mem,
                    result,
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn all_characters_play_at_the_same_time() {
        // Starts are 2 to 6 seconds apart, so at least two overlap.
        let all = Fake::new(true, 0);
        assert!(all.run(1, None).await.is_none());
        let seen = all.seen.lock().unwrap();
        assert!(seen.most >= 2, "{}", seen.most);
        assert_eq!(seen.visits.len(), 4);
        for pair in seen.visits.windows(2) {
            let apart = (pair[1].1 - pair[0].1).as_secs_f32();
            assert!((2.0..10.0).contains(&apart), "{apart}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn fewer_at_the_same_time_if_wanted() {
        for (parallel, n, most) in [(false, 0, 1), (false, 3, 1), (true, 1, 1), (true, 2, 2)] {
            let few = Fake::new(parallel, n);
            assert!(few.run(2, None).await.is_none());
            let seen = few.seen.lock().unwrap();
            assert_eq!((seen.most, seen.visits.len()), (most, 4), "{parallel} {n}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn running_events_do_not_wait_for_a_free_place() {
        let mut one = Fake::new(true, 1);
        one.events = vec!["s1_b", "s2_d"];
        assert!(one.run(2, None).await.is_none());
        let seen = one.seen.lock().unwrap();
        let order: Vec<_> = seen.visits.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(order, ["s1_b", "s2_d", "s1_a", "s2_c"]);
    }

    #[tokio::test(start_paused = true)]
    async fn trouble_with_one_character_does_not_stop_the_others() {
        let mut world = Fake::new(true, 0);
        world.fails = |id| match id {
            "s1_a" => Some(anyhow::anyhow!("mushrooms fell from 2 to 1")),
            "s1_b" => Some(Problem::Conflict.into()),
            "s2_c" => panic!("a test of a broken visit"),
            _ => None,
        };
        assert!(world.run(2, None).await.is_none());
        for id in ["s1_a", "s1_b", "s2_c", "s2_d"] {
            assert_eq!(world.visits(id), 1, "{id}");
        }
        // Once everybody is off, the bot ends.
        world.ids = vec!["s1_a", "s2_c"];
        assert!(world.run(2, None).await.unwrap().is_ok());
    }

    #[test]
    fn every_account_outlives_long_trouble_but_not_a_wrong_password() {
        let cfg = Config::default();
        let gives_up = |tries, problem: Problem| {
            let mut turn = Turn::default();
            for _ in 0..tries {
                after_visit("s1_a", &mut turn, Err(problem.clone().into()), &cfg);
            }
            turn.off
        };
        for problem in [
            Problem::Network,
            Problem::Trouble,
            Problem::Server("s1.sfgame.eu".into()),
            Problem::Keyring,
            Problem::Conflict,
            Problem::Errors,
            Problem::Other("server full".into()),
        ] {
            assert!(!gives_up(50, problem));
        }
        assert!(!gives_up(2, Problem::Credentials));
        assert!(gives_up(3, Problem::Credentials));

        // One refusal after a long outage is not the third wrong password.
        let mut turn = Turn::default();
        for problem in [Problem::Network, Problem::Network, Problem::Credentials] {
            after_visit("s1_a", &mut turn, Err(problem.into()), &cfg);
        }
        assert!(!turn.off);
    }

    #[tokio::test(start_paused = true)]
    async fn the_limit_of_actions_counts_for_all_together() {
        let world = Fake::new(true, 0);
        assert!(world.run(10, Some(3)).await.unwrap().is_ok());
        assert_eq!(world.seen.lock().unwrap().actions, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_logout_ends_only_this_account() {
        let world = Fake::new(true, 0);
        let logout = async {
            tokio::time::sleep(StdDuration::from_secs(1)).await;
            world.out.lock().unwrap().push("s1_a");
        };
        let (end, ()) = tokio::join!(world.run(2, None), logout);
        assert!(end.is_none());
        let seen = world.seen.lock().unwrap();
        // Its visit was cut off, the others came to their end.
        assert_eq!(seen.now, ["s1_a"]);
        assert_eq!(seen.visits.len(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_lets_the_step_end_and_the_others_play() {
        let world = Fake::new(true, 0);
        let user = async {
            tokio::time::sleep(StdDuration::from_secs(1)).await;
            world.paused.lock().unwrap().push("s1_a");
            tokio::time::sleep(StdDuration::from_secs(59)).await;
            // Its visit came to its end and no other one began.
            assert!(world.seen.lock().unwrap().now.is_empty());
            assert_eq!(world.visits("s1_a"), 1);
            world.paused.lock().unwrap().clear();
        };
        let (end, ()) = tokio::join!(world.run(2, None), user);
        assert!(end.is_none());
        // Back at once, the others still wait for their next visit.
        assert_eq!(world.visits("s1_a"), 2);
        assert_eq!(world.visits("s1_b"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_loop_gets_one_reload_and_then_a_pause() {
        let mut world = Fake::new(true, 0);
        world.stuck = vec!["s1_a"];
        assert!(world.run(4, None).await.is_none());
        // One normal visit, one with a new login, then no more.
        assert_eq!(world.visits("s1_a"), 2);
        assert_eq!(world.seen.lock().unwrap().fresh, ["s1_a"]);
        assert_eq!(world.visits("s1_b"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reload_by_hand_logs_in_again_and_goes_on() {
        let mut world = Fake::new(true, 0);
        world.fails = |id| (id == "s1_b").then(|| anyhow::anyhow!("mushrooms fell from 2 to 1"));
        let user = async {
            // One in the middle of its visit, one that is off.
            tokio::time::sleep(StdDuration::from_secs(60)).await;
            assert!(world.seen.lock().unwrap().fresh.is_empty());
            *world.reload.lock().unwrap() = vec!["s1_a", "s1_b"];
        };
        let (end, ()) = tokio::join!(world.run(2, None), user);
        assert!(end.is_none());
        let mut fresh = world.seen.lock().unwrap().fresh.clone();
        fresh.sort();
        assert_eq!(fresh, ["s1_a", "s1_b"]);
        for (id, n) in [("s1_a", 2), ("s1_b", 2), ("s2_c", 1), ("s2_d", 1)] {
            assert_eq!(world.visits(id), n, "{id}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn with_everybody_paused_the_bot_waits() {
        let world = Fake::new(true, 0);
        *world.paused.lock().unwrap() = world.ids.clone();
        assert!(world.run(60, None).await.is_none());
        assert!(world.seen.lock().unwrap().visits.is_empty());
    }

    #[test]
    fn a_wrong_password_is_not_sent_by_every_character() {
        let now = Local::now();
        let pool = Pool {
            failed: Some((now, Problem::Credentials)),
            ..Pool::default()
        };
        let after = |m| pool.recent_failure(now + Duration::minutes(m));
        assert_eq!(after(1), Some(Problem::Credentials));
        assert_eq!(after(FIRST_BACKOFF_MINUTES), None);
    }

    #[test]
    fn a_reload_by_hand_does_not_wait_for_the_next_login() {
        let now = Local::now();
        let after = |seconds| {
            let mut pool = Pool {
                failed: Some((now, Problem::Network)),
                ..Pool::default()
            };
            let later = now + Duration::seconds(seconds);
            pool.forget_failure(later);
            pool.recent_failure(later)
        };
        // Another character of the account has just tried it.
        assert_eq!(after(5), Some(Problem::Network));
        assert_eq!(after(90), None);
    }
}
