//! Hellevator and world boss. Both pay only with their own event currency.
//! Not live-tested.
use super::{act, after_timer, nothing, timer_done, Decision, Memory, Module};
use crate::{config::Config, mushrooms::Spend};
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::Command,
    gamestate::{
        event::*, fortress::FortressResourceType, rewards::RewardType,
        unlockables::HellevatorStatus, GameState,
    },
};

/// Official FAQ, article 135.
const HELLEVATOR_LEVEL: u16 = 10;
/// Catapults last 4 to 10 hours, one catalyst per hour (sf-api's example).
const CATAPULT_HOURS: std::ops::RangeInclusive<u32> = 4..=10;

pub fn hellevator(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let play = &cfg.play;
    let h = match gs.hellevator.status() {
        HellevatorStatus::NotAvailable => return nothing("the event is not running"),
        HellevatorStatus::RewardClaimable if play.hellevator_rewards => {
            return act(
                "Claim the final Hellevator reward",
                Command::HellevatorClaimFinal,
            )
        }
        HellevatorStatus::RewardClaimable => return nothing("the event is over"),
        _ if gs.character.level < HELLEVATOR_LEVEL || gs.guild.is_none() => {
            return nothing("the Hellevator needs level 10 and a guild")
        }
        HellevatorStatus::NotEntered => {
            return act("Enter the Hellevator", Command::HellevatorEnter)
        }
        HellevatorStatus::Active(h) => h,
    };
    if play.hellevator_rewards {
        let ready = |r: &Option<_>| {
            r.as_ref()
                .is_some_and(sf_api::gamestate::unlockables::HellevatorDailyReward::claimable)
        };
        for (reward, command, text) in [
            (
                &h.rewards_yesterday,
                Command::HellevatorClaimDailyYesterday,
                "Claim yesterday's Hellevator chests",
            ),
            (
                &h.rewards_today,
                Command::HellevatorClaimDaily,
                "Claim today's Hellevator chests",
            ),
        ] {
            if ready(reward) && !mem.refused(&command) {
                return act(text, command);
            }
        }
    }
    if h.key_cards > play.hellevator_reserve {
        let Some(m) = &h.current_monster else {
            return nothing("no Hellevator monster in sight");
        };
        return act(
            format!(
                "Hellevator floor {}, monster level {}, {} key cards",
                h.current_floor, m.level, h.key_cards
            ),
            Command::HellevatorFight {
                use_mushroom: false,
            },
        );
    }
    // The cards go first, so a fight without one really costs the mushroom.
    if h.key_cards == 0 && h.current_monster.is_some() && cfg.purse.may(Spend::Hellevator, 1) {
        return act(
            format!("Hellevator floor {} for a mushroom", h.current_floor),
            Command::HellevatorFight { use_mushroom: true },
        );
    }
    match h.next_card_generated {
        Some(t) if t > now => Decision::WaitUntil(after_timer(t), "next key card".into()),
        _ => nothing("no key card to spare"),
    }
}

fn stock(gs: &GameState, kind: RewardType) -> u64 {
    let fortress = |r| gs.fortress.as_ref().map_or(0, |f| f.resources[r].current);
    match kind {
        RewardType::Wood => fortress(FortressResourceType::Wood),
        RewardType::Stone => fortress(FortressResourceType::Stone),
        RewardType::Souls => gs.underworld.as_ref().map_or(0, |u| u.souls_current),
        RewardType::Metal => gs.blacksmith.as_ref().map_or(0, |b| b.metal),
        RewardType::Arcane => gs.blacksmith.as_ref().map_or(0, |b| b.arcane),
        RewardType::Silver => gs.character.silver,
        // Never mushrooms. Glasses and lucky coins are worth more elsewhere.
        _ => 0,
    }
}

fn upgrade(
    gs: &GameState,
    cfg: &Config,
    wb: &WorldBossEvent,
    now: DateTime<Local>,
) -> Option<Decision> {
    use WorldBossCatapultUpgradeType as T;
    let catapult = wb.catapult.as_ref()?;
    let spare = u64::from(wb.catalysts.saturating_sub(cfg.play.world_boss_reserve));
    // Prices shrink with the time the catapult has left. Counting the full price
    // would be safe too, but too careful.
    let share = (catapult.breaks - now).num_seconds() as f64 / 36_000.0;
    let price = |raw: u64| (raw as f64 * share.clamp(0.0, 1.0)).ceil() as u64;
    let target = catapult
        .upgrades
        .iter()
        .flatten()
        .find_map(|u| u.restriction);
    let offers = wb.upgrade_offers.iter().enumerate().filter(|(_, o)| {
        let reserve = match o.main_price_type {
            RewardType::Silver => cfg.play.silver_reserve,
            _ => 0,
        };
        // Four places, up to ten of a kind.
        let room = catapult.upgrades.iter().any(|u| match u {
            None => true,
            Some(u) => u.typ == o.typ && u.restriction == o.restriction && u.amount < 10,
        });
        o.typ != T::Unknown
            && o.raw_main_price > 0
            && room
            && (o.restriction.is_none() || target.is_none() || o.restriction == target)
            && price(o.raw_catalyst_price) <= spare
            && price(o.raw_main_price).saturating_add(reserve) <= stock(gs, o.main_price_type)
    });
    let (offer_idx, o) = offers.max_by_key(|(_, o)| match o.typ {
        T::Motor => 4,
        T::Thread => 3,
        T::AimingDevice => 2,
        _ => 1,
    })?;
    Some(act(
        format!("Buy the catapult upgrade {:?}", o.typ),
        Command::WorldBossBuyUpgrade {
            offer_idx,
            use_mushrooms: false,
        },
    ))
}

