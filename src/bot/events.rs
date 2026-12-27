//! Hellevator and world boss. Both pay only with their own event currency.
//! Not live-tested.
use super::{act, after_timer, nothing, timer_done, Decision, Memory, Module};
use crate::{
    config::Config,
    mushrooms::Spend,
    settings::{HellPlain, Settings},
    today,
};
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::Command,
    gamestate::{
        event::*,
        fortress::FortressResourceType,
        legendary_dungeon::LegendaryDungeonStatus,
        rewards::RewardType,
        unlockables::{Hellevator, HellevatorStatus},
        GameState,
    },
};

/// Official FAQ, article 135.
const HELLEVATOR_LEVEL: u16 = 10;
/// Official FAQ, article 135: signing up costs this many cards, once a day.
const HELL_ATTACK_CARDS: u32 = 5;
const PLAIN_FLOORS: u32 = 50;
/// Catapults last 4 to 10 hours, one catalyst per hour (sf-api's example).
const CATAPULT_HOURS: std::ops::RangeInclusive<u32> = 4..=10;

/// The plain (from 1) to sign up for today, if that is still to be done.
fn hell_attack(
    gs: &GameState,
    h: &Hellevator,
    play: &Settings,
    mem: &Memory,
    now: DateTime<Local>,
) -> Option<usize> {
    // The best floor is the one that was reached, not the one that was beaten.
    let done = (h.own_best_floor.saturating_sub(1) / PLAIN_FLOORS) as usize;
    let done = done.min(h.guild_raid_floors.len());
    let signed = h
        .guild_raid_floors
        .iter()
        .any(|f| f.today_assigned.contains(&gs.character.name));
    // From the start of the attack until the server names the next one.
    let over = h.guild_raid_start <= now;
    if !play.hell_attack || done == 0 || signed || over || mem.today.times(today::HELL) > 0 {
        return None;
    }
    Some(match play.hell_attack_plain {
        HellPlain::Highest => done,
        HellPlain::Fixed => done.min(play.hell_attack_fixed.into()),
        // With the same number of members the higher one.
        HellPlain::Guild => (1..=done).max_by_key(|p| {
            let there = h.guild_raid_floors[p - 1].today_assigned.len();
            (there, *p)
        })?,
    })
}

/// Only for key cards. Special offers may want something else, so they stay.
fn treat(h: &Hellevator, play: &Settings, spare: u32) -> Option<Command> {
    if !play.hellevator_treats || h.current_treat.as_ref().is_some_and(|t| t.duration > 0) {
        return None;
    }
    let most = spare.min(play.hellevator_treat_price);
    h.shop_items
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.is_special && (1..=most).contains(&t.price))
        .filter(|(_, t)| play.hellevator_treat_types.contains(&t.typ))
        .min_by_key(|(_, t)| t.price)
        .map(|(position, t)| Command::HellevatorBuy {
            position,
            typ: t.typ,
            price: t.price,
            use_mushroom: false,
        })
}

