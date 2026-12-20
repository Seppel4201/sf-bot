//! Notices when a character goes round in circles.
use crate::config::Config;
use chrono::{DateTime, Duration, Local};
use sf_api::command::Command;
use std::collections::HashMap;

/// After a reload the same trouble has to show up within this time to count as
/// the same one.
const AGAIN: Duration = Duration::hours(2);

/// What to do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    /// Log in again and forget everything.
    Reload,
    /// That was done already and did not help.
    Off,
}

/// The steps since the game state last changed or the bot had nothing to do.
#[derive(Debug, Default)]
pub struct Watch {
    since: Option<DateTime<Local>>,
    steps: u32,
    same: HashMap<String, u32>,
}
impl Watch {
    /// The game moved on, or the bot waits for a timer.
    pub fn calm(&mut self) {
        *self = Self::default();
    }

    /// A step that changed nothing. True if that went on for too long. Looking
    /// around takes a few steps now and then, so the time alone says nothing:
    /// there has to be a step for every minute of it.
    pub fn idle_step(&mut self, cmd: &Command, cfg: &Config, now: DateTime<Local>) -> bool {
        let since = *self.since.get_or_insert(now);
        self.steps += 1;
        let same = self.same.entry(format!("{cmd:?}")).or_default();
        *same += 1;
        let minutes = (now - since).num_minutes();
        cfg.watchdog
            && (*same > cfg.watchdog_repeats
                || (minutes >= i64::from(cfg.watchdog_minutes) && i64::from(self.steps) >= minutes))
    }
}

/// The first time a reload, then a human should look at it.
pub fn answer(reloaded: Option<DateTime<Local>>, now: DateTime<Local>) -> Stuck {
    match reloaded {
        Some(t) if now - t < AGAIN => Stuck::Off,
        _ => Stuck::Reload,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(name: &str) -> Command {
        Command::ViewPlayer { ident: name.into() }
    }

    #[test]
    fn notices_a_round_of_the_same_players() {
        // Seen live: eight players again and again, a step every seven seconds.
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let (mut watch, mut cfg, start) = (Watch::default(), Config::default(), Local::now());
        let steps = |watch: &mut Watch, cfg: &Config| {
            (0..1000).find(|n| {
                let now = start + Duration::seconds(7 * *n as i64);
                watch.idle_step(&look(names[n % 8]), cfg, now)
            })
        };
        let n = steps(&mut watch, &cfg).unwrap();
        assert!((15 * 60..17 * 60).contains(&(n * 7)), "{n}");
        // The repeats alone.
        watch.calm();
        cfg.watchdog_minutes = 240;
        assert_eq!(steps(&mut watch, &cfg), Some(20 * 8));
        watch.calm();
        cfg.watchdog = false;
        assert_eq!(steps(&mut watch, &cfg), None);
    }

    #[test]
    fn looking_around_now_and_then_is_fine() {
        let (mut watch, cfg, start) = (Watch::default(), Config::default(), Local::now());
        for n in 0..100 {
            let now = start + Duration::minutes(n * 5);
            assert!(!watch.idle_step(&look(&n.to_string()), &cfg, now), "{n}");
        }
    }

    #[test]
    fn one_reload_and_then_a_human() {
        let now = Local::now();
        assert_eq!(answer(None, now), Stuck::Reload);
        assert_eq!(answer(Some(now - Duration::minutes(20)), now), Stuck::Off);
        assert_eq!(answer(Some(now - Duration::hours(3)), now), Stuck::Reload);
    }
}
