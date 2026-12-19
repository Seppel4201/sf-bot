//! Up to ten XP fights a day against the weakest of the three enemies.
use super::{act, after_timer, blocks_fights, nothing, timer_done, Decision, Memory};
use crate::config::Config;
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::Command,
    gamestate::GameState,
    simulate::{simulate_battle, Fighter, PlayerFighterSquad, UpgradeableFighter},
};

pub const XP_FIGHTS: u8 = 10;

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let arena = &gs.arena;
    if arena.fights_for_xp >= XP_FIGHTS {
        return nothing("all XP fights are done today");
    }
    if blocks_fights(gs) {
        return nothing("busy with a quest or the city guard");
    }
    let Some(timer) = arena.next_free_fight else {
        return nothing("no arena timer, a fight might cost a mushroom");
    };
    if !timer_done(timer, now) {
        return Decision::WaitUntil(after_timer(timer), "arena timer".into());
    }
    let fresh = mem
        .arena_checked
        .is_some_and(|t| now - t < Duration::minutes(15));
    if !fresh {
        return act("Look at the arena", Command::CheckArena);
    }
    let ids: Vec<_> = arena.enemy_ids.into_iter().filter(|id| *id != 0).collect();
    if ids.is_empty() {
        return nothing("the arena offers no enemies (probably still locked)");
    }
    for id in &ids {
        if gs.lookup.lookup_pid(*id).is_none() && !mem.viewed.contains(id) {
            return act(
                format!("Look at arena enemy {id}"),
                Command::ViewPlayer { ident: id.to_string() },
            );
        }
    }
    let me = [Fighter::from(&PlayerFighterSquad::new(gs).character)];
    let best = ids
        .iter()
        .filter_map(|id| gs.lookup.lookup_pid(*id))
        .map(|p| {
            let enemy = [Fighter::from(&UpgradeableFighter::from_other(p))];
            (simulate_battle(&me, &enemy, 1000, true).win_ratio, p)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0));
    match best {
        Some((chance, p)) if chance * 100.0 >= f64::from(cfg.play.arena_min_chance) => act(
            format!("Fight {} (level {}), {:.0}% chance", p.name, p.level, chance * 100.0),
            Command::Fight { name: p.name.clone(), use_mushroom: false },
        ),
        Some((chance, _)) => {
            nothing(format!("best arena chance is only {:.0}%", chance * 100.0))
        }
        None => nothing("no arena enemy could be looked up"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use sf_api::gamestate::tavern::CurrentAction;
    use super::*;

    #[test]
    fn waits_checks_then_looks_at_enemies() {
        let now = Local::now();
        let mut gs = state();
        let mut mem = Memory::default();
        assert_eq!(
            decide(&gs, &cfg(), &mem, now),
            act("Look at the arena", Command::CheckArena)
        );
        mem.arena_checked = Some(now);
        assert!(matches!(decide(&gs, &cfg(), &mem, now), Decision::Nothing(_)));
        gs.arena.enemy_ids = [7, 8, 9];
        assert_eq!(
            decide(&gs, &cfg(), &mem, now),
            act("Look at arena enemy 7", Command::ViewPlayer { ident: "7".into() })
        );
        gs.tavern.current_action =
            CurrentAction::Quest { quest_idx: 0, busy_until: now };
        assert!(matches!(decide(&gs, &cfg(), &mem, now), Decision::Nothing(_)));
        gs.tavern.current_action = CurrentAction::Expedition;
        assert!(matches!(decide(&gs, &cfg(), &mem, now), Decision::Do(_)));
        // Never fight before the timer, that would cost a mushroom.
        gs.arena.next_free_fight = Some(now + Duration::seconds(5));
        assert!(matches!(decide(&gs, &cfg(), &mem, now), Decision::WaitUntil(..)));
        gs.arena.fights_for_xp = 10;
        assert!(matches!(decide(&gs, &cfg(), &mem, now), Decision::Nothing(_)));
    }
}
