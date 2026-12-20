//! Normal dungeons and the player portal.
use super::{act, after_timer, blocks_fights, nothing, timer_done, Decision, Memory};
use crate::{
    config::Config,
    mushrooms::Spend,
    settings::{DungeonKind, Settings, Turn},
};
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::Command,
    gamestate::{
        dungeons::{Dungeon, DungeonProgress, LightDungeon},
        GameState,
    },
    simulate::{simulate_battle, Fighter, PlayerFighterSquad},
};
use std::cmp::Reverse;

/// Like in the guild portal. After the last one the state still says that a
/// fight is free, but the server answers "dungeon level too high".
const PORTAL_ENEMIES: u16 = 50;

fn kind(d: Dungeon) -> DungeonKind {
    match d {
        Dungeon::Light(LightDungeon::Tower) => DungeonKind::Tower,
        Dungeon::Light(_) => DungeonKind::Light,
        Dungeon::Shadow(_) => DungeonKind::Shadow,
    }
}

fn open_dungeons(gs: &GameState, play: &Settings) -> Vec<Dungeon> {
    let is_open = |p: &DungeonProgress| matches!(p, DungeonProgress::Open { .. });
    let paused = is_paused(gs.character.level, play);
    let wanted = |d: &Dungeon| match kind(*d) {
        _ if play.dungeon_rule(*d).turn == Turn::Never => false,
        DungeonKind::Tower => play.tower && !(paused && play.dungeon_pause_tower),
        DungeonKind::Light => play.dungeons && play.dungeons_light && !paused,
        DungeonKind::Shadow => {
            play.dungeons && play.dungeons_shadow && !(paused && play.dungeon_pause_shadow)
        }
    };
    let light = gs.dungeons.light.iter().filter(|(_, p)| is_open(p));
    let shadow = gs.dungeons.shadow.iter().filter(|(_, p)| is_open(p));
    light
        .map(|(d, _)| Dungeon::Light(d))
        .chain(shadow.map(|(d, _)| Dungeon::Shadow(d)))
        .filter(wanted)
        .collect()
}

/// The tower has its own command with the next floor as argument, like two other
/// bots send it (Dejwwik/SFgame_bot, tjira/rsfb). Not live-tested.
fn fight(gs: &GameState, dungeon: Dungeon, pay: bool) -> Option<Command> {
    if dungeon != Dungeon::Light(LightDungeon::Tower) {
        return Some(Command::FightDungeon {
            dungeon,
            use_mushroom: pay,
        });
    }
    match gs.dungeons.light[LightDungeon::Tower] {
        DungeonProgress::Open { finished } => Some(Command::FightTower {
            current_level: u8::try_from(finished + 1).ok()?,
            use_mush: pay,
        }),
        _ => None,
    }
}

fn is_paused(level: u16, play: &Settings) -> bool {
    play.dungeon_pause && (play.dungeon_pause_from..play.dungeon_pause_to).contains(&level)
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    if blocks_fights(gs) {
        return nothing("busy with a quest or the city guard");
    }
    let portal = gs.dungeons.portal.as_ref();
    if cfg.play.portal
        && portal.is_some_and(|p| p.can_fight && p.finished < PORTAL_ENEMIES)
        && !mem.refused(&Command::FightPortal)
    {
        return act("Fight the portal", Command::FightPortal);
    }
    if !cfg.play.dungeons && !cfg.play.tower {
        return nothing("switched off in the settings");
    }
    let mut open = open_dungeons(gs, &cfg.play);
    if open.is_empty() && is_paused(gs.character.level, &cfg.play) {
        return nothing(format!(
            "dungeon pause until level {}",
            cfg.play.dungeon_pause_to
        ));
    }
    if open.is_empty() {
        return nothing("no wanted dungeon is open");
    }
    // What the server refused is left out, the next best one gets its turn.
    open.retain(|d| {
        let tries = [false, true].map(|pay| fight(gs, *d, pay));
        !tries.iter().flatten().any(|c| mem.refused(c))
    });
    if open.is_empty() {
        return nothing("the server refused every open dungeon");
    }
    if gs.character.inventory.free_slot().is_none() {
        return nothing("backpack is full, dungeon loot would be lost");
    }
    // `Update` and fights do not refresh the dungeon timer.
    let fresh = mem
        .dungeons_checked
        .is_some_and(|t| now - t < Duration::minutes(15));
    let mut pay = false;
    if let Some(t) = gs.dungeons.next_free_fight {
        pay = !timer_done(t, now) && cfg.purse.skip(Spend::Dungeon, t, now);
        if !timer_done(t, now) && !pay {
            return Decision::WaitUntil(after_timer(t), "dungeon timer".into());
        }
    }
    if !fresh {
        return act("Refresh the dungeons", Command::UpdateDungeons);
    }
    if gs.dungeons.next_free_fight.is_none() {
        return nothing("no dungeon timer, a fight might cost a mushroom");
    }
    match best(gs, &cfg.play, open) {
        Some((chance, dungeon, name, true)) => match fight(gs, dungeon, pay) {
            Some(command) => act(
                format!("Fight {name} in {dungeon:?}, {:.0}% chance", chance * 100.0),
                command,
            ),
            None => nothing("no dungeon enemy to simulate"),
        },
        Some((chance, ..)) => Decision::Rest(format!(
            "best dungeon chance is only {:.0}%",
            chance * 100.0
        )),
        None => nothing("no dungeon enemy to simulate"),
    }
}

