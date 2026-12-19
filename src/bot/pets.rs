//! Pets: feed, explore habitats, the daily pet fights. Not live-tested.
use super::{act, after_timer, nothing, timer_done, Decision, Memory};
use crate::{
    config::Config,
    mushrooms::Spend,
    settings::{PetFocus, Settings},
};
use chrono::{DateTime, Local};
use sf_api::{
    command::Command,
    gamestate::{
        unlockables::{Habitat, HabitatExploration, HabitatType, Pet, Pets},
        GameState,
    },
    simulate::{simulate_battle, Fighter},
};
use std::cmp::Reverse;

fn feed(pets: &Pets, play: &Settings, mem: &Memory) -> Option<Decision> {
    let total_fruit_count = pets.habitats.values().map(|h| u32::from(h.fruits)).sum();
    for element in play.pets_order.iter().copied() {
        let h = &pets.habitats[element];
        let hungry = h.pets.iter().filter(|p| {
            p.level > 0
                && p.level < pets.max_pet_level
                && (play.pets_feed_to == 0 || p.level < play.pets_feed_to)
                && p.fruits_today < u16::from(play.pets_fruits)
        });
        let pet = match play.pets_focus {
            // Later pets of a habitat have better base values.
            PetFocus::Strongest => hungry.max_by_key(|p| (p.level, p.id)),
            PetFocus::Even => hungry.min_by_key(|p| (p.level, Reverse(p.id))),
        };
        let Some(pet) = pet.filter(|_| h.fruits > 0) else {
            continue;
        };
        let command = Command::PetFeed {
            pet_id: pet.id,
            total_fruit_count,
        };
        if !mem.refused(&command) {
            return Some(act(
                format!("Feed {element:?} pet {} (level {})", pet.id, pet.level),
                command,
            ));
        }
    }
    None
}

