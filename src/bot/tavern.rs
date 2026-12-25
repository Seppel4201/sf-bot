//! Quests, expeditions and the city guard.
use super::{
    act, arena, gold, is_day_off, is_night, night_left, nothing, tasks, Decision, Memory, Module,
};
use crate::{
    config::Config,
    mushrooms::Spend,
    settings::{Goal, Loot, PathPart, Prefer, QuestRule, Settings},
    today,
};
use chrono::{DateTime, Duration, Local, Timelike};
use sf_api::{
    command::{Command, ExpeditionSetting, TimeSkip},
    gamestate::{
        rewards::{Reward, RewardType},
        tavern::{
            AvailableExpedition, AvailableTasks, CurrentAction, Expedition, ExpeditionEncounter,
            ExpeditionStage, ExpeditionThing, Location, Quest,
        },
        GameState,
    },
};

/// Taken from another bot (Dejwwik/SFgame_bot), no official source found.
const GUARD_LEVEL: u16 = 12;

fn glass_pays(
    gs: &GameState,
    cfg: &Config,
    mem: &Memory,
    until: DateTime<Local>,
    now: DateTime<Local>,
) -> bool {
    let here = match gs.tavern.current_action {
        CurrentAction::Quest { .. } => cfg.play.glass_quests,
        _ => cfg.play.glass_expeditions,
    };
    let most = cfg.play.glass_per_day;
    cfg.play.use_glasses
        && here
        && (most == 0 || mem.today.times(today::GLASS) < most)
        && gs.tavern.quicksand_glasses > cfg.play.glass_reserve
        && (until - now).num_seconds() > i64::from(cfg.play.glass_min_secs)
}

/// Only if no hourglass does it.
fn mushroom_pays(
    gs: &GameState,
    cfg: &Config,
    what: Spend,
    until: DateTime<Local>,
    now: DateTime<Local>,
) -> bool {
    gs.tavern.mushroom_skip_allowed
        && (until - now).num_seconds() > i64::from(cfg.play.glass_min_secs)
        && cfg.purse.skip(what, until, now)
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    // Maybe the user started it. Hands off then.
    let on = match gs.tavern.current_action {
        CurrentAction::CityGuard { .. } => cfg.play.guard,
        CurrentAction::Quest { .. } => cfg.play.quests,
        CurrentAction::Expedition => cfg.play.expeditions || gs.tavern.is_idle(),
        _ => true,
    };
    if !on {
        return nothing("busy with something that is switched off here");
    }
    match gs.tavern.current_action {
        CurrentAction::Unknown(until) => {
            Decision::Halt(format!("unknown tavern action until {until:?}"))
        }
        CurrentAction::CityGuard { busy_until, .. } if busy_until > now => {
            Decision::WaitUntil(busy_until + Duration::seconds(2), "city guard".into())
        }
        CurrentAction::CityGuard { .. } => act("Collect the city guard pay", Command::FinishWork),
        CurrentAction::Quest { busy_until, .. } => {
            if busy_until <= now {
                act("Finish the quest", Command::FinishQuest { skip: None })
            } else if glass_pays(gs, cfg, mem, busy_until, now) {
                act(
                    "Finish the quest with an hourglass",
                    Command::FinishQuest {
                        skip: Some(TimeSkip::Glass),
                    },
                )
            } else if mushroom_pays(gs, cfg, Spend::Quest, busy_until, now) {
                act(
                    "Finish the quest with a mushroom",
                    Command::FinishQuest {
                        skip: Some(TimeSkip::Mushroom),
                    },
                )
            } else {
                Decision::WaitUntil(busy_until + Duration::seconds(2), "quest".into())
            }
        }
        CurrentAction::Expedition => match gs.tavern.expeditions.active() {
            Some(e) => expedition_step(gs, cfg, mem, e, now),
            None if gs.tavern.is_idle() => idle(gs, cfg, mem, now),
            // Seen live: after the last timer the server still calls us busy,
            // although sf-api says nothing has to be sent.
            None => act("Finish the expedition", Command::ExpeditionContinue),
        },
        CurrentAction::Idle => idle(gs, cfg, mem, now),
    }
}

