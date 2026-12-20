//! Underworld: collect, build, upgrade units, lure heroes. Not live-tested.
use super::{
    act, after_timer,
    fortress::{full_at, is_full, produced},
    nothing, timer_done, Decision, Lure, Memory,
};
use crate::{config::Config, mushrooms::Spend, settings::Settings, today::TIME_MACHINE};
use chrono::{DateTime, Local};
use sf_api::{
    command::Command,
    gamestate::{underworld::*, GameState},
};

/// Without a clock the thirst for adventure must be nearly used up.
const LOW_THIRST_SECS: u32 = 20 * 60;

fn payable(uw: &Underworld, c: &UnderworldCost, silver: u64) -> bool {
    (c.silver > 0 || c.souls > 0) && c.silver <= silver && c.souls <= uw.souls_current
}

/// The next trip to the time machine: after the hours from the settings, or when it is full.
pub fn time_machine(
    uw: &Underworld,
    play: &Settings,
    mem: &Memory,
    now: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let p = &uw.production[UnderworldResourceType::ThirstForAdventure];
    let hours = play.underworld_thirst_hours;
    if !play.underworld_thirst || hours == 0 || p.limit == 0 || p.per_hour == 0 {
        return None;
    }
    let due = mem.today.collect_at(TIME_MACHINE, hours, now);
    // Counted per day, so a day is an hour here.
    let full = full_at(
        p.last_collectable * 24,
        p.limit * 24,
        p.per_hour,
        uw.last_collectable_update,
    );
    Some(full.map_or(due, |t| t.min(due)))
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let Some(uw) = &gs.underworld else {
        return nothing("the underworld is still locked");
    };
    let play = &cfg.play;
    let silver = gs.character.silver.saturating_sub(play.silver_reserve);

    if let (Some(building), Some(end)) = (uw.upgrade_building, uw.upgrade_finish) {
        if timer_done(end, now) {
            return act(
                format!("Finish building {building:?}"),
                Command::UnderworldUpgradeFinish {
                    building,
                    mushrooms: 0,
                },
            );
        }
        if let Some(mushrooms) = cfg.purse.finish(Spend::Underworld, end, now) {
            let command = Command::UnderworldUpgradeFinish {
                building,
                mushrooms,
            };
            if !mem.refused(&command) {
                return act(
                    format!("Finish building {building:?} for {mushrooms} mushrooms"),
                    command,
                );
            }
        }
    }
    use UnderworldResourceType::*;
    for resource in [Souls, Silver, ThirstForAdventure] {
        let p = &uw.production[resource];
        // Thirst is counted per day.
        let parts = if resource == ThirstForAdventure {
            24
        } else {
            1
        };
        let amount = produced(
            p.last_collectable.saturating_mul(parts),
            p.limit.saturating_mul(parts),
            p.per_hour,
            uw.last_collectable_update,
            now,
        ) / parts;
        let by_clock = (resource == ThirstForAdventure)
            .then(|| time_machine(uw, play, mem, now))
            .flatten();
        let room = match resource {
            Silver => true,
            Souls => {
                uw.souls_current + amount <= uw.souls_limit
                    || uw.souls_current * 2 <= uw.souls_limit
            }
            ThirstForAdventure => {
                by_clock.is_some()
                    || play.underworld_thirst
                        && gs.tavern.thirst_for_adventure_sec
                            < LOW_THIRST_SECS + u32::from(play.thirst_keep) * 60
            }
        };
        let due = match by_clock {
            Some(t) => amount > 0 && t <= now,
            None => is_full(amount, p.limit, play.underworld_collect_pct),
        };
        if room && due && !mem.refused(&Command::UnderworldCollect { resource }) {
            return act(
                format!("Collect about {amount} {resource:?}"),
                Command::UnderworldCollect { resource },
            );
        }
    }
    // What the user wants to keep is simply not there.
    let mut left = uw.clone();
    left.souls_current = left
        .souls_current
        .saturating_sub(play.underworld_keep_souls);
    let uw = &left;
    let heart = uw.buildings[UnderworldBuildingType::HeartOfDarkness].level;
    let below_limit = |b: UnderworldBuildingType| {
        let most = play.underworld_max[b];
        most == 0 || u32::from(uw.buildings[b].level) < u32::from(most)
    };
    if play.underworld_build && uw.upgrade_building.is_none() {
        let start = |building| Command::UnderworldUpgradeStart {
            building,
            mushrooms: 0,
        };
        let next = play.underworld_order.iter().copied().find(|b| {
            let x = &uw.buildings[*b];
            (*b == UnderworldBuildingType::HeartOfDarkness || x.level < heart)
                && below_limit(*b)
                && payable(uw, &x.upgrade_cost, silver)
                && !mem.refused(&start(*b))
        });
        if let Some(b) = next {
            return act(
                format!("Build {b:?} to level {}", uw.buildings[b].level + 1),
                start(b),
            );
        }
    }
    // Buildings get the souls first.
    if play.underworld_units && (uw.upgrade_building.is_some() || !play.underworld_build) {
        // The next building of the list comes first.
        let next = play.underworld_order.iter().copied().find(|b| {
            let x = &uw.buildings[*b];
            let c = &x.upgrade_cost;
            (*b == UnderworldBuildingType::HeartOfDarkness || x.level < heart)
                && below_limit(*b)
                && (c.silver > 0 || c.souls > 0)
                && c.souls <= uw.souls_limit
        });
        let mut rest = uw.clone();
        let mut silver = silver;
        if let (true, true, Some(b)) = (play.underworld_save, play.underworld_build, next) {
            let c = &uw.buildings[b].upgrade_cost;
            rest.souls_current = rest.souls_current.saturating_sub(c.souls);
            silver = silver.saturating_sub(c.silver);
        }
        for unit in play.underworld_unit_order.iter().copied() {
            let u = &uw.units[unit];
            let command = Command::UnderworldUnitUpgrade { unit };
            if u.count > 0
                && u.upgrade_next_lvl > u.level
                && payable(&rest, &u.upgrade_cost, silver)
                && !mem.refused(&command)
            {
                return act(
                    format!("Upgrade {unit:?} to level {}", u.upgrade_next_lvl),
                    command,
                );
            }
        }
    }
    if play.underworld_lure && uw.lured_today < u16::from(play.underworld_lures) {
        if let Some(d) = lure(gs, uw, mem, play.underworld_lure_below) {
            return d;
        }
    }
    let building = uw.upgrade_finish.filter(|_| uw.upgrade_building.is_some());
    let machine = time_machine(uw, play, mem, now).filter(|t| *t > now);
    let next = [
        building.map(|t| (t, "underworld building")),
        machine.map(|t| (t, "time machine")),
    ];
    match next.into_iter().flatten().min() {
        Some((t, why)) => Decision::WaitUntil(after_timer(t), why.into()),
        None => nothing("nothing due in the underworld"),
    }
}