fn explore(pets: &Pets) -> Option<(f64, HabitatType, u32, &Pet)> {
    let best_in = |(element, h): (HabitatType, &'_ Habitat)| {
        let HabitatExploration::Exploring { fights_won, .. } = h.exploration else {
            return None;
        };
        let enemy = Fighter::from(&pets.get_exploration_enemy(element)?);
        pets.habitats[element]
            .pets
            .iter()
            .filter(|p| p.level > 0)
            .map(|p| {
                let us = pets.pet_to_fighter(p, 0);
                let chance = simulate_battle(&[us], std::slice::from_ref(&enemy), 300, false);
                (chance.win_ratio, element, fights_won + 1, p)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    pets.habitats
        .iter()
        .filter_map(best_in)
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let Some(pets) = &gs.pets else {
        return nothing("pets are still locked");
    };
    let play = &cfg.play;
    let mut wait = None;
    if play.pets_feed {
        if let Some(d) = feed(pets, play, mem) {
            return d;
        }
    }
    if play.pets_arena && pets.opponent.id != 0 {
        // One fight per habitat and day, the strongest ones first.
        let team = pets
            .habitats
            .iter()
            .filter(|(_, h)| !h.battled_opponent)
            .map(|(e, h)| (h.pets.iter().map(|p| u32::from(p.level)).sum::<u32>(), e))
            .filter(|(levels, _)| *levels > 0)
            .max_by_key(|(levels, _)| *levels);
        match (team, pets.opponent.next_free_battle) {
            (Some((_, habitat)), Some(t)) if timer_done(t, now) => {
                return act(
                    format!("Pet fight with {habitat:?}"),
                    Command::FightPetOpponent {
                        habitat,
                        opponent_id: pets.opponent.id,
                    },
                );
            }
            (Some(_), Some(t)) => wait = Some(t),
            // No timer: a fight might cost a mushroom.
            _ => {}
        }
    }
    if play.pets_explore {
        let paid = |t| !timer_done(t, now) && cfg.purse.skip(Spend::Pet, t, now);
        match pets.next_free_exploration {
            Some(t) if timer_done(t, now) || paid(t) => {
                if let Some((chance, habitat, enemy_pos, pet)) =
                    explore(pets).filter(|best| best.0 * 100.0 >= f64::from(play.pets_min_chance))
                {
                    return act(
                        format!(
                            "Explore {habitat:?} {enemy_pos} with pet {}, {:.0}% chance",
                            pet.id,
                            chance * 100.0
                        ),
                        Command::FightPetDungeon {
                            use_mush: !timer_done(t, now),
                            habitat,
                            enemy_pos,
                            player_pet_id: pet.id,
                        },
                    );
                }
            }
            Some(t) => wait = Some(wait.map_or(t, |w| t.min(w))),
            None => {}
        }
    }
    match wait {
        Some(t) => Decision::WaitUntil(after_timer(t), "pet timer".into()),
        None => nothing("nothing due for the pets"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;
    use chrono::Duration;

    fn with_pets() -> GameState {
        let mut gs = state();
        let mut pets = Pets {
            max_pet_level: 100,
            ..Pets::default()
        };
        let fire = &mut pets.habitats[HabitatType::Fire];
        fire.fruits = 2;
        for (i, level) in [10, 30, 0].into_iter().enumerate() {
            fire.pets[i] = Pet {
                id: 61 + i as u32,
                level,
                element: HabitatType::Fire,
                ..Pet::default()
            };
        }
        gs.pets = Some(pets);
        gs
    }
    fn command(gs: &GameState, cfg: &Config) -> Option<Command> {
        match decide(gs, cfg, &Memory::default(), Local::now()) {
            Decision::Do(a) => Some(a.command),
            _ => None,
        }
    }

    #[test]
    fn feeds_the_chosen_pet_up_to_three_times() {
        let (mut gs, mut cfg) = (with_pets(), cfg());
        let feed = |pet_id| {
            Some(Command::PetFeed {
                pet_id,
                total_fruit_count: 2,
            })
        };
        assert_eq!(command(&gs, &cfg), feed(62));
        cfg.play.pets_focus = PetFocus::Even;
        assert_eq!(command(&gs, &cfg), feed(61));
        for p in &mut gs.pets.as_mut().unwrap().habitats[HabitatType::Fire].pets {
            p.fruits_today = 3;
        }
        assert_eq!(command(&gs, &cfg), None);
    }

    #[test]
    fn fights_only_with_a_free_timer_and_once_per_habitat() {
        let (mut gs, mut cfg, now) = (with_pets(), cfg(), Local::now());
        cfg.play.pets_feed = false;
        gs.pets.as_mut().unwrap().opponent.id = 7;
        assert_eq!(command(&gs, &cfg), None, "no timer known");
        gs.pets.as_mut().unwrap().opponent.next_free_battle = Some(now - Duration::hours(1));
        let want = Command::FightPetOpponent {
            habitat: HabitatType::Fire,
            opponent_id: 7,
        };
        assert_eq!(command(&gs, &cfg), Some(want));
        gs.pets.as_mut().unwrap().habitats[HabitatType::Fire].battled_opponent = true;
        assert_eq!(command(&gs, &cfg), None);
    }

    #[test]
    fn explores_with_the_best_pet_above_the_chance() {
        let (mut gs, mut cfg) = (with_pets(), cfg());
        cfg.play.pets_feed = false;
        let pets = gs.pets.as_mut().unwrap();
        pets.next_free_exploration = Some(Local::now() - Duration::hours(1));
        pets.habitats[HabitatType::Fire].exploration = HabitatExploration::Exploring {
            fights_won: 0,
            next_fight_lvl: 1,
        };
        pets.habitats[HabitatType::Fire].pets[1].level = 100;
        assert_eq!(
            command(&gs, &cfg),
            Some(Command::FightPetDungeon {
                use_mush: false,
                habitat: HabitatType::Fire,
                enemy_pos: 1,
                player_pet_id: 62,
            })
        );
        // The last enemy is far too strong for a level 1 pet.
        let fire = &mut gs.pets.as_mut().unwrap().habitats[HabitatType::Fire];
        fire.pets[0].level = 1;
        fire.pets[1].level = 0;
        fire.exploration = HabitatExploration::Exploring {
            fights_won: 19,
            next_fight_lvl: 100,
        };
        assert_eq!(command(&gs, &cfg), None);
    }

    #[test]
    fn feeding_ends_at_the_chosen_level() {
        let (gs, mut cfg) = (with_pets(), cfg());
        (cfg.play.pets_explore, cfg.play.pets_arena) = (false, false);
        let fed = |cfg: &Config| match command(&gs, cfg) {
            Some(Command::PetFeed { pet_id, .. }) => Some(pet_id),
            _ => None,
        };
        assert_eq!(fed(&cfg), Some(62));
        cfg.play.pets_feed_to = 30;
        assert_eq!(fed(&cfg), Some(61));
        cfg.play.pets_feed_to = 10;
        assert_eq!(fed(&cfg), None);
    }
}