fn expedition_step(
    gs: &GameState,
    cfg: &Config,
    mem: &Memory,
    e: &Expedition,
    now: DateTime<Local>,
) -> Decision {
    match e.current_stage() {
        ExpeditionStage::Boss(b) => act(
            format!("Fight expedition boss {}", b.id),
            Command::ExpeditionContinue,
        ),
        ExpeditionStage::Rewards(r) => match best_reward(&r, &cfg.play) {
            Some(pos) => act(
                {
                    let options: Vec<_> = r
                        .iter()
                        .map(|o| format!("{} {:?}", o.amount, o.typ))
                        .collect();
                    format!(
                        "Take {} {:?} from [{}]",
                        r[pos].amount,
                        r[pos].typ,
                        options.join(", ")
                    )
                },
                Command::ExpeditionPickReward { pos },
            ),
            None => Decision::Halt("expedition offers no rewards".into()),
        },
        ExpeditionStage::Encounters(list) => {
            // The library asks for this if the next crossroads are not there yet.
            if list.is_empty() {
                return act("Refresh the expedition", Command::Update);
            }
            let pick = if cfg.play.expedition_by_list {
                listed_encounter(&list, e, &cfg.play.expedition_path)
            } else {
                best_encounter(&list, e, cfg.play.goal)
            };
            match pick {
                Some(pos) => {
                    act(
                        {
                            let options: Vec<_> = list
                                .iter()
                                .map(|o| format!("{:?} +{}", o.typ, o.heroism))
                                .collect();
                            format!(
                            "Expedition floor {}, heroism {}, target {}/{}: pick {:?} from [{}]",
                            e.current_floor, e.heroism, e.target_current,
                            e.target_amount, list[pos].typ, options.join(", ")
                        )
                        },
                        Command::ExpeditionPickEncounter { pos },
                    )
                }
                None => Decision::Halt(format!("no encounter fits in {list:?}")),
            }
        }
        ExpeditionStage::Waiting { busy_until, .. } => {
            if glass_pays(gs, cfg, mem, busy_until, now) {
                act(
                    "Skip the expedition wait with an hourglass",
                    Command::ExpeditionSkipWait {
                        typ: TimeSkip::Glass,
                    },
                )
            } else if mushroom_pays(gs, cfg, Spend::Expedition, busy_until, now) {
                act(
                    "Skip the expedition wait with a mushroom",
                    Command::ExpeditionSkipWait {
                        typ: TimeSkip::Mushroom,
                    },
                )
            } else {
                Decision::WaitUntil(busy_until + Duration::seconds(2), "expedition".into())
            }
        }
        ExpeditionStage::Finished => act("Refresh after the expedition", Command::Update),
        ExpeditionStage::Unknown => Decision::Halt("unknown expedition stage".into()),
    }
}

pub fn best_reward(rewards: &[Reward], play: &Settings) -> Option<usize> {
    // The halftime shares of XP and gold are about the same size, so balanced
    // takes the XP.
    let xp_first = play.goal != Goal::Gold;
    let rank = |r: &Reward| {
        let (kind, first) = match r.typ {
            RewardType::LegendaryGem => (Loot::LegendaryGem, true),
            RewardType::Mushrooms => (Loot::Mushrooms, true),
            RewardType::Egg => (Loot::Egg, true),
            RewardType::XP => (Loot::Goal, xp_first),
            RewardType::Silver => (Loot::Goal, !xp_first),
            _ => return (0, false),
        };
        let place = play.expedition_loot.iter().position(|l| *l == kind);
        (place.map_or(0, |p| play.expedition_loot.len() - p), first)
    };
    (0..rewards.len())
        .rev()
        .max_by_key(|i| (rank(&rewards[*i]), rewards[*i].amount))
}

/// More heroism than this gives no more XP (official FAQ, article 237).
const MAX_HEROISM: i32 = 40;

