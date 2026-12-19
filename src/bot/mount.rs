//! Rents the best mount for silver, or one for mushrooms if that is allowed. Comes before shopping and
//! training, because shorter quests mean more quests a day.
use super::{act, gold, nothing, Decision, Memory};
use crate::{config::Config, settings::SilverMount, today::MOUNT};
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
    let paid = [Mount::Dragon, Mount::Tiger].into_iter().find(|m| {
        let command = Command::BuyMount { mount: *m };
        c.silver >= m.cost().silver && cfg.purse.allows(&command)
    });
    let mount = if paid.is_some() {
        paid
    } else {
        [Mount::Horse, Mount::Cow]
            .into_iter()
            .filter(|m| *m != Mount::Horse || cfg.play.mount_best == SilverMount::Horse)
            .find(|m| c.silver >= m.cost().silver)
    };
    match mount {
        Some(mount) => act(format!("Rent {mount:?}"), Command::BuyMount { mount }),
        None => nothing(format!("{} is not enough for a mount", gold(c.silver))),
    }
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