/// The game suggests a rank, the hall of fame gives the name, and only the
/// profile has the id to lure.
fn lure(gs: &GameState, uw: &Underworld, mem: &Memory, below: u16) -> Option<Decision> {
    let strongest = uw.units.values().filter(|u| u.count > 0).map(|u| u.level);
    let strongest = u32::from(strongest.max()?);
    match (mem.lure, uw.lure_suggestion) {
        (Lure::Start, _) => Some(act("Ask for a hero to lure", Command::UpdateLureSuggestion)),
        (Lure::Asked, Some(suggestion)) => Some(act(
            "Look up the suggested hero",
            Command::ViewLureSuggestion { suggestion },
        )),
        (Lure::Found, _) => {
            // More than one name would mean guessing.
            let [hero] = gs.hall_of_fames.players.as_slice() else {
                return None;
            };
            // A lost fight lowers the soul level.
            if hero.level + u32::from(below) > strongest {
                return None;
            }
            match gs.lookup.lookup_name(&hero.name) {
                Some(p) => Some(act(
                    format!("Lure {} (level {})", hero.name, hero.level),
                    Command::UnderworldAttack {
                        player_id: p.player_id,
                    },
                )),
                None => {
                    let view = Command::ViewPlayer {
                        ident: hero.name.clone(),
                    };
                    (!mem.refused(&view)).then(|| act(format!("Look at {}", hero.name), view))
                }
            }
        }
        (Lure::Asked, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;
    use chrono::Duration;

    fn built() -> GameState {
        let mut gs = state();
        gs.character.silver = 1000;
        let mut uw = Underworld {
            souls_current: 100,
            souls_limit: 1000,
            ..Underworld::default()
        };
        uw.buildings[UnderworldBuildingType::HeartOfDarkness].level = 2;
        for b in uw.buildings.values_mut() {
            b.upgrade_cost = UnderworldCost {
                time: std::time::Duration::from_secs(60),
                silver: 100,
                souls: 50,
            };
        }
        gs.underworld = Some(uw);
        gs
    }
    fn command(d: Decision) -> Command {
        let Decision::Do(a) = d else { panic!("{d:?}") };
        a.command
    }

    #[test]
    fn builds_up_to_the_heart_and_waits() {
        let (mut gs, mem, now) = (built(), Memory::default(), Local::now());
        let mut cfg = cfg();
        let start = |building| Command::UnderworldUpgradeStart {
            building,
            mushrooms: 0,
        };
        use UnderworldBuildingType::*;
        assert_eq!(
            command(decide(&gs, &cfg, &mem, now)),
            start(HeartOfDarkness)
        );
        cfg.play.underworld_order.rotate_left(1);
        assert_eq!(command(decide(&gs, &cfg, &mem, now)), start(SoulExtractor));
        let uw = gs.underworld.as_mut().unwrap();
        uw.upgrade_building = Some(SoulExtractor);
        uw.upgrade_finish = Some(now + Duration::hours(1));
        assert!(matches!(
            decide(&gs, &cfg, &mem, now),
            Decision::WaitUntil(..)
        ));
        gs.underworld.as_mut().unwrap().upgrade_finish = Some(now - Duration::hours(1));
        assert_eq!(
            command(decide(&gs, &cfg, &mem, now)),
            Command::UnderworldUpgradeFinish {
                building: SoulExtractor,
                mushrooms: 0
            }
        );
    }

    #[test]
    fn thirst_is_collected_only_when_it_is_needed() {
        let (mut gs, mem, now) = (built(), Memory::default(), Local::now());
        let mut cfg = cfg();
        cfg.play.underworld_build = false;
        let p = &mut gs.underworld.as_mut().unwrap().production
            [UnderworldResourceType::ThirstForAdventure];
        (p.last_collectable, p.limit) = (100, 100);
        gs.tavern.thirst_for_adventure_sec = 6000;
        assert!(matches!(decide(&gs, &cfg, &mem, now), Decision::Nothing(_)));
        gs.tavern.thirst_for_adventure_sec = 0;
        assert_eq!(
            command(decide(&gs, &cfg, &mem, now)),
            Command::UnderworldCollect {
                resource: UnderworldResourceType::ThirstForAdventure
            }
        );
    }

    #[test]
    fn luring_asks_first_and_stops_after_five() {
        let (mut gs, mut mem, now) = (built(), Memory::default(), Local::now());
        let mut cfg = cfg();
        cfg.play.underworld_build = false;
        cfg.play.underworld_units = false;
        let idle = |d| matches!(d, Decision::Nothing(_));
        assert!(idle(decide(&gs, &cfg, &mem, now)), "no units yet");
        let uw = gs.underworld.as_mut().unwrap();
        uw.units[UnderworldUnitType::Keeper].count = 1;
        uw.units[UnderworldUnitType::Keeper].level = 100;
        assert_eq!(
            command(decide(&gs, &cfg, &mem, now)),
            Command::UpdateLureSuggestion
        );
        // Without exactly one name there is no guessing.
        mem.lure = Lure::Found;
        assert!(idle(decide(&gs, &cfg, &mem, now)));
        mem.lure = Lure::Start;
        gs.underworld.as_mut().unwrap().lured_today = 5;
        assert!(idle(decide(&gs, &cfg, &mem, now)));
    }

    #[test]
    fn a_building_stops_at_its_level() {
        let (gs, mut cfg) = (built(), cfg());
        (cfg.play.silver_reserve, cfg.play.silver_reserve_pct) = (0, 0);
        let first = cfg.play.underworld_order[0];
        let step = |cfg: &Config| command(decide(&gs, cfg, &Memory::default(), Local::now()));
        let is_first = |c: Command| matches!(c, Command::UnderworldUpgradeStart { building, .. } if building == first);
        assert!(is_first(step(&cfg)));
        cfg.play.underworld_max[first] = 2;
        assert!(!is_first(step(&cfg)));
    }

    #[test]
    fn empties_the_time_machine_by_the_clock() {
        let (mut gs, mut cfg, now) = (state(), cfg(), Local::now());
        let mut uw = Underworld {
            last_collectable_update: Some(now),
            ..Underworld::default()
        };
        uw.production[UnderworldResourceType::ThirstForAdventure] = UnderworldProduction {
            last_collectable: 0,
            limit: 2000,
            per_hour: 80,
        };
        gs.underworld = Some(uw);
        gs.tavern.thirst_for_adventure_sec = 6000;
        cfg.play.underworld_build = false;
        cfg.play.underworld_units = false;
        cfg.play.underworld_lure = false;
        let mut mem = Memory::default();
        let collects = |gs: &GameState, cfg: &Config, mem: &Memory, t| {
            matches!(decide(gs, cfg, mem, t), Decision::Do(a)
                if a.command == Command::UnderworldCollect { resource: UnderworldResourceType::ThirstForAdventure })
        };
        let later = |h| now + Duration::hours(h);
        // Just emptied by hand: there is nothing to get.
        assert!(!collects(&gs, &cfg, &mem, now));
        mem.today.collected.insert(TIME_MACHINE.into(), now);
        assert!(!collects(&gs, &cfg, &mem, later(1)));
        let Decision::WaitUntil(t, _) = decide(&gs, &cfg, &mem, later(1)) else {
            panic!("no wait");
        };
        assert!(t >= later(2) && collects(&gs, &cfg, &mem, t));
        // Full comes first.
        cfg.play.underworld_thirst_hours = 24;
        gs.underworld.as_mut().unwrap().production[UnderworldResourceType::ThirstForAdventure]
            .last_collectable = 2000;
        assert!(collects(&gs, &cfg, &mem, later(1)));
        // Zero waits until the thirst in the tavern is nearly used up.
        cfg.play.underworld_thirst_hours = 0;
        assert!(!collects(&gs, &cfg, &mem, later(1)));
        gs.tavern.thirst_for_adventure_sec = 60;
        assert!(collects(&gs, &cfg, &mem, later(1)));
        cfg.play.underworld_thirst = false;
        cfg.play.underworld_thirst_hours = 2;
        assert!(!collects(&gs, &cfg, &mem, later(9)));
    }
}
