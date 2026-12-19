//! Guild: only takes part in what the guild does anyway. Never joins a guild,
//! never writes, never starts an attack. Not live-tested.
use super::{act, after_timer, nothing, timer_done, Decision, Memory};
use crate::{config::Config, mushrooms::Spend};
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::Command,
    gamestate::{
        guild::{BattlesJoined, GuildRank},
        GameState,
    },
};

/// Official FAQ, article 303: level 99, a day in the guild, 50 enemies.
const PORTAL_LEVEL: u16 = 99;
const PORTAL_ENEMIES: u8 = 50;

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let Some(g) = &gs.guild else {
        return nothing("not in a guild, the bot never joins one");
    };
    let play = &cfg.play;
    let Some(me) = g.members.iter().find(|m| m.name == gs.character.name) else {
        return nothing("the member list is not loaded yet");
    };
    if matches!(me.guild_rank, GuildRank::Invited) {
        return nothing("not in a guild, the bot never joins one");
    }
    if play.guild_defence || play.guild_attack {
        use BattlesJoined::*;
        let soon = |b: &Option<sf_api::gamestate::guild::PlanedBattle>| {
            b.as_ref().is_some_and(|b| b.date > now)
        };
        if play.guild_defence
            && soon(&g.defending)
            && !matches!(me.battles_joined, Some(Defense | Both))
            && !mem.refused(&Command::GuildJoinDefense)
        {
            return act("Join the guild defence", Command::GuildJoinDefense);
        }
        if play.guild_attack
            && soon(&g.attacking)
            && !matches!(me.battles_joined, Some(Attack | Both))
            && !mem.refused(&Command::GuildJoinAttack)
        {
            return act("Join the guild attack", Command::GuildJoinAttack);
        }
    }
    let today = me
        .portal_fought
        .is_some_and(|t| t.date_naive() == now.date_naive());
    if play.guild_portal
        && gs.character.level >= PORTAL_LEVEL
        && g.joined.is_some_and(|t| now - t > Duration::days(1))
        && g.portal.defeated_count < PORTAL_ENEMIES
        && !today
        && !mem.refused(&Command::GuildPortalBattle)
    {
        return act("Fight in the guild portal", Command::GuildPortalBattle);
    }
    let hydra = &g.hydra;
    if play.guild_hydra && g.own_pet_lvl > 0 && hydra.remaining_fights > 0 && hydra.current_life > 0
    {
        let pay = hydra
            .next_battle
            .is_some_and(|t| !timer_done(t, now) && cfg.purse.skip(Spend::Hydra, t, now));
        let fight = Command::GuildPetBattle { use_mushroom: pay };
        match hydra.next_battle {
            Some(t) if !timer_done(t, now) && !pay => {
                return Decision::WaitUntil(after_timer(t), "hydra timer".into());
            }
            Some(_) if !mem.refused(&fight) => return act("Fight the hydra", fight),
            _ => {}
        }
    }
    nothing("nothing due in the guild")
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;
    use sf_api::gamestate::guild::{Guild, GuildMemberData, PlanedBattle};

    fn command(gs: &GameState) -> Option<Command> {
        match decide(gs, &cfg(), &Memory::default(), Local::now()) {
            Decision::Do(a) => Some(a.command),
            _ => None,
        }
    }

    #[test]
    fn joins_each_battle_once_then_portal_and_hydra() {
        let (mut gs, now) = (state(), Local::now());
        assert_eq!(command(&gs), None);
        let me = GuildMemberData {
            name: gs.character.name.clone(),
            ..Default::default()
        };
        let battle = PlanedBattle {
            other: 5,
            date: now + Duration::hours(1),
        };
        gs.character.level = 120;
        let mut g = Guild::default();
        g.name = "G".into();
        g.joined = Some(now - Duration::days(3));
        g.members = vec![me];
        g.defending = Some(battle.clone());
        g.attacking = Some(battle);
        gs.guild = Some(g);
        assert_eq!(command(&gs), Some(Command::GuildJoinDefense));
        gs.guild.as_mut().unwrap().members[0].battles_joined = Some(BattlesJoined::Defense);
        assert_eq!(command(&gs), Some(Command::GuildJoinAttack));
        gs.guild.as_mut().unwrap().members[0].battles_joined = Some(BattlesJoined::Both);
        assert_eq!(command(&gs), Some(Command::GuildPortalBattle));
        let g = gs.guild.as_mut().unwrap();
        g.members[0].portal_fought = Some(now);
        g.own_pet_lvl = 5;
        g.hydra.remaining_fights = 1;
        g.hydra.current_life = 10;
        assert_eq!(command(&gs), None, "no timer, could cost a mushroom");
        gs.guild.as_mut().unwrap().hydra.next_battle = Some(now - Duration::hours(1));
        assert_eq!(
            command(&gs),
            Some(Command::GuildPetBattle {
                use_mushroom: false
            })
        );
        gs.guild.as_mut().unwrap().members[0].guild_rank = GuildRank::Invited;
        assert_eq!(command(&gs), None);
    }
}
