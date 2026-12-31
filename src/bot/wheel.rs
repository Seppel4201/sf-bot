//! The wheel of fortune. The server got new commands for it in November 2026 and
//! refuses the old one with "update required". sf-api 0.5 does not know them
//! yet (issue 268), so they are built here. Format from its pull request 319.
use super::timer_done;
use chrono::{DateTime, Local};
use sf_api::command::Command;

const FREE: &str = "4";
const PAID: &str = "1";
const COINS: &str = "2";
/// Official FAQ, article 104.
pub const COINS_PER_TURN: u32 = 10;
const ENTER: &str = "WheelOfFortuneEnter";
const SPIN: &str = "WheelOfFortuneSpin";
/// Official FAQ: turns per day on one wheel.
pub const MAX_TURNS: u32 = 20;
/// Basic, basic plus, advanced, winter and winter special.
const WHEELS: u8 = 5;
/// The first three are there all year.
const NORMAL: u8 = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct Wheel {
    pub kind: u8,
    pub turns_today: u32,
    /// Only wheels with a free turn have a time.
    pub next_free: Option<DateTime<Local>>,
}

pub fn look() -> Command {
    Command::Custom {
        cmd_name: ENTER.into(),
        arguments: vec!["1".into()],
    }
}

pub fn spin(kind: u8) -> Command {
    Command::Custom {
        cmd_name: SPIN.into(),
        arguments: vec![kind.to_string(), FREE.into()],
    }
}

/// A normal wheel for one mushroom.
pub fn paid_spin(kind: u8) -> Command {
    Command::Custom {
        cmd_name: SPIN.into(),
        arguments: vec![kind.to_string(), PAID.into()],
    }
}

/// A normal wheel for lucky coins.
pub fn coin_spin(kind: u8) -> Command {
    Command::Custom {
        cmd_name: SPIN.into(),
        arguments: vec![kind.to_string(), COINS.into()],
    }
}

pub fn is_paid(cmd: &Command) -> bool {
    (0..NORMAL).any(|k| *cmd == paid_spin(k))
}

pub fn is_coin(cmd: &Command) -> bool {
    (0..NORMAL).any(|k| *cmd == coin_spin(k))
}

/// The wheel for turns that cost something. Seen live: the advanced one
/// replaces the basic one. The price is the same (FAQ 104). What the winter
/// wheels take is unknown.
pub fn normal(wheels: &[Wheel]) -> Option<&Wheel> {
    wheels.iter().find(|w| w.kind < NORMAL)
}

/// Custom commands could be anything, so only these two exact ones pass.
pub fn is_free(cmd: &Command) -> bool {
    *cmd == look() || (0..WHEELS).any(|k| *cmd == spin(k))
}

/// `wheelsactive`: a count, then kind, turns today, all turns and the time of
/// the next free turn for each wheel. `offset` is server time minus real time.
pub fn parse(raw: &str, offset: i64) -> Vec<Wheel> {
    let v: Vec<i64> = raw
        .split('/')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    v.get(1..)
        .unwrap_or_default()
        .as_chunks::<4>()
        .0
        .iter()
        .filter_map(|c| {
            Some(Wheel {
                kind: u8::try_from(c[0]).ok().filter(|k| *k < WHEELS)?,
                turns_today: u32::try_from(c[1]).ok()?,
                next_free: (c[3] > 1_000_000_000)
                    .then(|| DateTime::from_timestamp(c[3] - offset, 0))
                    .flatten()
                    // The server counts in its own wall clock, like everywhere.
                    .and_then(|t| t.naive_utc().and_local_timezone(Local).latest()),
            })
        })
        .collect()
}

pub fn next(wheels: &[Wheel], now: DateTime<Local>) -> Option<u8> {
    // Seen live: the time stays in the past after the free turn of today.
    let ready = |w: &&Wheel| w.turns_today == 0 && w.next_free.is_some_and(|t| timer_done(t, now));
    wheels.iter().find(ready).map(|w| w.kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_wheels_and_takes_only_a_free_turn() {
        let wheels = parse("2/0/0/7/1700003600/3/2/9/0/", 3600);
        assert_eq!(wheels.len(), 2);
        assert_eq!(wheels[1].next_free, None);
        let free = wheels[0].next_free.unwrap();
        assert_eq!(free.naive_local().and_utc().timestamp(), 1_700_000_000);
        assert_eq!(next(&wheels, free), None);
        assert_eq!(next(&wheels, free + chrono::Duration::seconds(20)), Some(0));
        assert!(parse("", 0).is_empty() && parse("1/0/0", 0).is_empty());
    }

    /// Both answers are from a real server.
    #[test]
    fn spins_only_once_a_day() {
        let now = Local::now();
        let wheels = |raw| parse(raw, 0);
        assert_eq!(next(&wheels("2/0/0/0/1792454401/3/0/0/0"), now), Some(0));
        assert_eq!(next(&wheels("2/0/1/1/1792454401/3/0/0/0"), now), None);
    }

    /// The answer for a character with the advanced wheel, from a real server.
    #[test]
    fn the_advanced_wheel_replaces_the_basic_one() {
        let kind = |raw| normal(&parse(raw, 0)).map(|w| (w.kind, w.turns_today));
        assert_eq!(kind("1/2/1/1/1780617601"), Some((2, 1)));
        assert_eq!(kind("2/3/0/0/0/0/4/4/0"), Some((0, 4)));
        assert_eq!(kind("1/3/0/0/0"), None);
        assert!(is_coin(&coin_spin(2)) && is_paid(&paid_spin(2)));
        assert!(!is_coin(&coin_spin(3)) && !is_paid(&paid_spin(4)));
        assert!(!is_coin(&paid_spin(0)) && !is_paid(&coin_spin(0)));
    }

    #[test]
    fn nothing_but_free_turns_is_allowed() {
        assert!(is_free(&look()) && is_free(&spin(0)));
        for (name, args) in [
            (SPIN, vec!["0", "1"]),
            (SPIN, vec!["0", "2"]),
            (SPIN, vec!["9", "4"]),
            ("PlayerMessageSend", vec!["a"]),
        ] {
            assert!(!is_free(&Command::Custom {
                cmd_name: name.into(),
                arguments: args.into_iter().map(String::from).collect(),
            }));
        }
    }
}
