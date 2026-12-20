//! Fortress: collect, build, mine gems, train defenders. Not live-tested.
//! Attacks on other fortresses are left out, their strength is not in the state.
use super::{act, after_timer, nothing, timer_done, Decision, Memory};
use crate::{config::Config, mushrooms::Spend, settings::Settings, today::ACADEMY};
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::Command,
    gamestate::{fortress::*, GameState},
};

/// The state only holds the amount of the last update, production goes on.
pub fn produced(
    last: u64,
    limit: u64,
    per_hour: u64,
    updated: Option<DateTime<Local>>,
    now: DateTime<Local>,
) -> u64 {
    let secs = updated.map_or(0, |t| (now - t).num_seconds().max(0) as u64);
    last.saturating_add(per_hour.saturating_mul(secs) / 3600)
        .min(limit)
}

/// When the storage will be full. None if nothing is produced.
pub fn full_at(
    last: u64,
    limit: u64,
    per_hour: u64,
    updated: Option<DateTime<Local>>,
) -> Option<DateTime<Local>> {
    let secs = (limit.saturating_sub(last))
        .saturating_mul(3600)
        .checked_div(per_hour)?;
    updated?.checked_add_signed(Duration::try_seconds(i64::try_from(secs).ok()? + 1)?)
}

/// Full enough to be worth a trip.
pub fn is_full(amount: u64, limit: u64, percent: u8) -> bool {
    limit > 0 && amount > 0 && amount * 100 >= limit * u64::from(percent)
}

/// The next trip to the academy: after the hours from the settings, or when it is full.
pub fn academy(
    f: &Fortress,
    play: &Settings,
    mem: &Memory,
    now: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let p = &f.resources[FortressResourceType::Experience].production;
    if play.fortress_academy_hours == 0 || p.limit == 0 || p.per_hour == 0 {
        return None;
    }
    let due = mem
        .today
        .collect_at(ACADEMY, play.fortress_academy_hours, now);
    let full = full_at(
        p.last_collectable,
        p.limit,
        p.per_hour,
        f.last_collectable_updated,
    );
    Some(full.map_or(due, |t| t.min(due)))
}

fn gather(f: &Fortress, play: &Settings, mem: &Memory, now: DateTime<Local>) -> Option<Decision> {
    f.resources.iter().find_map(|(resource, r)| {
        let p = &r.production;
        let amount = produced(
            p.last_collectable,
            p.limit,
            p.per_hour,
            f.last_collectable_updated,
            now,
        );
        // Experience needs no storage. The rest must fit or the storage must at
        // least be half empty.
        let fits = resource == FortressResourceType::Experience
            || r.current + amount <= r.limit
            || r.current * 2 <= r.limit;
        let by_clock = (resource == FortressResourceType::Experience)
            .then(|| academy(f, play, mem, now))
            .flatten();
        let due = match by_clock {
            Some(t) => amount > 0 && t <= now,
            None => is_full(amount, p.limit, play.fortress_collect_pct),
        };
        (fits && due && !mem.refused(&Command::FortressGather { resource })).then(|| {
            act(
                format!("Collect about {amount} {resource:?}"),
                Command::FortressGather { resource },
            )
        })
    })
}

/// How often the resources pay for this.
fn times(f: &Fortress, c: &FortressCost, silver: u64) -> u64 {
    let per = |have: u64, price: u64| have.checked_div(price).unwrap_or(u64::MAX);
    per(f.resources[FortressResourceType::Wood].current, c.wood)
        .min(per(
            f.resources[FortressResourceType::Stone].current,
            c.stone,
        ))
        .min(per(silver, c.silver))
}
/// Finished or locked things come with a price of zero.
fn has_price(c: &FortressCost) -> bool {
    c.wood > 0 || c.stone > 0 || c.silver > 0
}

fn wanted(f: &Fortress, play: &Settings, b: FortressBuildingType) -> bool {
    let most = play.fortress_max[b];
    most == 0 || f.buildings[b].level < most
}

