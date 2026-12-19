//! Arena manager, the idle game. Its money is worth nothing elsewhere. There is
//! always something to buy, so purchases per hour are limited. Not live-tested.
use super::{act, nothing, Decision, Memory};
use crate::{
    config::Config,
    settings::{IdleRule, IdleStrategy},
};
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::{Command, IdleUpgradeAmount},
    gamestate::{
        idle::{IdleBuilding, IdleBuildingType, IdleGame},
        GameState,
    },
};

/// The numbers get far too big for integers, but only their ratio matters.
fn num(n: &impl ToString) -> f64 {
    n.to_string().parse().unwrap_or(f64::MAX)
}

/// At 25, 50, 100, 250, 500, 1000 and so on the profit doubles and a cycle gets
/// a fifth shorter, says
/// <https://www.number13.de/shakes-fidget-level-guide-zum-arena-manager/>.
/// Four saved games with levels from 2800 to 9700 fit to 2500 and 5000 as the
/// next ones, and to the growth of the prices.
const MILESTONE_GAIN: f64 = 2.0 / 0.8;
/// Every level makes the next one dearer, same source.
const GROWTH: f64 = 1.03;
/// "Collect 20+ runes before you sacrifice them."
/// <https://playa-games.helpshift.com/hc/faq/30-arena-manager>
const FEWEST_RUNES: f64 = 20.0;

fn next_milestone(level: u32) -> u32 {
    let mut step = 1;
    loop {
        if let Some(m) = [25, 50, 100]
            .map(|m| m * step)
            .into_iter()
            .find(|m| *m > level)
        {
            return m;
        }
        step *= 10;
    }
}

const AMOUNTS: [(IdleUpgradeAmount, u32); 4] = [
    (IdleUpgradeAmount::Hundred, 100),
    (IdleUpgradeAmount::TwentyFive, 25),
    (IdleUpgradeAmount::Ten, 10),
    (IdleUpgradeAmount::One, 1),
];

/// The server names the prices.
fn price(b: &IdleBuilding, n: u32) -> f64 {
    num(match n {
        100 => &b.upgrade_cost_100x,
        25 => &b.upgrade_cost_25x,
        10 => &b.upgrade_cost_10x,
        _ => &b.upgrade_cost,
    })
}

/// Additional money per second for `n` more levels, per price.
fn worth(b: &IdleBuilding, n: u32) -> f64 {
    let secs = match (b.cycle_start, b.cycle_end) {
        (Some(a), Some(z)) => ((z - a).num_seconds() as f64).max(1.0),
        _ => 1.0,
    };
    let now = num(&b.earning) / secs;
    let (mut at, mut factor) = (b.level, 1.0);
    while next_milestone(at) <= b.level + n {
        at = next_milestone(at);
        factor *= MILESTONE_GAIN;
    }
    let then = now * f64::from(b.level + n) / f64::from(b.level.max(1)) * factor;
    (then - now) / price(b, n)
}

type Buy = (IdleBuildingType, IdleUpgradeAmount, u32);

/// The building that pays for itself first of all that can be bought now. Of
/// that one as much as possible, because the purchases per hour are limited.
fn payback(idle: &IdleGame, money: f64) -> Option<Buy> {
    let all = idle.buildings.iter().flat_map(|(typ, b)| {
        AMOUNTS
            .into_iter()
            .filter(move |(_, n)| (f64::MIN_POSITIVE..=money).contains(&price(b, *n)))
            .map(move |(_, n)| {
                // One that was never bought earns nothing yet, take it.
                let worth = if b.level == 0 {
                    f64::INFINITY
                } else {
                    worth(b, n)
                };
                (worth, (typ, n))
            })
    });
    let (_, (typ, ..)) = all.max_by(|a, b| a.0.total_cmp(&b.0))?;
    AMOUNTS
        .into_iter()
        .find(|(_, n)| (f64::MIN_POSITIVE..=money).contains(&price(&idle.buildings[typ], *n)))
        .map(|(amount, n)| (typ, amount, n))
}

