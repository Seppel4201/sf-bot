//! Arena manager, the idle game. Its money is worth nothing elsewhere. There is
//! always something to buy, so purchases per hour are limited. Not live-tested.
use super::{act, nothing, Decision, Memory};
use crate::config::Config;
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::{Command, IdleUpgradeAmount},
    gamestate::{idle::IdleBuilding, GameState},
};

/// The numbers get far too big for integers, but only their ratio matters.
fn num(n: &impl ToString) -> f64 {
    n.to_string().parse().unwrap_or(f64::MAX)
}

/// Money per second that one more level adds, per price.
fn worth(b: &IdleBuilding) -> f64 {
    let secs = match (b.cycle_start, b.cycle_end) {
        (Some(a), Some(z)) => ((z - a).num_seconds() as f64).max(1.0),
        _ => 1.0,
    };
    num(&b.earning) / f64::from(b.level.max(1)) / secs / num(&b.upgrade_cost).max(1.0)
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let Some(idle) = &gs.idle_game else {
        return nothing("the arena manager is still locked");
    };
    let play = &cfg.play;
    let (runes, gain) = (num(&idle.current_runes), num(&idle.sacrifice_runes));
    if play.idle_sacrifice
        && gain >= 1.0
        && gain * 100.0 >= runes * f64::from(play.idle_sacrifice_pct)
    {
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
    let best = idle
        .buildings
        .iter()
        .filter(|(_, b)| num(&b.upgrade_cost) > 0.0 && num(&b.upgrade_cost) <= money)
        .max_by(|a, b| {
            // A building that was never bought earns nothing yet, take it.
            let new = |x: &IdleBuilding| x.level == 0;
            new(a.1)
                .cmp(&new(b.1))
                .then(worth(a.1).total_cmp(&worth(b.1)))
        });
    let Some((typ, b)) = best else {
        return nothing("no arena manager upgrade is affordable");
    };
    let fits = |price: f64| price > 0.0 && price <= money;
    let (amount, n) = if fits(num(&b.upgrade_cost_100x)) {
        (IdleUpgradeAmount::Hundred, 100)
    } else if fits(num(&b.upgrade_cost_25x)) {
        (IdleUpgradeAmount::TwentyFive, 25)
    } else if fits(num(&b.upgrade_cost_10x)) {
        (IdleUpgradeAmount::Ten, 10)
    } else {
        (IdleUpgradeAmount::One, 1)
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
    use sf_api::gamestate::idle::{IdleBuildingType, IdleGame};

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
        gs.idle_game.as_mut().unwrap().sacrifice_runes = 10.into();
        assert_eq!(command(&gs, &cfg, &mem), Some(Command::IdleSacrifice));
        cfg.play.idle_sacrifice = false;
        assert_eq!(command(&gs, &cfg, &mem), None);
    }
}