/// The fortress and the silver without what the next building will cost.
fn spare(f: &Fortress, play: &Settings, silver: u64, mem: &Memory) -> (Fortress, u64) {
    let mut left = f.clone();
    if !(play.fortress_save && play.fortress_build) {
        return (left, silver);
    }
    // Which one comes next if money were no object?
    let mut rich = f.clone();
    for r in rich.resources.values_mut() {
        r.current = u64::MAX;
    }
    let storage = |r| f.resources[r].limit;
    let next = play.fortress_order.iter().copied().find(|b| {
        let c = &f.buildings[*b].upgrade_cost;
        has_price(c)
            && wanted(f, play, *b)
            && c.wood <= storage(FortressResourceType::Wood)
            && c.stone <= storage(FortressResourceType::Stone)
            && rich.can_build(*b, u64::MAX)
            && !mem.refused(&Command::FortressBuild { f_type: *b })
    });
    let Some(b) = next else {
        return (left, silver);
    };
    let c = &f.buildings[b].upgrade_cost;
    for (r, price) in [
        (FortressResourceType::Wood, c.wood),
        (FortressResourceType::Stone, c.stone),
    ] {
        let x = &mut left.resources[r].current;
        *x = x.saturating_sub(price);
    }
    (left, silver.saturating_sub(c.silver))
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let Some(f) = &gs.fortress else {
        return nothing("the fortress is still locked");
    };
    let play = &cfg.play;
    let silver = gs.character.silver.saturating_sub(play.silver_reserve);
    let mut wait: Option<(DateTime<Local>, &str)> = None;

    if let (Some(f_type), Some(end)) = (f.building_upgrade.target, f.building_upgrade.finish) {
        if timer_done(end, now) {
            return act(
                format!("Finish building {f_type:?}"),
                Command::FortressBuildFinish {
                    f_type,
                    mushrooms: 0,
                },
            );
        }
        if let Some(mushrooms) = cfg.purse.finish(Spend::Fortress, end, now) {
            let command = Command::FortressBuildFinish { f_type, mushrooms };
            if !mem.refused(&command) {
                return act(
                    format!("Finish building {f_type:?} for {mushrooms} mushrooms"),
                    command,
                );
            }
        }
        wait = Some((end, "fortress building"));
    }
    if let Some(end) = f.gem_search.finish {
        let room = gs.character.inventory.free_slot().is_some();
        let cost = cfg.purse.finish(Spend::GemMine, end, now);
        if let Some(mushrooms) = cost.filter(|_| room && !timer_done(end, now)) {
            let command = Command::FortressGemStoneSearchFinish { mushrooms };
            if !mem.refused(&command) {
                return act(
                    format!("Finish the gem search for {mushrooms} mushrooms"),
                    command,
                );
            }
        }
        if !timer_done(end, now) {
            if wait.is_none_or(|(t, _)| end < t) {
                wait = Some((end, "gem mine"));
            }
        } else if room {
            return act(
                "Collect the gem from the mine",
                Command::FortressGemStoneSearchFinish { mushrooms: 0 },
            );
        }
    }
    if play.fortress_collect {
        if let Some(d) = gather(f, play, mem, now) {
            return d;
        }
        let next = academy(f, play, mem, now).filter(|t| *t > now);
        if let Some(t) = next.filter(|t| wait.is_none_or(|(w, _)| *t < w)) {
            wait = Some((t, "academy"));
        }
    }
    // What the user wants to keep is simply not there.
    let mut left = f.clone();
    for (r, keep) in [
        (FortressResourceType::Wood, play.fortress_keep_wood),
        (FortressResourceType::Stone, play.fortress_keep_stone),
    ] {
        let x = &mut left.resources[r].current;
        *x = x.saturating_sub(keep);
    }
    let f = &left;
    if play.fortress_build {
        let next = play.fortress_order.iter().copied().find(|b| {
            has_price(&f.buildings[*b].upgrade_cost)
                && wanted(f, play, *b)
                && f.can_build(*b, silver)
                && !mem.refused(&Command::FortressBuild { f_type: *b })
        });
        if let Some(f_type) = next {
            return act(
                format!(
                    "Build {f_type:?} to level {}",
                    f.buildings[f_type].level + 1
                ),
                Command::FortressBuild { f_type },
            );
        }
    }
    let (rest, silver) = spare(f, play, silver, mem);
    let f = &rest;
    if play.fortress_gems
        && f.buildings[FortressBuildingType::GemMine].level > 0
        && f.building_upgrade.target != Some(FortressBuildingType::GemMine)
        && f.gem_search.finish.is_none()
        && has_price(&f.gem_search.cost)
        && times(f, &f.gem_search.cost, silver) > 0
    {
        return act("Search for a gem", Command::FortressGemStoneSearch);
    }
    if let Some(d) = units(f, play, silver, mem, now) {
        return d;
    }
    if play.fortress_hall
        && gs.guild.is_some()
        && has_price(&f.hall_of_knights_upgrade_price)
        && times(f, &f.hall_of_knights_upgrade_price, silver) > 0
        && !mem.refused(&Command::FortressUpgradeHallOfKnights)
    {
        return act(
            format!(
                "Upgrade the hall of knights to level {}",
                f.hall_of_knights_level + 1
            ),
            Command::FortressUpgradeHallOfKnights,
        );
    }
    match wait {
        Some((t, why)) => Decision::WaitUntil(after_timer(t), why.into()),
        None => nothing("nothing due in the fortress"),
    }
}

