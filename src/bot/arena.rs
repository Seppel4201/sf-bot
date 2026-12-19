//! Up to ten XP fights a day against the weakest of the three enemies.
use super::{act, after_timer, blocks_fights, nothing, timer_done, Decision, Memory};
use crate::{
    config::Config,
    mushrooms::Spend,
    settings::{ArenaTarget, Settings},
    today,
};
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::Command,
    gamestate::{
        items::{Equipment, Item},
        unlockables::ScrapBook,
        GameState,
    },
    simulate::{simulate_battle, Fighter, PlayerFighterSquad, UpgradeableFighter},
};

/// The scrapbook is not available before this level.
const SCRAPBOOK_LEVEL: u16 = 10;

/// How many worn items of this player are missing in our scrapbook.
fn missing_items(book: &ScrapBook, worn: &Equipment) -> usize {
    worn.0
        .values()
        .flatten()
        .filter_map(Item::equipment_ident)
        .filter(|i| !book.items.contains(i))
        .count()
}

/// Picks the enemy from (chance, missing items, honor). The safest one, unless
/// another good one fills the scrapbook or brings more honor.
fn choose(list: &[(f64, usize, u32)], play: &Settings) -> Option<usize> {
    let limit = f64::from(play.scrapbook_min_chance) / 100.0;
    let missing = |i: usize| {
        if play.scrapbook && list[i].0 >= limit {
            list[i].1
        } else {
            0
        }
    };
    let honor = |i: usize| {
        let good = list[i].0 * 100.0 >= f64::from(play.arena_min_chance);
        match play.arena_target {
            ArenaTarget::Honor if good => list[i].2,
            _ => 0,
        }
    };
    (0..list.len()).max_by(|a, b| {
        missing(*a)
            .cmp(&missing(*b))
            .then(honor(*a).cmp(&honor(*b)))
            .then(list[*a].0.total_cmp(&list[*b].0))
    })
}

fn same_guild(gs: &GameState, theirs: Option<&str>) -> bool {
    let ours = gs.guild.as_ref().map(|g| g.name.as_str());
    theirs.is_some() && theirs == ours
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let arena = &gs.arena;
    // The game counts only up to ten.
    let done = mem
        .today
        .times(today::ARENA)
        .max(arena.fights_for_xp.into());
    if done >= cfg.play.arena_fights.into() {
        return nothing("all fights for today are done");
    }
    if blocks_fights(gs) {
        return nothing("busy with a quest or the city guard");
    }
    let Some(timer) = arena.next_free_fight else {
        return nothing("no arena timer, a fight might cost a mushroom");
    };
    let pay = !timer_done(timer, now) && cfg.purse.skip(Spend::Arena, timer, now);
    if !timer_done(timer, now) && !pay {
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
                Command::ViewPlayer {
                    ident: id.to_string(),
                },
            );
        }
    }
    if cfg.play.scrapbook
        && gs.character.level >= SCRAPBOOK_LEVEL
        && gs.character.scrapbook.is_none()
        && !mem.scrapbook_asked
    {
        return act("Load the scrapbook", Command::ViewScrapbook);
    }
    let me = [Fighter::from(&PlayerFighterSquad::new(gs).character)];
    let enemies: Vec<_> = ids
        .iter()
        .filter_map(|id| gs.lookup.lookup_pid(*id))
        .filter(|p| !(cfg.play.arena_spare_guild && same_guild(gs, p.guild.as_deref())))
        .map(|p| {
            let enemy = [Fighter::from(&UpgradeableFighter::from_other(p))];
            (simulate_battle(&me, &enemy, 1000, true).win_ratio, p)
        })
        .collect();
    let rated: Vec<_> = enemies
        .iter()
        .map(|(chance, p)| {
            let book = gs.character.scrapbook.as_ref();
            (
                *chance,
                book.map_or(0, |b| missing_items(b, &p.equipment)),
                p.honor,
            )
        })
        .collect();
    let best = choose(&rated, &cfg.play).map(|i| (rated[i].0, rated[i].1, enemies[i].1));
    match best {
        Some((chance, new, p)) if chance * 100.0 >= f64::from(cfg.play.arena_min_chance) => act(
            format!(
                "Fight {} (level {}), {:.0}% chance, {new} new scrapbook items",
                p.name,
                p.level,
                chance * 100.0
            ),
            Command::Fight {
                name: p.name.clone(),
                use_mushroom: pay,
            },
        ),
        Some((chance, ..)) => nothing(format!("best arena chance is only {:.0}%", chance * 100.0)),
        None => nothing("no arena enemy is wanted or could be looked up"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;
    use sf_api::gamestate::tavern::CurrentAction;

    #[test]
    fn the_scrapbook_decides_only_between_good_chances() {
        let mut play = Settings::all_on();
        let list = [(0.99, 1, 10), (0.80, 4, 30), (0.60, 9, 20)];
        assert_eq!(choose(&list, &play), Some(1));
        play.scrapbook = false;
        assert_eq!(choose(&list, &play), Some(0));
        play.arena_target = ArenaTarget::Honor;
        assert_eq!(choose(&list, &play), Some(1));
        play.arena_min_chance = 90;
        assert_eq!(choose(&list, &play), Some(0));
        play.scrapbook = true;
        assert_eq!(choose(&[(0.4, 9, 0), (0.5, 0, 0)], &play), Some(1));
        assert_eq!(choose(&[], &play), None);

        let worn = &state().character.equipment;
        let mut book = ScrapBook {
            items: Default::default(),
            monster: Default::default(),
        };
        let all = missing_items(&book, worn);
        assert!(all > 0);
        book.items
            .extend(worn.0.values().flatten().filter_map(Item::equipment_ident));
        assert_eq!(missing_items(&book, worn), 0);
    }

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
        assert!(matches!(
            decide(&gs, &cfg(), &mem, now),
            Decision::Nothing(_)
        ));
        gs.arena.enemy_ids = [7, 8, 9];
        assert_eq!(
            decide(&gs, &cfg(), &mem, now),
            act(
                "Look at arena enemy 7",
                Command::ViewPlayer { ident: "7".into() }
            )
        );
        gs.tavern.current_action = CurrentAction::Quest {
            quest_idx: 0,
            busy_until: now,
        };
        assert!(matches!(
            decide(&gs, &cfg(), &mem, now),
            Decision::Nothing(_)
        ));
        gs.tavern.current_action = CurrentAction::Expedition;
        assert!(matches!(decide(&gs, &cfg(), &mem, now), Decision::Do(_)));
        // Never fight before the timer, that would cost a mushroom.
        gs.arena.next_free_fight = Some(now + Duration::seconds(5));
        assert!(matches!(
            decide(&gs, &cfg(), &mem, now),
            Decision::WaitUntil(..)
        ));
        gs.arena.fights_for_xp = 10;
        assert!(matches!(
            decide(&gs, &cfg(), &mem, now),
            Decision::Nothing(_)
        ));
    }
}
