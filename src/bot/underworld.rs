//! Underworld: collect, build, upgrade units, lure heroes. Not live-tested.
use super::{
    act, after_timer,
    fortress::{is_full, produced},
    nothing, timer_done, Decision, Lure, Memory,
};
use crate::{config::Config, mushrooms::Spend};
use chrono::{DateTime, Local};
use sf_api::{
    command::Command,
    gamestate::{underworld::*, GameState},
};

/// The thirst for adventure must be nearly used up, so nothing gets lost.
const LOW_THIRST_SECS: u32 = 20 * 60;

fn payable(uw: &Underworld, c: &UnderworldCost, silver: u64) -> bool {
    (c.silver > 0 || c.souls > 0) && c.silver <= silver && c.souls <= uw.souls_current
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
        let per_hour = match resource {
            ThirstForAdventure => p.per_hour / 24,
            _ => p.per_hour,
        };
        let amount = produced(
            p.last_collectable,
            p.limit,
            per_hour,
            uw.last_collectable_update,
            now,
        );
        let room = match resource {
            Silver => true,
            Souls => {
                uw.souls_current + amount <= uw.souls_limit
                    || uw.souls_current * 2 <= uw.souls_limit
            }
            ThirstForAdventure => {
                play.underworld_thirst
                    && gs.tavern.thirst_for_adventure_sec
                        < LOW_THIRST_SECS + u32::from(play.thirst_keep) * 60
            }
        };
        if room && is_full(amount, p.limit, play.underworld_collect_pct) {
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
    match uw.upgrade_finish.filter(|_| uw.upgrade_building.is_some()) {
        Some(t) => Decision::WaitUntil(after_timer(t), "underworld building".into()),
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
}
