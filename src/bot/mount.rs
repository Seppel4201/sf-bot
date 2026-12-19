//! Rents the best mount for silver, or one for mushrooms if that is allowed. Comes before shopping and
//! training, because shorter quests mean more quests a day.
use super::{act, nothing, Decision};
use crate::{config::Config, settings::SilverMount};
use chrono::{DateTime, Local};
use sf_api::{
    command::Command,
    gamestate::{character::Mount, GameState},
};

pub fn decide(gs: &GameState, cfg: &Config, now: DateTime<Local>) -> Decision {
    let c = &gs.character;
    if c.mount.is_some() && c.mount_end.is_none_or(|t| t > now) {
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
        None => nothing(format!("{} silver is not enough for a mount", c.silver)),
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
            match decide(&gs, &cfg(), Local::now()) {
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
}
