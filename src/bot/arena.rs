//! Up to ten XP fights a day against the weakest of the three enemies.
use super::scrapbook::{self, Wanted};
use super::{act, after_timer, blocks_fights, nothing, tasks, timer_done, Decision, Memory};
use crate::{
    config::Config,
    mushrooms::Spend,
    settings::{ArenaTarget, Settings},
    today,
};
use chrono::{DateTime, Duration, Local, Timelike};
use sf_api::{
    command::Command,
    gamestate::{items::EquipmentSlot, social::OtherPlayer, GameState},
    simulate::{simulate_battle, Fighter, PlayerFighterSquad, UpgradeableFighter},
};

/// Looks at no more than this many players for one fight.
const LOOKS: usize = 8;

fn chance(gs: &GameState, p: &OtherPlayer) -> f64 {
    chance_without(gs, p, &[])
}

/// The chance to win with nothing in these slots.
pub fn chance_without(gs: &GameState, p: &OtherPlayer, bare: &[EquipmentSlot]) -> f64 {
    let mut me = PlayerFighterSquad::new(gs).character;
    for slot in bare {
        me.equipment.0[*slot] = None;
    }
    let me = [Fighter::from(&me)];
    let enemy = [Fighter::from(&UpgradeableFighter::from_other(p))];
    simulate_battle(&me, &enemy, 1000, true).win_ratio
}

pub fn look_at(name: &str) -> Decision {
    act(
        format!("Look at {name}"),
        Command::ViewPlayer { ident: name.into() },
    )
}

/// The next step towards a fight for the scrapbook, if there is anyone for it.
fn hunt(gs: &GameState, cfg: &Config, mem: &Memory, pay: bool) -> Option<Decision> {
    let play = &cfg.play;
    let wanted = Wanted::new(gs.character.scrapbook.as_ref()?, &play.scrapbook_parts);
    for t in mem
        .players
        .as_ref()?
        .targets(gs, play, &mem.not_again, false)
    {
        let Some(p) = gs.lookup.lookup_name(&t.name) else {
            // The list may be days old, so look again before the fight.
            // Who turns out to be too strong goes to `not_again`, see `is_worth`.
            return (mem.hunted.len() < LOOKS).then(|| look_at(&t.name));
        };
        let (chance, new) = (chance(gs, p), wanted.worn_by(p));
        if is_good(chance, new, play) {
            return Some(fight(p, chance, new, pay));
        }
    }
    None
}

fn is_good(chance: f64, new: usize, play: &Settings) -> bool {
    new > 0 && chance * 100.0 >= f64::from(play.scrapbook_min_chance)
}

/// After a fresh look: is this player still worth a fight for the scrapbook?
pub fn is_worth(gs: &GameState, play: &Settings, name: &str) -> bool {
    let (Some(p), Some(book)) = (gs.lookup.lookup_name(name), &gs.character.scrapbook) else {
        return false;
    };
    let new = Wanted::new(book, &play.scrapbook_parts).worn_by(p);
    is_good(chance(gs, p), new, play)
}

