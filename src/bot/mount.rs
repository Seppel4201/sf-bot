//! Rents the chosen mount, or the next one below that gold and mushrooms are
//! enough for. Comes before shopping and training, because shorter quests mean more quests a day.
use super::{act, gold, nothing, Decision, Memory};
use crate::{config::Config, settings::Ride, today::MOUNT};
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::Command,
    gamestate::{character::Mount, GameState},
};

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let c = &gs.character;
    if let Some(mount) = c.mount.filter(|_| c.mount_end.is_none_or(|t| t > now)) {
        let early = Duration::hours(cfg.play.mount_renew_hours.into());
        let soon = c.mount_end.is_some_and(|t| t - early <= now);
        let cost = mount.cost();
        // Once a day, in case the server does not add the time.
        if soon && cost.mushrooms == 0 && c.silver >= cost.silver && mem.today.times(MOUNT) == 0 {
            return act(format!("Rent {mount:?} again"), Command::BuyMount { mount });
        }
        return nothing("mount is active");
    }
    let chain = chain(cfg.play.mount_best);
    let affordable = |m: &Mount| {
        let cost = m.cost();
        let mushrooms = cost.mushrooms == 0 || cfg.purse.covers(cost.mushrooms.into());
        c.silver >= cost.silver && mushrooms
    };
    let Some(mount) = chain.iter().copied().find(affordable) else {
        return nothing(format!("{} is not enough for a mount", gold(c.silver)));
    };
    let (wish, cost) = (chain[0], chain[0].cost());
    let text = if mount == wish {
        format!("Rent {mount:?}")
    } else if c.silver < cost.silver {
        let (price, have) = (gold(cost.silver), gold(c.silver));
        format!("Rent {mount:?}, because {wish:?} costs {price} and {have} are there")
    } else {
        let (price, free) = (cost.mushrooms, cfg.purse.free());
        format!("Rent {mount:?}, because {wish:?} costs {price} mushrooms and {free} may be spent")
    };
    act(text, Command::BuyMount { mount })
}

/// The chosen mount and all below it, the best first.
pub fn chain(best: Ride) -> &'static [Mount] {
    const ALL: [Mount; 4] = [Mount::Dragon, Mount::Tiger, Mount::Horse, Mount::Cow];
    &ALL[match best {
        Ride::Dragon => 0,
        Ride::Tiger => 1,
        Ride::Horse => 2,
        Ride::Cow => 3,
    }..]
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;

    #[test]
    fn picks_the_best_silver_mount() {
        let mut gs = state();
        let mut pick = |silver| {
            gs.character.silver = silver;
            match decide(&gs, &cfg(), &Memory::default(), Local::now()) {
                Decision::Do(a) => Some(a.command),
                _ => None,
            }
        };
        assert_eq!(pick(99), None);
        assert_eq!(pick(100), Some(Command::BuyMount { mount: Mount::Cow }));
        assert_eq!(pick(499), Some(Command::BuyMount { mount: Mount::Cow }));
        assert_eq!(
            pick(500),
            Some(Command::BuyMount {
                mount: Mount::Horse
            })
        );
    }

    #[test]
    fn takes_the_next_mount_below_if_something_is_missing() {
        let rent = |best, silver, mushrooms, keep| {
            let (mut gs, mut cfg) = (state(), cfg());
            (gs.character.silver, gs.character.mushrooms) = (silver, mushrooms);
            (cfg.play.mount_best, cfg.mushrooms.keep) = (best, keep);
            let cfg = cfg.for_now(&Default::default(), &gs);
            match decide(&gs, &cfg, &Memory::default(), Local::now()) {
                Decision::Do(a) => {
                    assert!(super::super::is_allowed(&a.command, &cfg));
                    let Command::BuyMount { mount } = a.command else {
                        panic!()
                    };
                    Some((mount, a.text))
                }
                _ => None,
            }
        };
        let mount =
            |best, silver, mushrooms, keep| rent(best, silver, mushrooms, keep).map(|r| r.0);
        assert_eq!(mount(Ride::Dragon, 5_000, 25, 0), Some(Mount::Dragon));
        assert_eq!(mount(Ride::Dragon, 5_000, 24, 0), Some(Mount::Tiger));
        assert_eq!(mount(Ride::Dragon, 5_000, 0, 0), Some(Mount::Horse));
        assert_eq!(mount(Ride::Dragon, 100, 0, 0), Some(Mount::Cow));
        assert_eq!(mount(Ride::Dragon, 99, 0, 0), None);
        // The dragon costs no gold, the tiger costs both.
        assert_eq!(mount(Ride::Dragon, 0, 25, 0), Some(Mount::Dragon));
        assert_eq!(mount(Ride::Tiger, 999, 9, 0), Some(Mount::Horse));
        // The floor stays, and nobody gets more than was chosen.
        assert_eq!(mount(Ride::Dragon, 5_000, 74, 50), Some(Mount::Tiger));
        assert_eq!(mount(Ride::Dragon, 5_000, 75, 50), Some(Mount::Dragon));
        assert_eq!(mount(Ride::Horse, 5_000, 900, 0), Some(Mount::Horse));
        assert_eq!(
            rent(Ride::Dragon, 5_000, 62, 50).unwrap().1,
            "Rent Tiger, because Dragon costs 25 mushrooms and 12 may be spent"
        );
        assert_eq!(
            rent(Ride::Tiger, 999, 9, 0).unwrap().1,
            "Rent Horse, because Tiger costs 10 gold and 9.99 gold are there"
        );
    }

    #[test]
    fn rents_again_before_the_end_only_once_a_day() {
        let (mut gs, mut cfg, mut mem, now) = (state(), cfg(), Memory::default(), Local::now());
        gs.character.silver = 5_000;
        gs.character.mount = Some(Mount::Horse);
        gs.character.mount_end = Some(now + Duration::hours(5));
        let idle =
            |cfg: &Config, mem: &Memory| matches!(decide(&gs, cfg, mem, now), Decision::Nothing(_));
        assert!(idle(&cfg, &mem));
        cfg.play.mount_renew_hours = 6;
        assert!(!idle(&cfg, &mem));
        mem.today.note(&Command::BuyMount {
            mount: Mount::Horse,
        });
        assert!(idle(&cfg, &mem));
    }
}