/// The building with the cheapest way to its next milestone. If not even one
/// level of it can be bought, the money is saved.
fn milestone(idle: &IdleGame, money: f64) -> Option<Buy> {
    let way = |b: &IdleBuilding| {
        let steps = f64::from(next_milestone(b.level) - b.level);
        num(&b.upgrade_cost) * (GROWTH.powf(steps) - 1.0) / (GROWTH - 1.0)
    };
    let (typ, b) = idle
        .buildings
        .iter()
        .filter(|(_, b)| num(&b.upgrade_cost) > 0.0)
        .min_by(|a, b| way(a.1).total_cmp(&way(b.1)))?;
    AMOUNTS
        .into_iter()
        .find(|(_, n)| {
            b.level + n <= next_milestone(b.level)
                && (f64::MIN_POSITIVE..=money).contains(&price(b, *n))
        })
        .map(|(amount, n)| (typ, amount, n))
}

fn is_time_to_sacrifice(idle: &IdleGame, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> bool {
    let play = &cfg.play;
    let (runes, gain) = (num(&idle.current_runes), num(&idle.sacrifice_runes));
    gain >= FEWEST_RUNES
        && match play.idle_sacrifice_rule {
            IdleRule::Percent => gain * 100.0 >= runes * f64::from(play.idle_sacrifice_pct),
            IdleRule::Runes => gain >= play.idle_sacrifice_runes as f64,
            IdleRule::Hours => mem
                .today
                .idle_reset
                .is_none_or(|t| now - t >= Duration::hours(play.idle_sacrifice_hours.into())),
        }
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let Some(idle) = &gs.idle_game else {
        return nothing("the arena manager is still locked");
    };
    let play = &cfg.play;
    if play.idle_sacrifice && is_time_to_sacrifice(idle, cfg, mem, now) {
        return act(
            format!("Sacrifice for {} runes", idle.sacrifice_runes),
            Command::IdleSacrifice,
        );
    }
    let hour = now - Duration::hours(1);
    let recent = mem.idle_buys.iter().filter(|t| **t > hour);
    if recent.count() >= usize::from(play.idle_upgrades) {
        return nothing("enough arena manager upgrades for this hour");
    }
    let money = num(&idle.current_money);
    let (buy, none) = match play.idle_strategy {
        IdleStrategy::Payback => (
            payback(idle, money),
            "no arena manager upgrade is affordable",
        ),
        IdleStrategy::Milestones => (
            milestone(idle, money),
            "the next arena manager milestone is not affordable yet",
        ),
    };
    let Some((typ, amount, n)) = buy else {
        return nothing(none);
    };
    act(
        format!("Upgrade {typ:?} {n} times"),
        Command::IdleUpgrade { typ, amount },
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;

    #[test]
    fn buys_the_best_one_within_the_limit_and_sacrifices() {
        let (mut gs, mut cfg, now) = (state(), cfg(), Local::now());
        let mut mem = Memory::default();
        let mut idle = IdleGame::default();
        idle.current_money = 500.into();
        idle.current_runes = 10.into();
        idle.sacrifice_runes = 5.into();
        for (typ, earning) in [(IdleBuildingType::Seat, 10), (IdleBuildingType::Trap, 90)] {
            let b = &mut idle.buildings[typ];
            (b.level, b.earning) = (10, earning.into());
            (b.upgrade_cost, b.upgrade_cost_10x) = (20.into(), 400.into());
            b.upgrade_cost_25x = 5000.into();
        }
        gs.idle_game = Some(idle);
        let command = |gs: &GameState, cfg: &Config, mem: &Memory| match decide(gs, cfg, mem, now) {
            Decision::Do(a) => Some(a.command),
            _ => None,
        };
        let buy = Command::IdleUpgrade {
            typ: IdleBuildingType::Trap,
            amount: IdleUpgradeAmount::Ten,
        };
        assert_eq!(command(&gs, &cfg, &mem), Some(buy));
        mem.idle_buys = vec![now; usize::from(cfg.play.idle_upgrades)];
        assert_eq!(command(&gs, &cfg, &mem), None);
        gs.idle_game.as_mut().unwrap().sacrifice_runes = 20.into();
        assert_eq!(command(&gs, &cfg, &mem), Some(Command::IdleSacrifice));
        cfg.play.idle_sacrifice = false;
        assert_eq!(command(&gs, &cfg, &mem), None);
    }

    fn building(level: u32, earning: u32, cost: f64) -> IdleBuilding {
        let sum = |n: i32| ((cost * (GROWTH.powi(n) - 1.0) / (GROWTH - 1.0)) as u64).into();
        IdleBuilding {
            level,
            earning: earning.into(),
            upgrade_cost: (cost as u64).into(),
            upgrade_cost_10x: sum(10),
            upgrade_cost_25x: sum(25),
            upgrade_cost_100x: sum(100),
            ..IdleBuilding::default()
        }
    }

    #[test]
    fn milestones_count() {
        assert_eq!(
            [0, 24, 25, 99, 250, 999, 1000, 2500].map(next_milestone),
            [25, 25, 50, 100, 500, 1000, 2500, 5000]
        );
        let mut idle = IdleGame::default();
        // The same price and money per level, but one is just below 50.
        idle.buildings[IdleBuildingType::Seat] = building(30, 300, 100.0);
        idle.buildings[IdleBuildingType::Drinks] = building(40, 400, 100.0);
        let buy = payback(&idle, 5_000.0).unwrap();
        assert_eq!((buy.0, buy.2), (IdleBuildingType::Drinks, 25));
        // Too little money for the milestone, so the price decides.
        idle.buildings[IdleBuildingType::Seat].upgrade_cost = 50.into();
        assert_eq!(payback(&idle, 60.0).unwrap().0, IdleBuildingType::Seat);
        // Something new always comes first.
        idle.buildings[IdleBuildingType::Trap] = building(0, 0, 900.0);
        assert_eq!(payback(&idle, 5_000.0).unwrap().0, IdleBuildingType::Trap);
    }

    #[test]
    fn rushes_to_the_cheapest_milestone_without_passing_it() {
        let mut idle = IdleGame::default();
        idle.buildings[IdleBuildingType::Seat] = building(45, 450, 100.0);
        idle.buildings[IdleBuildingType::Drinks] = building(30, 9_000, 90.0);
        let buy = |idle: &IdleGame, money| milestone(idle, money).map(|b| (b.0, b.2));
        // Ten at once would go past 50.
        assert_eq!(buy(&idle, 1e6), Some((IdleBuildingType::Seat, 1)));
        // The other one is affordable, but the money is for the milestone.
        assert_eq!(buy(&idle, 95.0), None);
        idle.buildings[IdleBuildingType::Seat].level = 50;
        assert_eq!(buy(&idle, 1e6), Some((IdleBuildingType::Drinks, 10)));
        assert_eq!(milestone(&IdleGame::default(), 1e6), None);
    }

    #[test]
    fn sacrifices_by_the_chosen_rule() {
        let (mut cfg, mut mem, now) = (cfg(), Memory::default(), Local::now());
        let due = |cfg: &Config, mem: &Memory, has: u32, gain: u32| {
            let mut idle = IdleGame::default();
            idle.current_runes = has.into();
            idle.sacrifice_runes = gain.into();
            is_time_to_sacrifice(&idle, cfg, mem, now)
        };
        assert!(due(&cfg, &mem, 100, 100) && !due(&cfg, &mem, 100, 99));
        // Never for a handful of runes.
        assert!(due(&cfg, &mem, 0, 20) && !due(&cfg, &mem, 0, 19));
        cfg.play.idle_sacrifice_rule = IdleRule::Runes;
        cfg.play.idle_sacrifice_runes = 50;
        assert!(due(&cfg, &mem, 1000, 50) && !due(&cfg, &mem, 1000, 49));
        cfg.play.idle_sacrifice_rule = IdleRule::Hours;
        assert!(due(&cfg, &mem, 1000, 20));
        mem.today.idle_reset = Some(now - Duration::hours(23));
        assert!(!due(&cfg, &mem, 1000, 500));
        mem.today.idle_reset = Some(now - Duration::hours(24));
        assert!(due(&cfg, &mem, 1000, 20) && !due(&cfg, &mem, 1000, 19));
        // The switch is off for everyone at first.
        assert!(!crate::settings::Settings::default().idle_sacrifice);
    }
}