/// The encounter with the highest expected gain, in thousandths of the final
/// XP or gold reward.
///
/// Heroism raises only the XP: 40 points give +35%. Gold comes from chests,
/// which need a key first and give about 20% of the final gold (sf-tools).
///
/// The game has things the library has no name for. Seen live as the only way
/// on, and as the target. The heroism is known and the way goes by position,
/// so they are as good as any other.
pub fn best_encounter(list: &[ExpeditionEncounter], e: &Expedition, goal: Goal) -> Option<usize> {
    let target = e.target_thing;
    // False once enough target things are collected.
    let target_open = e.target_current < e.target_amount;
    let floors_left = 10u8.saturating_sub(e.current_floor);
    let held = |t: ExpeditionThing| e.items.iter().flatten().any(|i| *i == t);

    let heroism = |o: &ExpeditionEncounter| {
        let mut v = o.heroism;
        if target_open && o.typ == target {
            v += 20;
        }
        // Things of one set share their tens digit, like bait 21 for dragon 22.
        let (a, b) = (o.typ as i32, target as i32);
        if target_open && a != b && a.min(b) > 0 && a < 1000 && a / 10 == b / 10 {
            v += 10;
        }
        // With the matching bounty in the bag a thing gives +10 heroism.
        if o.typ.required_bounty().is_some_and(held) {
            v += 10;
        }
        // So a bounty has to come first. Dummies show up on nearly every floor.
        if let Some(things) = o.typ.is_bounty_for() {
            let useful = (target_open && things.contains(&target))
                || things.contains(&ExpeditionThing::Dummy1);
            if useful && floors_left >= 2 && !held(o.typ) {
                v += 8;
            }
        }
        f64::from(v)
    };
    let chest = |o: &ExpeditionEncounter| match o.typ {
        ExpeditionThing::Suitcase if held(ExpeditionThing::Key) => 200.0,
        ExpeditionThing::Key if !held(ExpeditionThing::Key) && floors_left >= 2 => 80.0,
        _ => 0.0,
    };
    let per_point = if e.heroism >= MAX_HEROISM && !target_open {
        0.5
    } else {
        350.0 / f64::from(MAX_HEROISM)
    };
    // The other reward still breaks ties.
    let (xp, gold) = match goal {
        Goal::Xp => (1.0, 0.05),
        Goal::Gold => (0.05, 1.0),
        Goal::Balanced => (1.0, 1.0),
    };
    let value = |o: &ExpeditionEncounter| heroism(o) * per_point * xp + chest(o) * gold;
    (0..list.len())
        .rev()
        .max_by(|a, b| value(&list[*a]).total_cmp(&value(&list[*b])))
}

/// The first kind of the list that is on the way. Within a kind the most
/// heroism wins.
fn listed_encounter(
    list: &[ExpeditionEncounter],
    e: &Expedition,
    path: &[PathPart],
) -> Option<usize> {
    let held = |t: ExpeditionThing| e.items.iter().flatten().any(|i| *i == t);
    let fits = |o: &ExpeditionEncounter, part: &PathPart| match part {
        PathPart::Target => o.typ == e.target_thing && e.target_current < e.target_amount,
        PathPart::Bounty => o.typ.is_bounty_for().is_some() && !held(o.typ),
        PathPart::Chest => match o.typ {
            ExpeditionThing::Suitcase => held(ExpeditionThing::Key),
            ExpeditionThing::Key => !held(ExpeditionThing::Key),
            _ => false,
        },
        PathPart::Heroism => true,
    };
    path.iter().find_map(|part| {
        (0..list.len())
            .filter(|i| fits(&list[*i], part))
            .max_by_key(|i| list[*i].heroism)
    })
}

/// Both offers give the same total reward (official FAQ, article 237), so the
/// cheaper one is better for every goal. Eggs and daily tasks come first.
pub fn best_expedition(list: &[AvailableExpedition], thirst: u32) -> Option<usize> {
    (0..list.len())
        .filter(|i| list[*i].thirst_for_adventure_sec <= thirst)
        .min_by_key(|i| {
            (
                list[*i].special.is_none(),
                list[*i].thirst_for_adventure_sec,
            )
        })
}

pub fn best_quest(
    quests: &[Quest; 3],
    thirst: u32,
    free_slot: bool,
    play: &Settings,
    places: &[Location],
) -> Option<usize> {
    let rule = play.quest_rule;
    let goal = match rule {
        QuestRule::Xp => Goal::Xp,
        QuestRule::Gold => Goal::Gold,
        QuestRule::Goal | QuestRule::Short => play.goal,
    };
    // Gain per second of thirst.
    let xp = |i: usize| f64::from(quests[i].base_experience) / f64::from(quests[i].base_length);
    let gold = |i: usize| f64::from(quests[i].base_silver) / f64::from(quests[i].base_length);
    let mut possible: Vec<usize> = (0..3)
        .rev()
        .filter(|i| {
            let q = &quests[*i];
            q.base_length > 0 && q.base_length <= thirst && (q.item.is_none() || free_slot)
        })
        .collect();
    if possible
        .iter()
        .any(|i| places.contains(&quests[*i].location_id))
    {
        possible.retain(|i| places.contains(&quests[*i].location_id));
    }
    if play.quest_items && possible.iter().any(|i| quests[*i].item.is_some()) {
        possible.retain(|i| quests[*i].item.is_some());
    }
    if rule == QuestRule::Short {
        return possible.into_iter().min_by_key(|i| quests[*i].base_length);
    }
    let best = |f: &dyn Fn(usize) -> f64| {
        possible
            .iter()
            .map(|i| f(*i))
            .fold(f64::MIN_POSITIVE, f64::max)
    };
    let (top_xp, top_gold) = (best(&xp), best(&gold));
    let value = |i: usize| match goal {
        Goal::Xp => xp(i),
        Goal::Gold => gold(i),
        Goal::Balanced => {
            let share = f64::from(play.quest_xp_share) / 100.0;
            xp(i) / top_xp * share + gold(i) / top_gold * (1.0 - share)
        }
    };
    possible
        .iter()
        .copied()
        .max_by(|a, b| value(*a).total_cmp(&value(*b)))
}