fn fight(p: &OtherPlayer, chance: f64, new: usize, pay: bool) -> Decision {
    act(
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
    )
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
    let play = &cfg.play;
    let collects = play.scrapbook && gs.character.level >= scrapbook::LEVEL;
    let by_hand = mem.target.as_deref();
    // Fights against players from the Hall of Fame do not count for that task.
    let for_task = tasks::needs_arena(gs, play, now);
    let extra = if for_task { play.tasks_fights } else { 0 };
    let normal = done < u32::from(play.arena_fights) + u32::from(extra);
    // The first ten fights give XP, whoever the enemy is.
    let may_hunt = collects
        && play.scrapbook_hunt
        && by_hand.is_none()
        && done < play.scrapbook_fights.into()
        && (done >= 10 || play.scrapbook_xp_fights);
    let load = act("Load the scrapbook", Command::ViewScrapbook);
    let book_missing = gs.character.scrapbook.is_none() && !mem.scrapbook_asked;
    if !normal && by_hand.is_none() {
        if !may_hunt {
            return nothing("all fights for today are done");
        }
        if !book_missing && hunt(gs, cfg, mem, false).is_none() {
            return Decision::Rest("nobody to beat has missing scrapbook items".into());
        }
    }
    if by_hand.is_none() && !play.may_fight(now.hour()) {
        return nothing("no arena fights at this hour");
    }
    if blocks_fights(gs) {
        return nothing("busy with a quest or the city guard");
    }
    let Some(timer) = arena.next_free_fight else {
        return nothing("no arena timer, a fight might cost a mushroom");
    };
    let pay =
        by_hand.is_none() && !timer_done(timer, now) && cfg.purse.skip(Spend::Arena, timer, now);
    if !timer_done(timer, now) && !pay {
        return Decision::WaitUntil(after_timer(timer), "arena timer".into());
    }
    if collects && (book_missing || mem.scrapbook_old) {
        return load;
    }
    if let Some(name) = by_hand {
        return match gs.lookup.lookup_name(name) {
            Some(p) => {
                let book = gs.character.scrapbook.as_ref();
                let new = book.map_or(0, |b| Wanted::new(b, &[]).worn_by(p));
                fight(p, chance(gs, p), new, false)
            }
            None if !mem.hunted.contains(name) => look_at(name),
            None => nothing("this player could not be looked up"),
        };
    }
    if may_hunt {
        let first = !(normal && for_task);
        if let Some(next) = first.then(|| hunt(gs, cfg, mem, pay)).flatten() {
            return next;
        }
        if !normal {
            return Decision::Rest("nobody to beat has missing scrapbook items".into());
        }
    }
    let fresh = mem
        .arena_checked
        .is_some_and(|t| now - t < Duration::minutes(15));
    if !fresh {
        return act("Look at the arena", Command::CheckArena);
    }
    let ids: Vec<_> = arena.enemy_ids.into_iter().filter(|id| *id != 0).collect();
    // If the arena is no help for the task, the scrapbook gets its turn after all.
    let later = || {
        let hunts = may_hunt && for_task;
        hunts.then(|| hunt(gs, cfg, mem, pay)).flatten()
    };
    if ids.is_empty() {
        return later()
            .unwrap_or_else(|| nothing("the arena offers no enemies (probably still locked)"));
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
    let wanted = gs.character.scrapbook.as_ref();
    let wanted = wanted.map(|b| Wanted::new(b, &play.scrapbook_parts));
    let enemies: Vec<_> = ids
        .iter()
        .filter_map(|id| gs.lookup.lookup_pid(*id))
        .filter(|p| !(play.arena_spare_guild && same_guild(gs, p.guild.as_deref())))
        .filter(|p| !play.spares(&p.name, p.guild.as_deref()))
        .map(|p| (chance(gs, p), p))
        .collect();
    let rated: Vec<_> = enemies
        .iter()
        .map(|(chance, p)| {
            let new = wanted.as_ref().map_or(0, |w| w.worn_by(p));
            (*chance, new, p.honor)
        })
        .collect();
    let best = choose(&rated, play).map(|i| (rated[i].0, rated[i].1, enemies[i].1));
    let good = |(chance, ..): &(f64, usize, &OtherPlayer)| {
        chance * 100.0 >= f64::from(play.arena_min_chance)
    };
    if !best.as_ref().is_some_and(good) {
        if let Some(next) = later() {
            return next;
        }
    }
    match best {
        Some((chance, new, p)) if chance * 100.0 >= f64::from(play.arena_min_chance) => {
            fight(p, chance, new, pay)
        }
        Some((chance, ..)) => {
            Decision::Rest(format!("best arena chance is only {:.0}%", chance * 100.0))
        }
        None => Decision::Rest("no arena enemy is wanted or could be looked up".into()),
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
    }

    #[test]
    fn hunts_players_with_missing_items() {
        use super::super::scrapbook::Cache;
        use sf_api::gamestate::unlockables::ScrapBook;
        let now = Local::now();
        let mut gs = state();
        gs.character.level = 20;
        gs.arena.next_free_fight = Some(now - Duration::minutes(1));
        let mut cfg = cfg();
        cfg.play.arena_fights = 10;
        let mut weak = OtherPlayer {
            player_id: 77,
            name: "weak".into(),
            level: 1,
            class: gs.character.class,
            ..OtherPlayer::default()
        };
        weak.equipment = gs.character.equipment.clone();
        for i in weak.equipment.0.values_mut().flatten() {
            i.attributes = Default::default();
        }
        let look = look_at("weak");
        let Decision::Do(a) = &look else { panic!() };
        // What the server would answer.
        let mut seen = gs.clone();
        let mut raw = serde_json::to_value(&seen.lookup).unwrap();
        raw["players"]["77"] = serde_json::to_value(&weak).unwrap();
        raw["name_to_id"]["weak"] = 77.into();
        seen.lookup = serde_json::from_value(raw).unwrap();
        let mut cache = Cache::default();
        assert!(cache.learn(&a.command, &seen, now));
        let mut mem = Memory {
            players: Some(cache),
            ..Memory::default()
        };
        // The book comes first, then a fresh look, then the fight.
        let load = act("Load the scrapbook", Command::ViewScrapbook);
        assert_eq!(decide(&gs, &cfg, &mem, now), load);
        let book = ScrapBook {
            items: Default::default(),
            monster: Default::default(),
        };
        gs.character.scrapbook = Some(book.clone());
        assert_eq!(decide(&gs, &cfg, &mem, now), look);
        seen.character.scrapbook = Some(book);
        seen.character.level = 20;
        let fights = |gs: &GameState, cfg: &Config, mem: &Memory| {
            matches!(decide(gs, cfg, mem, now),
                Decision::Do(a) if a.command == Command::Fight { name: "weak".into(), use_mushroom: false })
        };
        assert!(fights(&seen, &cfg, &mem));
        // Also after the fights with XP, but not without end.
        seen.arena.fights_for_xp = 10;
        assert!(fights(&seen, &cfg, &mem));
        mem.today.done.insert(today::ARENA.into(), 30);
        assert!(!fights(&seen, &cfg, &mem));
        mem.today.done.clear();
        seen.arena.fights_for_xp = 3;
        cfg.play.scrapbook_xp_fights = false;
        assert!(!fights(&seen, &cfg, &mem));
        // Chosen by hand it does not matter.
        mem.target = Some("weak".into());
        assert!(fights(&seen, &cfg, &mem));
        seen.arena.next_free_fight = Some(now + Duration::minutes(5));
        assert!(matches!(
            decide(&seen, &cfg, &mem, now),
            Decision::WaitUntil(..)
        ));
        seen.arena.next_free_fight = Some(now - Duration::minutes(1));
        mem.target = None;
        cfg.play.scrapbook_xp_fights = true;
        // Friends and the wrong hour.
        assert!(fights(&seen, &cfg, &mem));
        cfg.play.arena_spare = vec!["Weak".into()];
        assert!(!fights(&seen, &cfg, &mem));
        cfg.play.arena_spare.clear();
        let hour = now.hour() as u8;
        (cfg.play.arena_from, cfg.play.arena_to) = ((hour + 1) % 24, hour);
        assert!(!fights(&seen, &cfg, &mem));
        (cfg.play.arena_from, cfg.play.arena_to) = (0, 0);
        mem.not_again.insert("weak".into());
        assert!(!fights(&seen, &cfg, &mem));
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