/// Every level of the smithy allows one more upgrade of each unit. Seen live:
/// 130 with level 16, 150 with level 20 and 125 only from level 15 on. The steps
/// below that are not known, so the server has to tell.
fn smithy_for(level: u64) -> u64 {
    match level {
        0..125 => 1,
        _ => level.saturating_sub(50).div_ceil(5),
    }
}

fn units(
    f: &Fortress,
    play: &Settings,
    silver: u64,
    mem: &Memory,
    now: DateTime<Local>,
) -> Option<Decision> {
    // Archers and mages defend, soldiers only attack.
    let mut wanted = [
        (
            FortressUnitType::Archer,
            play.fortress_units,
            play.fortress_archers,
        ),
        (
            FortressUnitType::Magician,
            play.fortress_units,
            play.fortress_magicians,
        ),
        (
            FortressUnitType::Soldier,
            play.fortress_soldiers,
            play.fortress_soldiers_max,
        ),
    ];
    wanted.sort_by_key(|w| play.fortress_unit_order.iter().position(|u| *u == w.0));
    for (unit, _, most) in wanted.into_iter().filter(|w| w.1) {
        let (u, home) = (&f.units[unit], unit.training_building());
        let busy = u.training.finish.is_some_and(|t| !timer_done(t, now))
            || f.building_upgrade.target == Some(home);
        // The limit in the state can be old, sf-api works it out on login.
        let limit = if most == 0 {
            u.limit
        } else {
            u.limit.min(most)
        };
        let free = limit.saturating_sub(u.count + u.in_training);
        let cost = &u.training.cost;
        if busy || free == 0 || f.buildings[home].level == 0 || !has_price(cost) {
            continue;
        }
        let count = times(f, cost, silver).min(u64::from(free)) as u32;
        let command = Command::FortressBuildUnit { unit, count };
        if count > 0 && !mem.refused(&command) {
            return Some(act(format!("Train {count} {unit:?}"), command));
        }
    }
    if play.fortress_unit_upgrades {
        let smithy = u64::from(f.buildings[FortressBuildingType::Smithy].level);
        // The smithy is the same for all, so no unit gets where another one was refused.
        let too_high = |level: u64| {
            f.units.iter().any(|(unit, u)| {
                u.upgrade_next_lvl <= level && mem.refused(&Command::FortressUpgradeUnit { unit })
            })
        };
        for (unit, ..) in wanted.into_iter().filter(|w| w.1) {
            let u = &f.units[unit];
            let command = Command::FortressUpgradeUnit { unit };
            if u.count > 0
                && smithy >= smithy_for(u.upgrade_next_lvl)
                && !too_high(u.upgrade_next_lvl)
                && u.upgrade_next_lvl > u64::from(u.level)
                && has_price(&u.upgrade_cost)
                && times(f, &u.upgrade_cost, silver) > 0
            {
                return Some(act(
                    format!("Upgrade {unit:?} to level {}", u.upgrade_next_lvl),
                    command,
                ));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;

    fn cost(n: u64) -> FortressCost {
        FortressCost {
            time: std::time::Duration::from_secs(600),
            wood: n,
            stone: n,
            silver: n,
        }
    }
    fn built() -> GameState {
        let mut gs = state();
        gs.character.level = 30;
        gs.character.silver = 1000;
        let mut f = Fortress::default();
        for (b, x) in &mut f.buildings {
            x.upgrade_cost = cost(50);
            x.level = u16::from(b == FortressBuildingType::Fortress) * 3;
        }
        for (_, r) in &mut f.resources {
            (r.current, r.limit) = (100, 500);
        }
        gs.fortress = Some(f);
        gs
    }
    fn step(gs: &GameState, cfg: &Config) -> Decision {
        decide(gs, cfg, &Memory::default(), Local::now())
    }
    fn command(d: Decision) -> Command {
        let Decision::Do(a) = d else { panic!("{d:?}") };
        a.command
    }

    #[test]
    fn locked_means_nothing() {
        assert!(matches!(step(&state(), &cfg()), Decision::Nothing(_)));
    }

    #[test]
    fn collects_when_full_enough_and_there_is_room() {
        let (mut gs, now) = (built(), Local::now());
        let f = gs.fortress.as_mut().unwrap();
        let wood = &mut f.resources[FortressResourceType::Wood];
        (wood.production.limit, wood.production.per_hour) = (100, 30);
        f.last_collectable_updated = Some(now - Duration::hours(1));
        assert!(gather(f, &cfg().play, &Memory::default(), now).is_none());
        f.last_collectable_updated = Some(now - Duration::hours(2));
        let want = Command::FortressGather {
            resource: FortressResourceType::Wood,
        };
        assert_eq!(
            command(gather(f, &cfg().play, &Memory::default(), now).unwrap()),
            want
        );
        f.resources[FortressResourceType::Wood].current = 480;
        assert!(gather(f, &cfg().play, &Memory::default(), now).is_none());
    }

    #[test]
    fn builds_in_the_chosen_order_and_skips_refused_ones() {
        let (gs, mut cfg) = (built(), cfg());
        let build = |f_type| Command::FortressBuild { f_type };
        use FortressBuildingType::*;
        assert_eq!(command(step(&gs, &cfg)), build(LaborersQuarters));
        let mut mem = Memory::default();
        mem.refuse(super::super::tests::refusal(build(LaborersQuarters)));
        let d = decide(&gs, &cfg, &mem, Local::now());
        assert_eq!(command(d), build(GemMine));
        cfg.play.fortress_order.reverse();
        // The smithy needs other buildings, the mages' tower a higher level.
        assert_eq!(command(step(&gs, &cfg)), build(Fortress));
        cfg.play.silver_reserve = 990;
        assert!(matches!(step(&gs, &cfg), Decision::Nothing(_)));
    }

    #[test]
    fn finishes_only_after_the_timer_and_without_mushrooms() {
        let (mut gs, cfg, now) = (built(), cfg(), Local::now());
        let up = &mut gs.fortress.as_mut().unwrap().building_upgrade;
        up.target = Some(FortressBuildingType::Quarry);
        up.finish = Some(now + Duration::minutes(5));
        assert!(matches!(step(&gs, &cfg), Decision::WaitUntil(..)));
        let up = &mut gs.fortress.as_mut().unwrap().building_upgrade;
        up.finish = Some(now - Duration::minutes(1));
        let want = Command::FortressBuildFinish {
            f_type: FortressBuildingType::Quarry,
            mushrooms: 0,
        };
        assert_eq!(command(step(&gs, &cfg)), want);
    }

    #[test]
    fn gem_mine_search_wait_collect() {
        let (mut gs, mut cfg, now) = (built(), cfg(), Local::now());
        cfg.play.fortress_build = false;
        let f = gs.fortress.as_mut().unwrap();
        f.buildings[FortressBuildingType::GemMine].level = 1;
        f.gem_search.cost = cost(10);
        assert_eq!(command(step(&gs, &cfg)), Command::FortressGemStoneSearch);
        let search = |gs: &mut GameState, t| {
            gs.fortress.as_mut().unwrap().gem_search.finish = Some(t);
        };
        search(&mut gs, now + Duration::hours(1));
        assert!(matches!(step(&gs, &cfg), Decision::WaitUntil(..)));
        search(&mut gs, now - Duration::hours(1));
        assert_eq!(
            command(step(&gs, &cfg)),
            Command::FortressGemStoneSearchFinish { mushrooms: 0 }
        );
    }

    #[test]
    fn trains_as_many_defenders_as_it_can_pay() {
        let (mut gs, mut cfg) = (built(), cfg());
        cfg.play.fortress_build = false;
        let f = gs.fortress.as_mut().unwrap();
        f.buildings[FortressBuildingType::ArcheryGuild].level = 3;
        f.units[FortressUnitType::Archer].limit = 6;
        f.units[FortressUnitType::Archer].training.cost = cost(40);
        let unit = FortressUnitType::Archer;
        assert_eq!(
            command(step(&gs, &cfg)),
            Command::FortressBuildUnit { unit, count: 2 }
        );
        cfg.play.fortress_units = false;
        assert!(matches!(step(&gs, &cfg), Decision::Nothing(_)));
    }

    #[test]
    fn levels_and_the_order_of_units_are_limits() {
        let (mut gs, mut cfg) = (built(), cfg());
        (cfg.play.silver_reserve, cfg.play.fortress_collect) = (0, false);
        cfg.play.fortress_gems = false;
        let first = cfg.play.fortress_order[0];
        let build = |f_type| Command::FortressBuild { f_type };
        assert_eq!(command(step(&gs, &cfg)), build(first));
        let f = gs.fortress.as_mut().unwrap();
        f.buildings[first].level = 2;
        cfg.play.fortress_max[first] = 2;
        assert_ne!(command(step(&gs, &cfg)), build(first));
        cfg.play.fortress_max[first] = 3;
        assert_eq!(command(step(&gs, &cfg)), build(first));

        cfg.play.fortress_build = false;
        let f = gs.fortress.as_mut().unwrap();
        for unit in [FortressUnitType::Archer, FortressUnitType::Magician] {
            f.buildings[unit.training_building()].level = 1;
            let u = &mut f.units[unit];
            (u.limit, u.count, u.in_training) = (1, 0, 0);
            u.training.cost = cost(10);
        }
        let unit = |gs: &GameState, cfg: &Config| match command(step(gs, cfg)) {
            Command::FortressBuildUnit { unit, .. } => unit,
            c => panic!("{c:?}"),
        };
        assert_eq!(unit(&gs, &cfg), FortressUnitType::Archer);
        cfg.play.fortress_unit_order.swap(0, 1);
        assert_eq!(unit(&gs, &cfg), FortressUnitType::Magician);
    }

    /// Reported by a user: "need higher building2" stopped the whole fortress.
    /// The levels are those of real characters.
    #[test]
    fn units_wait_for_the_smithy() {
        use FortressUnitType::{Archer, Magician, Soldier};
        let (mut gs, mut cfg) = (built(), cfg());
        (cfg.play.fortress_build, cfg.play.fortress_gems) = (false, false);
        (cfg.play.fortress_soldiers, cfg.play.fortress_collect) = (true, false);
        let mut upgrade = |smithy, levels: [(FortressUnitType, u16, u64); 3], mem: &Memory| {
            let f = gs.fortress.as_mut().unwrap();
            f.buildings[FortressBuildingType::Smithy].level = smithy;
            for (unit, level, next) in levels {
                let u = &mut f.units[unit];
                (u.level, u.upgrade_next_lvl, u.count, u.limit) = (level, next, 5, 5);
                u.upgrade_cost = cost(10);
            }
            match decide(&gs, &cfg, mem, Local::now()) {
                Decision::Do(a) => Some(a.command),
                _ => None,
            }
        };
        let go = |unit| Some(Command::FortressUpgradeUnit { unit });
        let none = Memory::default();
        let behind = [
            (Archer, 130, 135),
            (Magician, 130, 135),
            (Soldier, 125, 130),
        ];
        assert_eq!(upgrade(16, behind, &none), go(Soldier));
        assert_eq!(upgrade(17, behind, &none), go(Archer));
        let even = |level, next| [Archer, Magician, Soldier].map(|u| (u, level, next));
        for (smithy, level, next) in [
            (14, 115, 125),
            (16, 130, 135),
            (18, 140, 145),
            (20, 150, 155),
        ] {
            assert_eq!(upgrade(smithy, even(level, next), &none), None, "{smithy}");
        }
        assert_eq!(upgrade(0, even(1, 10), &none), None);
        // Where the rule is not known, one answer of the server is enough for all.
        assert_eq!(upgrade(5, even(60, 70), &none), go(Archer));
        let mut mem = Memory::default();
        mem.refuse(super::super::tests::refusal(go(Archer).unwrap()));
        assert_eq!(upgrade(5, even(60, 70), &mem), None);
        let lower = [(Archer, 60, 70), (Magician, 60, 70), (Soldier, 50, 60)];
        assert_eq!(upgrade(5, lower, &mem), go(Soldier));
    }

    #[test]
    fn a_refused_training_is_refused_for_every_number() {
        let unit = FortressUnitType::Archer;
        let train = |count| Command::FortressBuildUnit { unit, count };
        let mut mem = Memory::default();
        mem.refuse(super::super::tests::refusal(train(2)));
        assert!(mem.refused(&train(3)));
        let unit = FortressUnitType::Soldier;
        assert!(!mem.refused(&Command::FortressBuildUnit { unit, count: 2 }));
    }

    #[test]
    fn empties_the_academy_by_the_clock() {
        let (mut gs, mut cfg, now) = (state(), cfg(), Local::now());
        let mut f = Fortress {
            last_collectable_updated: Some(now),
            ..Fortress::default()
        };
        f.resources[FortressResourceType::Experience].production = FortressProduction {
            last_collectable: 100,
            limit: 1200,
            per_hour: 100,
            ..FortressProduction::default()
        };
        gs.fortress = Some(f);
        cfg.play.fortress_build = false;
        let mut mem = Memory::default();
        let collects = |gs: &GameState, cfg: &Config, mem: &Memory, t| {
            matches!(decide(gs, cfg, mem, t), Decision::Do(a)
                if a.command == Command::FortressGather { resource: FortressResourceType::Experience })
        };
        // Nobody knows when it was emptied, so the clock starts now.
        assert!(collects(&gs, &cfg, &mem, now));
        mem.today.collected.insert(ACADEMY.into(), now);
        let later = |h| now + Duration::hours(h);
        assert!(!collects(&gs, &cfg, &mem, later(1)));
        let Decision::WaitUntil(t, _) = decide(&gs, &cfg, &mem, later(1)) else {
            panic!("no wait");
        };
        assert!(t >= later(2) && t < later(2) + Duration::minutes(2));
        assert!(collects(&gs, &cfg, &mem, t));
        // A full one does not wait for the clock.
        cfg.play.fortress_academy_hours = 24;
        assert!(!collects(&gs, &cfg, &mem, later(10)));
        assert!(collects(&gs, &cfg, &mem, later(12)));
        // Zero goes by fill level as before, here 50%.
        cfg.play.fortress_academy_hours = 0;
        assert!(!collects(&gs, &cfg, &mem, later(4)));
        assert!(collects(&gs, &cfg, &mem, later(5)));
    }
}