/// The events that run right now and when they close, the most urgent kind first.
pub fn running(gs: &GameState, now: DateTime<Local>) -> Vec<(Module, DateTime<Local>)> {
    let within = |start: Option<DateTime<Local>>, end: Option<DateTime<Local>>| {
        end.filter(|end| *end > now && start.is_some_and(|start| start <= now))
    };
    let legendary = &gs.legendary_dungeon;
    // A run that was started in time may go on until the event closes.
    let last = match legendary.status() {
        LegendaryDungeonStatus::Unavailable => None,
        LegendaryDungeonStatus::NotEntered(_) | LegendaryDungeonStatus::Ended(_) => legendary.end,
        _ => legendary.close,
    };
    let boss = gs
        .special_event
        .as_ref()
        .filter(|e| matches!(e.typ, SpecialEventType::WorldBoss(_)))
        .and_then(|e| within(e.start, e.end));
    let lift = &gs.hellevator;
    // The final reward is there only for a short time after the end.
    let lift = within(lift.start, lift.end).or(match lift.status() {
        HellevatorStatus::RewardClaimable => within(lift.start, lift.collect_time_end),
        _ => None,
    });
    [
        (Module::Legendary, within(legendary.start, last)),
        (Module::Hellevator, lift),
        (Module::WorldBoss, boss),
    ]
    .into_iter()
    .filter_map(|(m, end)| Some((m, end?)))
    .collect()
}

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
    let plain = hell_attack(gs, h, play, mem, now);
    if let Some(p) = plain {
        let command = Command::HellevatorJoinHellAttack {
            use_mushroom: false,
            plain: p - 1,
        };
        if h.guild_raid_signup_start <= now
            && h.key_cards >= HELL_ATTACK_CARDS
            && !mem.refused(&command)
        {
            return act(
                format!(
                    "Sign up for the Hell Attack on plain {p} for {HELL_ATTACK_CARDS} key cards"
                ),
                command,
            );
        }
    }
    let held = plain.map_or(0, |_| HELL_ATTACK_CARDS);
    let keep = play.hellevator_reserve.max(held);
    if let Some(command) = treat(h, play, h.key_cards.saturating_sub(keep)) {
        if let Command::HellevatorBuy { typ, price, .. } = &command {
            if !mem.refused(&command) {
                return act(
                    format!("Buy the treat {typ:?} for {price} key cards"),
                    command,
                );
            }
        }
    }
    if h.key_cards > keep {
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
    fn running_events_come_before_everything_else() {
        use super::super::{next_action, order};
        let (now, mem) = (Local::now(), Memory::default());
        let mut cfg = cfg();
        let mut gs = in_hellevator(json!({
            "key_cards": 6, "current_floor": 1,
            "current_monster": {"id": 1, "level": 20, "typ": "Fire"},
        }));
        gs.character.level = 60;
        let dungeon = |end: i64, close: i64| {
            serde_json::from_value(json!({
                "theme": "LordOfTheThings", "active": null,
                "start": now - Duration::days(1),
                "end": now + Duration::hours(end), "close": now + Duration::hours(close),
            }))
            .unwrap()
        };
        gs.legendary_dungeon = dungeon(5, 29);
        let modules =
            |gs: &GameState| -> Vec<_> { running(gs, now).into_iter().map(|(m, _)| m).collect() };
        assert_eq!(modules(&gs), [Module::Legendary, Module::Hellevator]);
        // No new run after the end.
        assert_eq!(running(&gs, now)[0].1, now + Duration::hours(5));
        assert_eq!(next_action(&gs, &cfg, &mem, now).0, Some(Module::Legendary));
        // Nobody gets lost and nobody comes twice.
        let list = order(&gs, &cfg, now);
        assert_eq!(list.len(), Module::ALL.len());
        assert!(Module::ALL.iter().all(|m| list.contains(m)));
        // What is off or waits does not hold up the rest.
        cfg.play.legendary = false;
        assert_eq!(
            next_action(&gs, &cfg, &mem, now).0,
            Some(Module::Hellevator)
        );
        cfg.play.hellevator = false;
        let next = next_action(&gs, &cfg, &mem, now).0;
        assert!(next.is_some_and(|m| !modules(&gs).contains(&m)), "{next:?}");
        // Without the switch the list of the user counts.
        cfg.play.events_first = false;
        assert_eq!(order(&gs, &cfg, now), cfg.play.order);
        // It is over.
        gs.legendary_dungeon = dungeon(-25, -1);
        assert_eq!(modules(&gs), [Module::Hellevator]);
    }

    /// Plain 1 and 2 are done, the guild is mostly on plain 1.
    fn before_the_attack(change: serde_json::Value) -> GameState {
        let now = Local::now();
        let floor = |names: &[&str]| {
            json!({"today": 0, "yesterday": 0, "point_reward": 1, "silver_reward": 1,
                "today_assigned": names, "yesterday_assigned": []})
        };
        let mut run = json!({
            "current_floor": 110, "own_best_floor": 110, "key_cards": 6,
            "current_monster": {"id": 1, "level": 20, "typ": "Fire"},
            "guild_raid_signup_start": now - Duration::hours(1),
            "guild_raid_start": now + Duration::hours(5),
            "guild_raid_floors": [floor(&["a", "b"]), floor(&["c"]), floor(&["d", "e", "f"])],
        });
        for (k, v) in change.as_object().unwrap() {
            run[k] = v.clone();
        }
        let mut gs = in_hellevator(run);
        gs.character.name = "me".into();
        gs
    }

    #[test]
    fn hell_attack_signs_up_once_for_the_chosen_plain() {
        let (mut cfg, mut mem, now) = (cfg(), Memory::default(), Local::now());
        let plain = |gs: &GameState, cfg: &Config, mem: &Memory| match command(hellevator(
            gs, cfg, mem, now,
        )) {
            Some(c @ Command::HellevatorJoinHellAttack { plain, .. }) => {
                assert!(crate::bot::is_allowed(&c, cfg));
                Some(plain + 1)
            }
            _ => None,
        };
        let gs = before_the_attack(json!({}));
        assert_eq!(plain(&gs, &cfg, &mem), Some(2));
        cfg.play.hell_attack_plain = HellPlain::Guild;
        assert_eq!(plain(&gs, &cfg, &mem), Some(1));
        cfg.play.hell_attack_plain = HellPlain::Fixed;
        assert_eq!(plain(&gs, &cfg, &mem), Some(1));
        // Nobody can sign up for a plain that is not done.
        cfg.play.hell_attack_fixed = 9;
        assert_eq!(plain(&gs, &cfg, &mem), Some(2));

        let never = |change| plain(&before_the_attack(change), &cfg, &mem).is_none();
        assert!(never(json!({"own_best_floor": 49})));
        assert!(never(json!({"own_best_floor": 50})));
        assert!(never(
            json!({"guild_raid_start": now - Duration::minutes(1)})
        ));
        assert!(never(
            json!({"guild_raid_signup_start": now + Duration::minutes(5)})
        ));
        assert!(never(json!({"key_cards": 4})));
        let mut signed = before_the_attack(json!({}));
        signed.character.name = "c".into();
        assert_eq!(plain(&signed, &cfg, &mem), None);
        let mut alone = before_the_attack(json!({}));
        alone.guild = None;
        assert_eq!(plain(&alone, &cfg, &mem), None);
        mem.today.note(&Command::HellevatorJoinHellAttack {
            use_mushroom: false,
            plain: 1,
        });
        assert_eq!(plain(&gs, &cfg, &mem), None);
    }

    #[test]
    fn cards_for_the_hell_attack_are_not_played() {
        let (mut cfg, mem, now) = (cfg(), Memory::default(), Local::now());
        let fights = |gs: &GameState, cfg: &Config| {
            matches!(
                command(hellevator(gs, cfg, &mem, now)),
                Some(Command::HellevatorFight { .. })
            )
        };
        // The sign-up opens later, five cards wait for it.
        let later = now + Duration::hours(1);
        let gs = |cards: u32| {
            before_the_attack(json!({"guild_raid_signup_start": later, "key_cards": cards}))
        };
        assert!(!fights(&gs(5), &cfg) && fights(&gs(6), &cfg));
        cfg.play.hell_attack = false;
        assert!(fights(&gs(1), &cfg));
        // Nothing to wait for before the first plain is done.
        cfg.play.hell_attack = true;
        assert!(fights(
            &before_the_attack(json!({"own_best_floor": 30, "key_cards": 1})),
            &cfg
        ));
    }

    #[test]
    fn treats_are_optional_and_cost_only_key_cards() {
        let (mut cfg, mem, now) = (cfg(), Memory::default(), Local::now());
        cfg.play.hell_attack = false;
        let offer = |typ, price: u32, special| {
            json!({"is_special": special, "typ": typ, "price": price, "duration": 5,
                "effect_strength": 10})
        };
        let gs = before_the_attack(json!({"shop_items": [
            offer("Electroshock", 1, true), offer("CannedSpinach", 3, false),
            offer("BeerBiscuit", 2, false)]}));
        let buys = |gs: &GameState, cfg: &Config| match command(hellevator(gs, cfg, &mem, now)) {
            Some(c @ Command::HellevatorBuy { position, .. }) => {
                assert!(crate::bot::is_allowed(&c, cfg));
                Some(position)
            }
            _ => None,
        };
        assert_eq!(buys(&gs, &cfg), None);
        cfg.play.hellevator_treats = true;
        assert_eq!(buys(&gs, &cfg), Some(2));
        cfg.play.hellevator_treat_types = vec![HellevatorTreatType::CannedSpinach];
        assert_eq!(buys(&gs, &cfg), Some(1));
        cfg.play.hellevator_treat_price = 2;
        assert_eq!(buys(&gs, &cfg), None);
        cfg.play.hellevator_treat_price = 3;
        cfg.play.hellevator_reserve = 4;
        assert_eq!(buys(&gs, &cfg), None);
        cfg.play.hellevator_reserve = 0;
        let eating = before_the_attack(json!({"current_treat": offer("BeerBiscuit", 2, false),
            "shop_items": [offer("CannedSpinach", 1, false), offer("CannedSpinach", 1, false),
                offer("CannedSpinach", 1, false)]}));
        assert_eq!(buys(&eating, &cfg), None);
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