/// The dungeon the bot takes next, also while the timer still runs: chance from
/// 0 to 1, and if that is enough.
pub fn next_target(gs: &GameState, play: &Settings) -> Option<(f64, Dungeon, bool)> {
    best(gs, play, open_dungeons(gs, play)).map(|(chance, d, _, good)| (chance, d, good))
}

fn best(
    gs: &GameState,
    play: &Settings,
    open: Vec<Dungeon>,
) -> Option<(f64, Dungeon, &'static str, bool)> {
    if open.is_empty() {
        return None;
    }
    let squad = PlayerFighterSquad::new(gs);
    let alone = vec![Fighter::from(&squad.character)];
    let mut group: Vec<Fighter> = squad
        .companions
        .iter()
        .flat_map(|c| c.values())
        .map(Fighter::from)
        .collect();
    group.push(Fighter::from(&squad.character));
    open.into_iter()
        .filter_map(|d| {
            let enemy = gs.dungeons.current_enemy(d)?;
            // The mirror image has no stats, so it can not be simulated.
            if enemy.level == 0 {
                return None;
            }
            let us = if d.is_with_companions() {
                &group
            } else {
                &alone
            };
            let chance = simulate_battle(us, &[Fighter::from(enemy)], 1000, false);
            let wanted = match kind(d) {
                DungeonKind::Tower => play.tower_min_chance,
                DungeonKind::Light => play.dungeon_min_chance,
                DungeonKind::Shadow => play.shadow_min_chance,
            };
            let wanted = play.dungeon_rule(d).min_chance.unwrap_or(wanted);
            let good = chance.win_ratio * 100.0 >= f64::from(wanted);
            Some((chance.win_ratio, d, enemy.name, good))
        })
        // Each one has its own limit, so the ones above it come first.
        .max_by(|a, b| {
            let place = |d: Dungeon| {
                let list = &play.dungeon_order;
                let at = list.iter().position(|k| *k == kind(d));
                Reverse(at.filter(|_| play.dungeon_by_list))
            };
            let first = |d: Dungeon| play.dungeon_rule(d).turn == Turn::First;
            a.3.cmp(&b.3)
                .then(first(a.1).cmp(&first(b.1)))
                .then(place(a.1).cmp(&place(b.1)))
                .then(a.0.total_cmp(&b.0))
        })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;

    /// Reported by a user: "dungeon level too high" stopped the dungeons again and
    /// again. The saved state had 50 of 50 enemies and still a free fight.
    #[test]
    fn a_finished_portal_is_left_alone() {
        use sf_api::gamestate::dungeons::Portal;
        let (mut gs, mut mem, now) = (state(), Memory::default(), Local::now());
        let mut fights = |finished, mem: &Memory| {
            gs.dungeons.portal = Some(Portal {
                finished,
                can_fight: true,
                ..Default::default()
            });
            decide(&gs, &cfg(), mem, now) == act("Fight the portal", Command::FightPortal)
        };
        assert!(fights(49, &mem));
        assert!(!fights(50, &mem));
        mem.refuse(super::super::tests::refusal(Command::FightPortal));
        assert!(!fights(49, &mem));
    }

    #[test]
    fn a_refused_dungeon_makes_room_for_the_next_one() {
        let (mut gs, mut mem, now) = (state(), Memory::default(), Local::now());
        gs.character.level = 200;
        for v in gs.character.attribute_basis.values_mut() {
            *v = 5000;
        }
        gs.dungeons.next_free_fight = Some(now - Duration::minutes(5));
        mem.dungeons_checked = Some(now);
        for d in [
            LightDungeon::DesecratedCatacombs,
            LightDungeon::MinesOfGloria,
        ] {
            gs.dungeons.light[d] = DungeonProgress::Open { finished: 0 };
        }
        let mut seen = vec![];
        while let Decision::Do(a) = decide(&gs, &cfg(), &mem, now) {
            assert!(!seen.contains(&a.command));
            seen.push(a.command.clone());
            mem.refuse(super::super::tests::refusal(a.command));
        }
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn locked_refresh_wait_fight() {
        let now = Local::now();
        let mut gs = state();
        let mut mem = Memory::default();
        assert!(matches!(
            decide(&gs, &cfg(), &mem, now),
            Decision::Nothing(_)
        ));

        gs.dungeons.light[LightDungeon::DesecratedCatacombs] =
            DungeonProgress::Open { finished: 0 };
        let refresh = act("Refresh the dungeons", Command::UpdateDungeons);
        assert_eq!(decide(&gs, &cfg(), &mem, now), refresh);

        mem.dungeons_checked = Some(now);
        assert!(matches!(
            decide(&gs, &cfg(), &mem, now),
            Decision::Nothing(_)
        ));
        gs.dungeons.next_free_fight = Some(now + Duration::minutes(5));
        assert!(matches!(
            decide(&gs, &cfg(), &mem, now),
            Decision::WaitUntil(..)
        ));

        // A strong character fights, the level 1 one does not.
        gs.dungeons.next_free_fight = Some(now - Duration::minutes(5));
        assert!(matches!(decide(&gs, &cfg(), &mem, now), Decision::Rest(_)));
        gs.character.level = 200;
        for v in gs.character.attribute_basis.values_mut() {
            *v = 5000;
        }
        let Decision::Do(a) = decide(&gs, &cfg(), &mem, now) else {
            panic!()
        };
        assert!(matches!(
            a.command,
            Command::FightDungeon {
                use_mushroom: false,
                ..
            }
        ));

        // The tower goes through its own command, the pause stops both.
        // Its first enemies are level 200 with millions of hit points.
        for v in gs.character.attribute_basis.values_mut() {
            *v = 500_000;
        }
        gs.dungeons.light[LightDungeon::DesecratedCatacombs] = DungeonProgress::Finished;
        gs.dungeons.light[LightDungeon::Tower] = DungeonProgress::Open { finished: 3 };
        let Decision::Do(a) = decide(&gs, &cfg(), &mem, now) else {
            panic!()
        };
        assert_eq!(
            a.command,
            Command::FightTower {
                current_level: 4,
                use_mush: false
            }
        );
        assert!(super::super::is_allowed(&a.command, &cfg()));
        // One dungeon alone can go first, stay shut or need a chance of its own.
        gs.dungeons.light[LightDungeon::MinesOfGloria] = DungeonProgress::Open { finished: 0 };
        let mut own = cfg();
        own.play.dungeon_by_list = true;
        own.play.dungeon_order.reverse();
        let fights_mines = |play: &Config| {
            matches!(decide(&gs, play, &mem, now), Decision::Do(a) if matches!(a.command,
                Command::FightDungeon { dungeon: Dungeon::Light(LightDungeon::MinesOfGloria), .. }))
        };
        assert!(!fights_mines(&own));
        let mut rule = crate::settings::DungeonRule {
            turn: Turn::First,
            min_chance: None,
        };
        let key = "Light_MinesOfGloria";
        own.play.dungeon_rules.insert(key.into(), rule);
        assert!(fights_mines(&own));
        (own.play.tower, rule.turn) = (false, Turn::Never);
        own.play.dungeon_rules.insert(key.into(), rule);
        assert!(!fights_mines(&own));
        gs.dungeons.light[LightDungeon::MinesOfGloria] = DungeonProgress::Finished;
        let mut off = cfg();
        off.play.tower = false;
        assert!(matches!(decide(&gs, &off, &mem, now), Decision::Nothing(_)));
        let mut pause = cfg();
        pause.play.dungeon_pause = true;
        assert!(matches!(decide(&gs, &pause, &mem, now), Decision::Do(_)));
        gs.character.level = 370;
        assert!(matches!(
            decide(&gs, &pause, &mem, now),
            Decision::Nothing(_)
        ));
        assert!(matches!(decide(&gs, &cfg(), &mem, now), Decision::Do(_)));
        gs.character.level = 470;
        assert!(matches!(decide(&gs, &pause, &mem, now), Decision::Do(_)));
    }
}