pub fn world_boss(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let play = &cfg.play;
    let running = gs.special_event.as_ref().is_some_and(|e| {
        matches!(e.typ, SpecialEventType::WorldBoss(_))
            && e.start.is_some_and(|t| t <= now)
            && e.end.is_some_and(|t| t > now)
    });
    if !running {
        return nothing("the event is not running");
    }
    let Some((wb, battle)) = gs
        .world_boss
        .as_ref()
        .and_then(|w| Some((w, w.battle.as_ref()?)))
    else {
        if mem.refused(&Command::WorldBossEnter) {
            return nothing("the world boss is still locked");
        }
        return act("Enter the world boss fight", Command::WorldBossEnter);
    };
    if wb.available_daily_chests.values().any(|n| *n > 0) {
        return act(
            "Collect the daily world boss chests",
            Command::WorldBossCollectDailyChests,
        );
    }
    if wb.battle_reward_chests > 0 {
        return act(
            "Collect the world boss battle chests",
            Command::WorldBossCollectBattleRewards,
        );
    }
    // The weak point gives a chest once, after that any living part is fine.
    let alive = |s: &WorldBossTowerSegment| battle.segments[*s].remaining_health > 0;
    let weak = battle.weak_point.filter(|_| !battle.weak_point_hit);
    let target = weak.filter(alive).or_else(|| {
        let stay = wb.current_segment.filter(alive);
        stay.or_else(|| {
            battle
                .segments
                .iter()
                .filter(|(_, x)| x.remaining_health > 0)
                .max_by_key(|(_, x)| x.remaining_health)
                .map(|(s, _)| s)
        })
    });
    if let Some(target) = target.filter(|t| Some(*t) != wb.current_segment) {
        let command = Command::WorldBossChangeTarget { target };
        if !mem.refused(&command) {
            return act(format!("Attack the {target:?} of the world boss"), command);
        }
    }
    if wb.catapult.as_ref().is_none_or(|c| c.breaks <= now) {
        let length = wb.catalysts.min(*CATAPULT_HOURS.end());
        let command = Command::WorldBossBuyCatapult { length };
        if play.world_boss_catapult && CATAPULT_HOURS.contains(&length) && !mem.refused(&command) {
            return act(
                format!("Buy a catapult for {length} h with catalysts"),
                command,
            );
        }
    } else {
        if play.world_boss_upgrades {
            if let Some(d) = upgrade(gs, cfg, wb, now) {
                return d;
            }
        }
        // This command has no mushroom switch, so the catalysts must be enough.
        let spare = wb.catalysts.saturating_sub(play.world_boss_reserve);
        if play.world_boss_ammo && wb.projectile.as_ref().is_none_or(|p| p.amount == 0) {
            let offer = wb.projectile_offers.iter().enumerate().find_map(|(i, o)| {
                let (amount, x) = o
                    .buy_options
                    .iter()
                    .find(|(_, x)| x.price > 0 && x.price <= spare)?;
                // The other kinds only work in a part of the fight.
                (o.typ == WorldBossProjectileType::Impacting).then_some((i, amount, x.amount))
            });
            if let Some((offer_idx, amount, n)) = offer {
                return act(
                    format!("Buy {n} projectiles with catalysts"),
                    Command::WorldBossProjectileBuy { offer_idx, amount },
                );
            }
        }
    }
    // Nothing else refreshes the numbers of the fight.
    match mem.asked.get(&Module::WorldBoss) {
        Some(t) if now - *t < Duration::hours(1) => {
            let t = *t + Duration::hours(1);
            Decision::WaitUntil(t, "the catapult fights by itself".into())
        }
        _ if wb.attack_timer.is_some_and(|t| timer_done(t, now)) => {
            act("Refresh the world boss fight", Command::WorldBossUpdate)
        }
        _ => nothing("nothing due at the world boss"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;
    use serde_json::json;

    fn command(d: Decision) -> Option<Command> {
        match d {
            Decision::Do(a) => Some(a.command),
            _ => None,
        }
    }

    /// sf-api keeps the active run private, so it comes in through the state file.
    fn in_hellevator(run: serde_json::Value) -> GameState {
        let now = Local::now();
        let mut gs = state();
        gs.character.level = 20;
        gs.guild = Some(Default::default());
        let mut active =
            serde_json::to_value(sf_api::gamestate::unlockables::Hellevator::default()).unwrap();
        for (k, v) in run.as_object().unwrap() {
            active[k] = v.clone();
        }
        gs.hellevator = serde_json::from_value(json!({
            "start": now - Duration::days(1), "end": now + Duration::days(1),
            "collect_time_end": now + Duration::days(8), "active": active,
        }))
        .unwrap();
        gs
    }

    #[test]
    fn hellevator_enters_fights_and_keeps_the_reserve() {
        let (mut cfg, mem, now) = (cfg(), Memory::default(), Local::now());
        assert_eq!(command(hellevator(&state(), &cfg, &mem, now)), None);
        let mut gs = in_hellevator(json!({}));
        assert_eq!(
            command(hellevator(&gs, &cfg, &mem, now)),
            Some(Command::HellevatorEnter)
        );
        gs.guild = None;
        assert_eq!(command(hellevator(&gs, &cfg, &mem, now)), None);

        let monster = json!({"id": 1, "level": 20, "typ": "Fire"});
        let gs =
            in_hellevator(json!({"current_floor": 3, "key_cards": 2, "current_monster": monster}));
        let fight = Command::HellevatorFight {
            use_mushroom: false,
        };
        assert_eq!(command(hellevator(&gs, &cfg, &mem, now)), Some(fight));
        cfg.play.hellevator_reserve = 2;
        assert_eq!(command(hellevator(&gs, &cfg, &mem, now)), None);
    }

    fn at_boss() -> GameState {
        let now = Local::now();
        let mut gs = state();
        gs.special_event = Some(EventStatus {
            typ: SpecialEventType::WorldBoss(Default::default()),
            start: Some(now - Duration::days(1)),
            end: Some(now + Duration::days(1)),
            extra_end: None,
        });
        gs
    }

    #[test]
    fn world_boss_goes_from_entering_to_the_catapult() {
        let (cfg, mem, now) = (cfg(), Memory::default(), Local::now());
        let next = |gs: &GameState| command(world_boss(gs, &cfg, &mem, now));
        assert_eq!(next(&state()), None);
        let mut gs = at_boss();
        assert_eq!(next(&gs), Some(Command::WorldBossEnter));

        let mut segments = enum_map::EnumMap::<_, WorldBossTowerSegmentInfo>::default();
        for x in segments.values_mut() {
            x.remaining_health = 100;
        }
        gs.world_boss = Some(WorldBossEvent {
            catalysts: 3,
            battle_reward_chests: 1,
            battle: Some(WorldBossBattle {
                boss_nr: 1,
                unknown: 0,
                weak_point: Some(WorldBossTowerSegment::Middle),
                weak_point_hit: false,
                segments,
            }),
            ..Default::default()
        });
        assert_eq!(next(&gs), Some(Command::WorldBossCollectBattleRewards));
        let wb = |gs: &mut GameState, f: &dyn Fn(&mut WorldBossEvent)| {
            f(gs.world_boss.as_mut().unwrap());
        };
        wb(&mut gs, &|w| w.battle_reward_chests = 0);
        let target = WorldBossTowerSegment::Middle;
        assert_eq!(next(&gs), Some(Command::WorldBossChangeTarget { target }));
        wb(&mut gs, &|w| w.current_segment = Some(target));
        assert_eq!(next(&gs), None, "three catalysts are not enough");
        wb(&mut gs, &|w| w.catalysts = 25);
        assert_eq!(
            next(&gs),
            Some(Command::WorldBossBuyCatapult { length: 10 })
        );
        wb(&mut gs, &|w| {
            w.catapult = Some(WorldBossCatapult {
                breaks: now + Duration::hours(5),
                upgrades: Default::default(),
            });
            w.upgrade_offers = vec![UpgradeOffer {
                typ: WorldBossCatapultUpgradeType::Motor,
                restriction: None,
                effect_value: 100,
                raw_main_price: 40,
                main_price_type: RewardType::Mushrooms,
                raw_catalyst_price: 2,
                raw_mushroom_price: 5,
            }];
        });
        assert_eq!(next(&gs), None, "never with mushrooms");
        wb(&mut gs, &|w| {
            w.upgrade_offers[0].main_price_type = RewardType::Silver
        });
        gs.character.silver = 20;
        assert_eq!(
            next(&gs),
            Some(Command::WorldBossBuyUpgrade {
                offer_idx: 0,
                use_mushrooms: false
            })
        );
    }
}