fn idle(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let can_guard = gs.character.level >= GUARD_LEVEL;
    if is_day_off(cfg, now) {
        return nothing("a day off");
    }
    if is_night(cfg, now) {
        if !can_guard {
            return nothing("night break, city guard is still locked");
        }
        if !(cfg.play.guard && cfg.play.guard_night) {
            return nothing("night break");
        }
        let hours = night_left(cfg, now).clamp(1, 10) as u8;
        return act(
            format!("City guard for the night, {hours} h"),
            Command::StartWork { hours },
        );
    }
    let t = &gs.tavern;
    let thirst = t
        .thirst_for_adventure_sec
        .saturating_sub(u32::from(cfg.play.thirst_keep) * 60);
    let free_slot = gs.character.inventory.free_slot().is_some();
    let wanted = match cfg.play.tavern_prefer {
        Prefer::Game => t.questing_preference,
        Prefer::Quests => ExpeditionSetting::PreferQuests,
        Prefer::Expeditions => ExpeditionSetting::PreferExpeditions,
    };
    let change = Command::SetQuestsInsteadOfExpeditions { value: wanted };
    // The choice holds for the whole day. Nobody would play what is off here.
    let plays = match wanted {
        ExpeditionSetting::PreferQuests => cfg.play.quests,
        ExpeditionSetting::PreferExpeditions => cfg.play.expeditions,
    };
    if t.questing_preference != wanted
        && plays
        && t.expeditions.is_event_ongoing()
        && t.can_change_questing_preference()
        && !mem.refused(&change)
    {
        let what = match wanted {
            ExpeditionSetting::PreferQuests => "Choose quests instead of expeditions",
            ExpeditionSetting::PreferExpeditions => "Choose expeditions instead of quests",
        };
        return act(what, change);
    }
    let mut other = None;
    match t.available_tasks() {
        AvailableTasks::Expeditions(_) if !cfg.play.expeditions => {
            other = Some("the game is set to expeditions, but they are switched off here");
        }
        AvailableTasks::Quests(_) if !cfg.play.quests => {
            other = Some("the game offers quests, but they are switched off here");
        }
        AvailableTasks::Expeditions(list) => {
            if let Some(pos) = best_expedition(list, thirst) {
                return act(
                    format!(
                        "Start expedition for {:?}, {} s",
                        list[pos].target, list[pos].thirst_for_adventure_sec
                    ),
                    Command::ExpeditionStart { pos },
                );
            }
            if list.is_empty() {
                return Decision::Halt("expeditions are on but none is offered".into());
            }
        }
        AvailableTasks::Quests(quests) => {
            let places = tasks::places(gs, &cfg.play, now);
            if let Some(quest_pos) = best_quest(quests, thirst, free_slot, &cfg.play, &places) {
                let q = &quests[quest_pos];
                return act(
                    format!(
                        "Start quest {}: {} XP, {}, {} s",
                        quest_pos + 1,
                        q.base_experience,
                        gold(q.base_silver.into()),
                        q.base_length
                    ),
                    Command::StartQuest {
                        quest_pos,
                        overwrite_inv: false,
                    },
                );
            }
            if !free_slot && quests.iter().any(|q| q.base_length <= thirst) {
                return nothing("backpack is full and every quest drops an item");
            }
        }
    }
    if t.beer_drunk < t.beer_max && cfg.purse.may(Spend::Beer, 1) {
        return act("Buy a beer", Command::BuyBeer);
    }
    if !cfg.play.guard {
        return nothing(other.unwrap_or("nothing to start, the city guard is switched off"));
    }
    if !cfg.play.may_guard(now.hour()) {
        return nothing("no city guard at this hour");
    }
    // Working blocks the arena, so finish the fights for tasks and XP first.
    if cfg.play.tasks && !mem.rests(Module::Tasks, now) {
        if let Decision::WaitUntil(t, why) = tasks::decide(gs, cfg, mem, now) {
            return Decision::WaitUntil(t, why);
        }
    }
    let arena_rests = mem.disabled.contains(&Module::Arena) || mem.rests(Module::Arena, now);
    if cfg.play.arena && !arena_rests {
        match arena::decide(gs, cfg, mem, now) {
            Decision::WaitUntil(t, _) => {
                return Decision::WaitUntil(t, "arena before city guard".into());
            }
            Decision::Do(_) => return nothing("arena comes first"),
            _ => {}
        }
    }
    if !can_guard {
        return nothing("no thirst left and the city guard is still locked");
    }
    let hours = cfg.play.guard_hours;
    act(
        format!("City guard for {hours} h"),
        Command::StartWork { hours },
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;
    use sf_api::command::ExpeditionSetting;

    fn command(gs: &GameState, mem: &Memory) -> Option<Command> {
        match decide(gs, &cfg(), mem, Local::now()) {
            Decision::Do(a) => Some(a.command),
            _ => None,
        }
    }

    #[test]
    fn prefers_expeditions_then_quests() {
        let mut gs = state();
        let mem = Memory::default();
        assert_eq!(
            command(&gs, &mem),
            Some(Command::ExpeditionStart { pos: 0 })
        );
        gs.tavern.questing_preference = ExpeditionSetting::PreferQuests;
        // 206 XP in 30 s beats 280 in 45 s and 163 in 60 s.
        assert_eq!(
            command(&gs, &mem),
            Some(Command::StartQuest {
                quest_pos: 1,
                overwrite_inv: false
            })
        );
    }

    #[test]
    fn quest_choice_respects_priority_thirst_and_backpack() {
        let q = state().tavern.quests;
        use Goal::*;
        let best = |thirst, free_slot, quest_rule, goal| {
            let play = Settings {
                quest_rule,
                goal,
                ..Settings::default()
            };
            best_quest(&q, thirst, free_slot, &play, &[])
        };
        assert_eq!(best(6000, true, QuestRule::Goal, Xp), Some(1));
        assert_eq!(best(6000, true, QuestRule::Goal, Gold), Some(2));
        // Quest 3 has by far the most silver per second, quest 1 is good in both.
        assert_eq!(best(6000, true, QuestRule::Goal, Balanced), Some(2));
        assert_eq!(best(6000, false, QuestRule::Goal, Balanced), Some(0));
        // Quest 3 drops an item.
        assert_eq!(best(6000, false, QuestRule::Goal, Gold), Some(0));
        assert_eq!(best(10, true, QuestRule::Goal, Xp), None);
        // The rule of the quests wins over the goal.
        assert_eq!(best(6000, true, QuestRule::Gold, Xp), Some(2));
        assert_eq!(best(6000, true, QuestRule::Short, Gold), Some(1));
    }

    #[test]
    fn the_list_decides_the_way_if_the_user_wants_that() {
        use ExpeditionThing::*;
        let e = |typ, heroism| ExpeditionEncounter { typ, heroism };
        let mut trip = Expedition::default();
        trip.target_thing = Dragon;
        trip.target_amount = 1;
        let list = [e(Key, 0), e(Dragon, 1), e(Socks, 5), e(DummyBounty, 0)];
        let pick = |trip: &Expedition, path: &[PathPart]| listed_encounter(&list, trip, path);
        use PathPart::*;
        assert_eq!(pick(&trip, &[Target, Heroism]), Some(1));
        assert_eq!(pick(&trip, &[Chest, Target]), Some(0));
        assert_eq!(pick(&trip, &[PathPart::Bounty, Target]), Some(3));
        assert_eq!(pick(&trip, &[Heroism, Target]), Some(2));
        trip.target_current = 1;
        trip.items[0] = Some(Key);
        assert_eq!(pick(&trip, &[Target, Chest, Heroism]), Some(2));
    }

    #[test]
    fn hourglasses_have_a_limit_per_day() {
        let (mut gs, mut cfg, mut mem, now) = (state(), cfg(), Memory::default(), Local::now());
        let end = now + Duration::minutes(5);
        gs.tavern.quicksand_glasses = 9;
        gs.tavern.current_action = CurrentAction::Quest {
            quest_idx: 0,
            busy_until: end,
        };
        assert!(glass_pays(&gs, &cfg, &mem, end, now));
        cfg.play.glass_per_day = 1;
        mem.today.note(&Command::FinishQuest {
            skip: Some(TimeSkip::Glass),
        });
        assert!(!glass_pays(&gs, &cfg, &mem, end, now));
        cfg.play.glass_per_day = 2;
        assert!(glass_pays(&gs, &cfg, &mem, end, now));
        cfg.play.glass_quests = false;
        assert!(!glass_pays(&gs, &cfg, &mem, end, now));
    }

    #[test]
    fn encounter_choice() {
        use ExpeditionThing::*;
        let e = |typ, heroism| ExpeditionEncounter { typ, heroism };
        let trip = |target, open, held: &[ExpeditionThing], left: u8, heroism| {
            // The struct has private fields, so start from the default.
            let mut x = Expedition::default();
            x.target_thing = target;
            x.target_amount = 3;
            x.target_current = if open { 0 } else { 3 };
            x.current_floor = 10 - left;
            x.heroism = heroism;
            for (slot, thing) in x.items.iter_mut().zip(held) {
                *slot = Some(*thing);
            }
            x
        };
        let pick = |list: &[ExpeditionEncounter], target, open, held: &[_], left| {
            best_encounter(list, &trip(target, open, held, left, 0), Goal::Xp)
        };
        let list = [e(Socks, 5), e(Dragon, 1), e(Unicorn, 1)];
        assert_eq!(pick(&list, Dragon, true, &[], 5), Some(1));
        // The target is complete, so it is worth no more than its heroism.
        assert_eq!(pick(&list, Dragon, false, &[], 5), Some(0));
        assert_eq!(pick(&list, Klaus, true, &[UnicornBounty], 5), Some(2));
        assert_eq!(
            pick(&[e(Socks, 5), e(Bait, 0)], Dragon, true, &[], 5),
            Some(1)
        );
        // Seen live: the bounty first, unless it is too late or already there.
        let live = [e(Dummy1, 1), e(DummyBounty, 0), e(Dummy1, 1)];
        assert_eq!(pick(&live, ToiletPaper, false, &[], 5), Some(1));
        assert_eq!(pick(&live, ToiletPaper, false, &[], 1), Some(0));
        assert_eq!(pick(&live, ToiletPaper, false, &[DummyBounty], 5), Some(0));
        assert_eq!(pick(&[e(Unknown, 9)], Klaus, true, &[], 5), Some(0));
        assert_eq!(pick(&[], Klaus, true, &[], 5), None);

        // The goal decides between heroism and the key for a chest.
        let list = [e(Dummy3, 3), e(Key, 0), e(ToiletPaper, 0)];
        let go = |held: &[_], heroism, open, goal| {
            best_encounter(&list, &trip(ToiletPaper, open, held, 5, heroism), goal)
        };
        assert_eq!(go(&[], 0, true, Goal::Xp), Some(2));
        assert_eq!(go(&[], 0, true, Goal::Gold), Some(1));
        assert_eq!(go(&[], 0, true, Goal::Balanced), Some(2));
        assert_eq!(go(&[], 0, false, Goal::Xp), Some(0));
        assert_eq!(go(&[], 0, false, Goal::Balanced), Some(1));
        // Above 40 heroism gives nothing, so even the XP goal takes the key.
        assert_eq!(go(&[], 41, false, Goal::Xp), Some(1));
        // One key is enough.
        assert_eq!(go(&[Key], 0, false, Goal::Gold), Some(0));

        let chest = [e(Suitcase, 0), e(Dummy3, 3)];
        let x = |held: &[_]| trip(ToiletPaper, false, held, 5, 0);
        assert_eq!(best_encounter(&chest, &x(&[Key]), Goal::Gold), Some(0));
        assert_eq!(best_encounter(&chest, &x(&[Key]), Goal::Balanced), Some(0));
        assert_eq!(best_encounter(&chest, &x(&[]), Goal::Gold), Some(1));
    }

    #[test]
    fn reward_choice() {
        let r = |typ, amount| Reward { typ, amount };
        let list = [
            r(RewardType::Silver, 900),
            r(RewardType::XP, 5),
            r(RewardType::Mushrooms, 1),
        ];
        let play = |goal| Settings {
            goal,
            ..Settings::default()
        };
        assert_eq!(best_reward(&list, &play(Goal::Gold)), Some(2));
        assert_eq!(best_reward(&list[..2], &play(Goal::Xp)), Some(1));
        assert_eq!(best_reward(&list[..2], &play(Goal::Gold)), Some(0));
        assert_eq!(best_reward(&[], &play(Goal::Xp)), None);
        // The list in the settings beats the built-in taste.
        let mut silver_first = play(Goal::Gold);
        silver_first.expedition_loot.rotate_right(1);
        assert_eq!(best_reward(&list, &silver_first), Some(0));
    }

    /// Seen live: the only way on was a thing the library does not know, and the
    /// character did nothing in the tavern for the rest of the day.
    #[test]
    fn an_unknown_encounter_is_no_dead_end() {
        use ExpeditionThing::*;
        let on_floor = |encounters: serde_json::Value| {
            let mut v = serde_json::to_value(state()).unwrap();
            v["tavern"]["current_action"] = "Expedition".into();
            v["tavern"]["expeditions"]["active"] = serde_json::json!({
                "items": ["Key", "Unknown", "Prince", "FishingRod"],
                "target_thing": "Unknown", "target_current": 0,
                "target_amount": 1, "current_floor": 8, "heroism": 29,
                "floor_stage": 1, "rewards": [], "halftime_for_boss_id": 0,
                "boss": {"id": 91, "items": 0}, "encounters": encounters,
                "busy_until": null, "busy_since": null
            });
            serde_json::from_value::<GameState>(v).unwrap()
        };
        let gs = on_floor(serde_json::json!([{"typ": "Unknown", "heroism": 2}]));
        let next = |gs: &GameState, cfg: &Config| match decide(
            gs,
            cfg,
            &Memory::default(),
            Local::now(),
        ) {
            Decision::Do(a) => a.command,
            d => panic!("{d:?}"),
        };
        let mut by_list = cfg();
        by_list.play.expedition_by_list = true;
        for cfg in [cfg(), by_list] {
            assert_eq!(next(&gs, &cfg), Command::ExpeditionPickEncounter { pos: 0 });
        }
        // Not loaded yet.
        let gs = on_floor(serde_json::json!([]));
        assert_eq!(next(&gs, &cfg()), Command::Update);
        // Among known things it counts by its heroism.
        let e = |typ, heroism| ExpeditionEncounter { typ, heroism };
        let mut trip = Expedition::default();
        (trip.target_thing, trip.target_amount) = (Dragon, 9);
        let pick = |list: &[_]| best_encounter(list, &trip, Goal::Xp);
        assert_eq!(pick(&[e(Unknown, 2), e(Dragon, 0)]), Some(1));
        assert_eq!(pick(&[e(Unknown, 5), e(Cake, 1)]), Some(0));
    }

    #[test]
    fn a_resting_arena_does_not_hold_up_the_guard() {
        let (mut gs, mut mem, now) = (state(), Memory::default(), Local::now());
        gs.tavern.thirst_for_adventure_sec = 0;
        gs.character.level = 12;
        let guards = |mem: &Memory| {
            matches!(decide(&gs, &cfg(), mem, now),
                Decision::Do(a) if matches!(a.command, Command::StartWork { .. }))
        };
        assert!(!guards(&mem));
        mem.rest(Module::Arena, "too strong".into(), now);
        assert!(guards(&mem));
    }

    #[test]
    fn a_finished_expedition_counts_as_idle() {
        let mut gs = state();
        gs.tavern.current_action = CurrentAction::Expedition;
        assert_eq!(
            command(&gs, &Memory::default()),
            Some(Command::ExpeditionStart { pos: 0 })
        );
    }

    #[test]
    fn no_thirst_left_means_arena_then_work() {
        let now = Local::now();
        let mut gs = state();
        gs.tavern.thirst_for_adventure_sec = 0;
        let mut mem = Memory {
            scrapbook_asked: true,
            ..Memory::default()
        };
        // The arena module acts first.
        assert_eq!(command(&gs, &mem), None);
        // Arena is locked, so go to work.
        mem.arena_checked = Some(now);
        assert_eq!(command(&gs, &mem), None);
        gs.character.level = 12;
        assert_eq!(command(&gs, &mem), Some(Command::StartWork { hours: 1 }));
    }

    #[test]
    fn running_quest_uses_a_glass_only_for_long_waits() {
        let now = Local::now();
        let mut gs = state();
        let mut at = |secs| {
            gs.tavern.current_action = CurrentAction::Quest {
                quest_idx: 0,
                busy_until: now + Duration::seconds(secs),
            };
            decide(&gs, &cfg(), &Memory::default(), now)
        };
        assert!(matches!(at(30), Decision::WaitUntil(..)));
        let Decision::Do(a) = at(300) else { panic!() };
        assert_eq!(
            a.command,
            Command::FinishQuest {
                skip: Some(TimeSkip::Glass)
            }
        );
        let Decision::Do(a) = at(-5) else { panic!() };
        assert_eq!(a.command, Command::FinishQuest { skip: None });
    }

    #[test]
    fn switches_stop_new_trips_and_leave_running_ones_alone() {
        let now = Local::now();
        let mut cfg = cfg();
        cfg.play.expeditions = false;
        cfg.play.quests = false;
        cfg.play.arena = false;
        let mut gs = state();
        gs.character.level = 20;
        cfg.play.guard_hours = 4;
        let start = |gs: &GameState, cfg: &Config| decide(gs, cfg, &Memory::default(), now);
        assert_eq!(
            start(&gs, &cfg),
            act("City guard for 4 h", Command::StartWork { hours: 4 })
        );
        cfg.play.guard = false;
        assert!(matches!(start(&gs, &cfg), Decision::Nothing(_)));
        gs.tavern.current_action = CurrentAction::Quest {
            quest_idx: 0,
            busy_until: now - Duration::seconds(5),
        };
        assert!(matches!(start(&gs, &cfg), Decision::Nothing(_)));
        cfg.play.quests = true;
        assert!(matches!(start(&gs, &cfg), Decision::Do(_)));
    }

    #[test]
    fn the_last_hourglasses_stay() {
        let (mut gs, mut cfg, now) = (state(), cfg(), Local::now());
        gs.tavern.quicksand_glasses = 5;
        let until = now + Duration::seconds(300);
        assert!(glass_pays(&gs, &cfg, &Memory::default(), until, now));
        cfg.play.glass_reserve = 5;
        assert!(!glass_pays(&gs, &cfg, &Memory::default(), until, now));
        cfg.play.glass_reserve = 4;
        cfg.play.glass_min_secs = 300;
        assert!(!glass_pays(&gs, &cfg, &Memory::default(), until, now));
    }

    #[test]
    fn items_and_the_share_decide_between_quests() {
        let mut q = state().tavern.quests;
        let item = state()
            .character
            .equipment
            .0
            .values()
            .flatten()
            .next()
            .cloned();
        for (x, (xp, silver)) in q.iter_mut().zip([(100, 10), (10, 100), (1, 1)]) {
            (x.base_length, x.base_experience, x.base_silver) = (60, xp, silver);
            x.item = None;
        }
        q[2].item = item;
        let pick = |quest_xp_share, quest_items, free_slot| {
            let play = Settings {
                goal: Goal::Balanced,
                quest_xp_share,
                quest_items,
                ..Settings::default()
            };
            best_quest(&q, 6000, free_slot, &play, &[])
        };
        assert_eq!(
            (pick(80, false, true), pick(20, false, true)),
            (Some(0), Some(1))
        );
        // No room for the item means no quest with one.
        assert_eq!(
            (pick(80, true, true), pick(80, true, false)),
            (Some(2), Some(0))
        );
    }

    #[test]
    fn the_game_is_told_once_what_to_offer() {
        let mut gs = state();
        let mut cfg = cfg();
        let now = Local::now();
        let t = &mut gs.tavern;
        t.current_action = CurrentAction::Idle;
        t.expeditions.start = Some(now - Duration::hours(1));
        t.expeditions.end = Some(now + Duration::hours(1));
        t.questing_preference = ExpeditionSetting::PreferExpeditions;
        (t.thirst_for_adventure_sec, t.beer_drunk) = (6000, 0);
        cfg.play.tavern_prefer = Prefer::Quests;
        let change = Command::SetQuestsInsteadOfExpeditions {
            value: ExpeditionSetting::PreferQuests,
        };
        let step = |gs: &GameState, cfg: &Config| match idle(gs, cfg, &Memory::default(), now) {
            Decision::Do(a) => Some(a.command),
            _ => None,
        };
        assert_eq!(step(&gs, &cfg), Some(change.clone()));
        assert!(super::super::is_allowed(&change, &cfg));
        // Not if quests are off, or nothing would be played all day.
        cfg.play.quests = false;
        assert!(matches!(
            step(&gs, &cfg),
            Some(Command::ExpeditionStart { .. })
        ));
        cfg.play.quests = true;
        // The game refuses it once thirst was used, so nobody asks.
        gs.tavern.thirst_for_adventure_sec = 5900;
        assert_ne!(step(&gs, &cfg), Some(change.clone()));
        gs.tavern.thirst_for_adventure_sec = 6000;
        cfg.play.tavern_prefer = Prefer::Game;
        assert_ne!(step(&gs, &cfg), Some(change));
        // Nothing starts with the thirst the user keeps, nor on a day off.
        cfg.play.guard = false;
        assert!(step(&gs, &cfg).is_some());
        cfg.play.thirst_keep = 100;
        assert_eq!(step(&gs, &cfg), None);
        cfg.play.thirst_keep = 0;
        cfg.play.play_days.clear();
        assert_eq!(step(&gs, &cfg), None);
        // Says why nothing happens.
        cfg.play.play_days = crate::settings::WEEK.to_vec();
        cfg.play.expeditions = false;
        let why = format!("{:?}", idle(&gs, &cfg, &Memory::default(), now));
        assert!(why.contains("set to expeditions"), "{why}");
    }
}
