//! The daily and event tasks. Most of them get done by the other areas anyway.
//! This does what those never would: fights in the Hall of Fame, also without
//! weapon or armor, points of a certain attribute, purchases and dice. Live
//! so far: the wheel for coins, the dice, a purchase and wins with bare hands.
use super::{
    act, arena, blocks_fights, gold, nothing, timer_done, training, wheel, Decision, Memory,
};
use crate::{
    config::Config,
    settings::Settings,
    today::{self, Undressed},
};
use chrono::{DateTime, Local};
use sf_api::{
    command::{AttributeType, Command, DiceType, RollDicePrice, ShopType, TimeSkip},
    gamestate::dungeons::{DungeonProgress, LightDungeon},
    gamestate::{
        character::Class,
        items::{EquipmentSlot, Item, PlayerItemPosition},
        rewards::{RewardChest, Task, TaskType},
        tavern::{CurrentAction, Location},
        GameState,
    },
};

/// So many players are looked at for one fight.
const LOOKS: usize = 12;
/// Where in the Hall of Fame the easy opponents are, in percent of all pages.
const DOWN: [usize; 3] = [60, 80, 95];
/// Without weapon or armor only against the very last ones, and only if every
/// simulated fight or nearly every one is won.
const BOTTOM: [usize; 3] = [95, 98, 90];
const BOTTOM_FROM: u64 = 85;
const SURE: f64 = 99.0;
const PER_PAGE: usize = 51;
const FULL_THIRST_SECS: u32 = 6000;
const BEER_SECS: u32 = 1200;
/// Throws a day: two for each of the 20 games, and some to spare. Seen live: a
/// task may want ten games.
const DICE: u32 = 50;
/// Items taken off a day. Only a safeguard against going round in circles.
const MOVES: u32 = 150;

fn worth_it(chests: &[RewardChest; 3], points: u32) -> bool {
    chests.iter().any(|c| c.required_points > points)
}

/// Unfinished tasks. None if the points are already enough for every chest.
pub fn open(gs: &GameState, play: &Settings, now: DateTime<Local>) -> Vec<Task> {
    let mut list = Vec::new();
    if !play.tasks {
        return list;
    }
    let (daily, event) = (&gs.specials.tasks.daily, &gs.specials.tasks.event);
    if play.tasks_daily && worth_it(&daily.rewards, daily.earned_points()) {
        list.extend(daily.get_uncompleted().into_iter().copied());
    }
    let runs = event.start.is_some_and(|t| t <= now) && event.end.is_some_and(|t| t > now);
    if play.tasks_event && runs && worth_it(&event.rewards, event.earned_points()) {
        list.extend(event.get_uncompleted().into_iter().copied());
    }
    list
}

/// Whether the arena has to go on after its usual number of fights.
pub fn needs_arena(gs: &GameState, play: &Settings, now: DateTime<Local>) -> bool {
    let is = |t: &Task| t.typ == TaskType::WinFightsInArena;
    open(gs, play, now).iter().any(is)
}

/// Places a quest should lead to.
pub fn places(gs: &GameState, play: &Settings, now: DateTime<Local>) -> Vec<Location> {
    let place = |t: Task| match t.typ {
        TaskType::TravelTo(l) => Some(l),
        _ => None,
    };
    open(gs, play, now).into_iter().filter_map(place).collect()
}

/// What a fight has to be like to count.
#[derive(Debug, Clone, PartialEq)]
struct Need {
    /// These have to come off first.
    bare: Vec<EquipmentSlot>,
    /// All pieces that have to be off, also those that already are.
    pieces: usize,
    class: Option<Class>,
    /// The opponent has to be further up in the Hall of Fame.
    higher: bool,
}

fn worn(gs: &GameState, slot: EquipmentSlot) -> Option<&Item> {
    gs.character.equipment.0[slot].as_ref()
}

fn need(gs: &GameState, typ: TaskType, undressed: &[Undressed]) -> Option<Need> {
    use EquipmentSlot as S;
    let off = |f: &dyn Fn(S, &Item) -> bool| {
        let all = gs.character.equipment.0.iter();
        all.filter(|(s, i)| i.as_ref().is_some_and(|i| f(*s, i)))
            .map(|(s, _)| s)
            .collect::<Vec<_>>()
    };
    let (mut bare, mut class, mut higher) = (Vec::new(), None, false);
    let fits: Option<&dyn Fn(S, &Item) -> bool> = match typ {
        // An assassin has a second weapon in the place of the shield.
        TaskType::WinFightsBareHands => Some(&|_, i| i.typ.is_weapon()),
        TaskType::WinFightsNoChestplate => Some(&|s, _| s == S::BreastPlate),
        TaskType::WinFightsNoEpicsLegendaries => Some(&|_, i| i.is_epic()),
        TaskType::WinFightsNoGear => Some(&|_, _| true),
        _ => None,
    };
    let mut pieces = 0;
    if let Some(fits) = fits {
        bare = off(fits);
        let already = |u: &&Undressed| u.find(gs).is_some_and(|(_, i)| fits(u.slot, i));
        pieces = bare.len() + undressed.iter().filter(already).count();
    }
    match typ {
        TaskType::WinFightsInHoF | TaskType::WinFightsBackToBack => {}
        _ if fits.is_some() => {}
        TaskType::WinFightsAgainst(c) => class = Some(c),
        TaskType::FightHigherRankedPlayer | TaskType::GainHonorInHoF => higher = true,
        _ => return None,
    }
    Some(Need {
        bare,
        pieces,
        class,
        higher,
    })
}

/// So many places are needed to take the gear off for an open task.
pub fn room(gs: &GameState, play: &Settings, now: DateTime<Local>) -> usize {
    if !play.tasks || !play.tasks_gear {
        return 0;
    }
    let bare = |t: &Task| need(gs, t.typ, &[]).map_or(0, |n| n.bare.len());
    open(gs, play, now).iter().map(bare).max().unwrap_or(0)
}

fn is_free_to_attack(gs: &GameState, mem: &Memory, play: &Settings, need: &Need, i: usize) -> bool {
    let (c, p) = (&gs.character, &gs.hall_of_fames.players[i]);
    let ours = gs.guild.as_ref().map(|g| g.name.as_str());
    p.name != c.name
        && p.level <= u32::from(c.level)
        && need.class.is_none_or(|x| x == p.class)
        && (!need.higher || p.rank < c.rank)
        && (need.pieces == 0 || is_far_down(gs, p.rank))
        && !(p.guild.is_some() && p.guild.as_deref() == ours)
        && !play.spares(&p.name, p.guild.as_deref())
        && !mem.not_again.contains(&p.name)
        // The server would take digits for the id of someone else.
        && p.name.parse::<u32>().is_err()
}

fn is_far_down(gs: &GameState, rank: u32) -> bool {
    let all = u64::from(gs.hall_of_fames.players_total);
    all > 0 && u64::from(rank) * 100 >= all * BOTTOM_FROM
}

/// The next page to look for opponents on.
fn next_page(gs: &GameState, mem: &Memory, need: &Need) -> Option<usize> {
    let own = (gs.character.rank.max(1) as usize - 1) / PER_PAGE;
    let pages = (gs.hall_of_fames.players_total as usize).div_ceil(PER_PAGE);
    let seen = |p: &usize| !mem.task_pages.contains(p);
    if need.higher || pages == 0 {
        return [own, own.saturating_sub(1), own.saturating_sub(3)]
            .into_iter()
            .take(if need.higher { 3 } else { 1 })
            .find(seen);
    }
    // Someone at the bottom finds nobody weaker further up.
    let places = if need.pieces == 0 { DOWN } else { BOTTOM };
    let down = places.map(|percent| (pages * percent / 100).max(own));
    down.into_iter().map(|p| p.min(pages - 1)).find(seen)
}

/// The next step to a fight for this task. `Err` tells why there is none.
fn prepare(gs: &GameState, cfg: &Config, mem: &Memory, need: &Need) -> Result<Decision, String> {
    let (c, play) = (&gs.character, &cfg.play);
    let on: Vec<_> = need
        .bare
        .iter()
        .filter(|s| worn(gs, **s).is_some())
        .collect();
    if !need.bare.is_empty() && !play.tasks_gear {
        return Err("taking gear off is switched off".into());
    }
    if on.len() > c.inventory.count_free_slots() {
        return Err(format!(
            "the backpack needs {} free places to take the gear off",
            on.len()
        ));
    }
    let first = on.first().and_then(|slot| {
        let item = worn(gs, **slot)?;
        let command = Command::PlayerItemMove {
            from: (**slot).into(),
            to: c.inventory.free_slot()?.into(),
            item_ident: item.command_ident(),
        };
        Some((**slot, command))
    });
    let refused = |cmd: &Command| {
        mem.refused.iter().any(|r| {
            matches!((&r.command, cmd), (Command::PlayerItemMove { from: a, .. },
                Command::PlayerItemMove { from: b, .. }) if a == b)
        })
    };
    if first.as_ref().is_some_and(|(_, cmd)| refused(cmd)) {
        return Err("the server did not let the gear come off".into());
    }
    if first.is_some() && mem.today.times(today::MOVES) >= MOVES {
        return Err("the gear was taken off often enough today".into());
    }
    let mut least = f64::from(play.tasks_min_chance);
    if need.pieces > 0 {
        least = least.max(SURE);
    }
    if !mem.today.undressed.is_empty() {
        // The opponent is already chosen. The numbers of a simulation vary a
        // little, that must not end it.
        least -= 2.0;
    }
    let mut list: Vec<_> = (0..gs.hall_of_fames.players.len())
        .filter(|i| is_free_to_attack(gs, mem, play, need, *i))
        .collect();
    list.sort_by_key(|i| gs.hall_of_fames.players[*i].level);
    for i in list {
        let name = &gs.hall_of_fames.players[i].name;
        let Some(p) = gs.lookup.lookup_name(name) else {
            if mem.task_looks.contains(name) {
                continue;
            }
            if mem.task_looks.len() >= LOOKS {
                break;
            }
            return Ok(arena::look_at(name));
        };
        let chance = arena::chance_without(gs, p, &need.bare);
        if chance * 100.0 < least {
            continue;
        }
        return Ok(match first {
            Some((slot, command)) => act(format!("Take off {slot:?} for a task"), command),
            None => act(
                format!(
                    "Fight {} (level {}) for a task, {:.0}% chance",
                    p.name,
                    p.level,
                    chance * 100.0
                ),
                Command::Fight {
                    name: p.name.clone(),
                    use_mushroom: false,
                },
            ),
        });
    }
    if mem.task_looks.len() < LOOKS {
        if let Some(page) = next_page(gs, mem, need) {
            return Ok(act(
                format!(
                    "Look for opponents on page {} of the Hall of Fame",
                    page + 1
                ),
                Command::HallOfFamePage { page },
            ));
        }
    }
    Err("nobody weak enough for the task was found".into())
}

/// The next step to a fight for one of the tasks.
fn fight(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let play = &cfg.play;
    let mut needs: Vec<_> = open(gs, play, now)
        .iter()
        .filter_map(|t| need(gs, t.typ, &mem.today.undressed))
        .collect();
    if needs.is_empty() {
        return nothing("nothing to do for the open tasks right now");
    }
    if mem.today.times(today::TASK_FIGHT) >= play.tasks_fights.into() {
        return nothing("enough fights for tasks today");
    }
    if !play.may_fight(chrono::Timelike::hour(&now)) {
        return nothing("no arena fights at this hour");
    }
    if blocks_fights(gs) {
        return nothing("busy with a quest or the city guard");
    }
    let Some(timer) = gs.arena.next_free_fight else {
        return nothing("no arena timer, a fight might cost a mushroom");
    };
    if !timer_done(timer, now) {
        return Decision::WaitUntil(super::after_timer(timer), "arena timer".into());
    }
    if let Some(t) = mem.no_lookups_until.filter(|t| *t > now) {
        return Decision::WaitUntil(t, "the server wants a break from looking things up".into());
    }
    // No gear at all also counts as bare hands and as no epics. What is already
    // off counts too, or the bot would change to another task halfway. Class and
    // rank come next, because any win counts for the rest.
    needs.sort_by_key(|n| (std::cmp::Reverse(n.pieces), n.class.is_none() && !n.higher));
    let mut why = String::new();
    for n in &needs {
        match prepare(gs, cfg, mem, n) {
            Ok(d) => return d,
            Err(e) if why.is_empty() => why = e,
            Err(_) => {}
        }
    }
    Decision::Rest(why)
}

/// Puts back on what came off for a fight.
fn dress(gs: &GameState, list: &[Undressed]) -> Decision {
    for u in list {
        if let Some((pos, item)) = u.find(gs) {
            return act(
                format!("Put {:?} back on", u.slot),
                Command::Equip {
                    from_pos: pos,
                    to_slot: u.slot,
                    item_ident: item.command_ident(),
                },
            );
        }
    }
    nothing("everything is back on")
}

/// Points of an attribute, if all that are missing fit into the budget.
fn train(gs: &GameState, a: AttributeType, missing: u64, budget: u64) -> Option<Decision> {
    let c = &gs.character;
    let bought = c.attribute_times_bought[a];
    let missing = u32::try_from(missing).ok().filter(|n| *n <= 500)?;
    let all = (bought..bought + missing).map(training::cost).sum::<u64>();
    (all <= budget).then(|| {
        let increase_to = c.attribute_basis[a] + 1;
        let price = gold(training::cost(bought));
        act(
            format!("Train {a:?} to {increase_to} for a task, about {price}"),
            Command::IncreaseAttribute {
                attribute: a,
                increase_to,
            },
        )
    })
}

/// The cheapest offer. What is not needed is sold again by the backpack.
fn buy(
    gs: &GameState,
    shop: ShopType,
    fits: impl Fn(&Item) -> bool,
    missing: u64,
    budget: u64,
) -> Option<Decision> {
    let slot = gs.character.inventory.free_slot()?;
    let (shop_pos, item) = gs.shops[shop]
        .iter()
        .filter(|(_, i)| i.mushroom_price == 0 && i.price > 0 && fits(i))
        .min_by_key(|(_, i)| i.price)?;
    let price = u64::from(item.price);
    (price.saturating_mul(missing) <= budget).then(|| {
        act(
            format!("Buy {:?} for a task, {}", item.typ, gold(price)),
            Command::BuyShop {
                shop_pos,
                new_pos: slot.into(),
                item_ident: item.command_ident(),
            },
        )
    })
}

/// The dice to throw now: everything first, then keep the most frequent kind.
fn dice(gs: &GameState, mem: &Memory, now: DateTime<Local>) -> Option<Decision> {
    let game = &gs.tavern.dice_game;
    // The game opens with the pets and the tower (FAQ 16). Until then the
    // server answers "cannot roll yet".
    let tower = gs.dungeons.light[LightDungeon::Tower] != DungeonProgress::Locked;
    let opened = gs.pets.is_some() && tower;
    if !opened || mem.today.times(today::DICE) >= DICE {
        return None;
    }
    let throw = |dices, text: &str| {
        act(
            text,
            Command::RollDice {
                payment: RollDicePrice::Free,
                dices,
            },
        )
    };
    let count = |d: DiceType| game.current_dice.iter().filter(|x| **x == d).count();
    let best = game
        .current_dice
        .iter()
        .copied()
        .filter(|d| *d != DiceType::ReRoll)
        .max_by_key(|d| count(*d));
    let table: Result<[DiceType; 5], _> = game.current_dice.clone().try_into();
    // Seen live: before the first game the table is full of empty dice, and the
    // dice of the last game stay there when it is over. The next one has to wait.
    let ready = game.next_free.is_none_or(|t| timer_done(t, now));
    if let (Ok(mut table), Some(best), true) = (table, best, ready && !mem.dice_over) {
        for d in &mut table {
            if *d != best {
                *d = DiceType::ReRoll;
            }
        }
        let again = throw(table, "Throw the dice again for a task");
        if !matches!(&again, Decision::Do(a) if mem.refused(&a.command)) {
            return Some(again);
        }
    }
    // Seen live: without a wait the server sends 0, so there is no time.
    let free = game.remaining > 0 && ready;
    free.then(|| throw([DiceType::ReRoll; 5], "Throw the free dice for a task"))
}

/// The name of a purchase in the numbers of the day.
pub fn errand_key(cmd: &Command) -> Option<String> {
    match cmd {
        Command::IncreaseAttribute { attribute, .. } => Some(format!("task {attribute:?}")),
        Command::BuyShop { shop_pos, .. } => Some(format!("task {:?}", shop_pos.typ)),
        Command::BuyBeer => Some("task beer".into()),
        Command::RefreshShop { .. } => Some("task goods".into()),
        Command::FinishQuest { .. } => Some("task skip".into()),
        c if wheel::is_coin(c) || wheel::is_paid(c) => Some("task wheel".into()),
        _ => None,
    }
}

/// The wheel: first the free turn, then lucky coins, mushrooms last.
fn wheel_turn(
    gs: &GameState,
    cfg: &Config,
    mem: &Memory,
    now: DateTime<Local>,
) -> Option<Decision> {
    let fresh = mem.wheels.as_ref();
    let Some((_, list)) = fresh.filter(|(seen, _)| now - *seen < chrono::Duration::hours(3)) else {
        return Some(act("Look at the wheel", wheel::look()));
    };
    if let Some(kind) = wheel::next(list, now) {
        return Some(act("Free spin on the wheel", wheel::spin(kind)));
    }
    let normal = wheel::normal(list)?;
    if !(1..wheel::MAX_TURNS).contains(&normal.turns_today) {
        return None;
    }
    let coins = wheel::coin_spin(normal.kind);
    if gs.specials.wheel.lucky_coins >= wheel::COINS_PER_TURN && !mem.refused(&coins) {
        return Some(act("Spin the wheel for 10 lucky coins", coins));
    }
    let paid = cfg.purse.may_task();
    paid.then(|| {
        act(
            "Spin the wheel for a mushroom",
            wheel::paid_spin(normal.kind),
        )
    })
}

/// Everything without a fight.
fn errand(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Option<Decision> {
    let c = &gs.character;
    let free = c.silver.saturating_sub(cfg.play.silver_reserve);
    let budget = free / 100 * u64::from(cfg.play.tasks_spend_pct);
    let step = |t: &Task| {
        let missing = t.target.saturating_sub(t.current);
        match t.typ {
            TaskType::Upgrade(a) => train(gs, a, missing, budget),
            TaskType::UpgradeAnyAttribute => {
                let all = Settings::attributes(c.class);
                let a = all
                    .into_iter()
                    .min_by_key(|a| c.attribute_times_bought[*a])?;
                train(gs, a, missing, budget)
            }
            TaskType::BuyWeaponInWeaponsShop => {
                let weapon = |i: &Item| i.typ.is_weapon();
                buy(gs, ShopType::Weapon, weapon, missing, budget)
            }
            TaskType::BuyFromShop(shop) => buy(gs, shop, |_| true, missing, budget),
            TaskType::SpinWheelOfFortune => wheel_turn(gs, cfg, mem, now),
            TaskType::RequestNewGoods => cfg.purse.may_task().then(|| {
                let shop = ShopType::Magic;
                act(
                    format!("New offers in the {shop:?} shop"),
                    Command::RefreshShop { shop },
                )
            }),
            // Nobody can drink with a full bar of thirst.
            TaskType::DrinkBeer => {
                let t = &gs.tavern;
                let room = t.thirst_for_adventure_sec + BEER_SECS <= FULL_THIRST_SECS;
                (room && t.beer_drunk < t.beer_max && cfg.purse.may_task())
                    .then(|| act("Buy a beer", Command::BuyBeer))
            }
            TaskType::SkipQuest => {
                let waits = matches!(gs.tavern.current_action,
                    CurrentAction::Quest { busy_until, .. } if (busy_until - now).num_seconds() > 60);
                (waits && gs.tavern.mushroom_skip_allowed && cfg.purse.may_task()).then(|| {
                    act(
                        "Finish the quest with a mushroom",
                        Command::FinishQuest {
                            skip: Some(TimeSkip::Mushroom),
                        },
                    )
                })
            }
            TaskType::PlayGameOfDice => dice(gs, mem, now),
            _ => None,
        }
    };
    open(gs, &cfg.play, now)
        .iter()
        .filter_map(|t| match step(t)? {
            Decision::Do(a) => Some((t, a)),
            _ => None,
        })
        .find(|(t, a)| {
            // If the progress does not show up, the bot does not go on paying.
            let done = errand_key(&a.command).map_or(0, |key| mem.today.times(&key));
            u64::from(done) < t.target && !mem.refused(&a.command)
        })
        .map(|(_, a)| Decision::Do(a))
}

/// True if the command puts back on what this area took off.
pub fn puts_back(cmd: &Command, gs: &GameState, list: &[Undressed]) -> bool {
    matches!(cmd, Command::Equip { from_pos, to_slot, .. }
        if worn(gs, *to_slot).is_none()
            && list.iter().any(|u| u.slot == *to_slot
                && u.find(gs).is_some_and(|(pos, _)| pos == *from_pos)))
}

/// What this command takes off, to be written down before it is sent.
pub fn takes_off(cmd: &Command, gs: &GameState) -> Option<Undressed> {
    let Command::PlayerItemMove { from, .. } = cmd else {
        return None;
    };
    let mut all = gs.character.equipment.0.iter();
    let (slot, item) = all.find(|(s, _)| PlayerItemPosition::from(*s) == *from)?;
    Some(Undressed::new(slot, item.as_ref()?))
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let off = &mem.today.undressed;
    if !off.is_empty() {
        // On to the fight, or back into the clothes. Nothing in between.
        if !mem.hurry {
            if let Decision::Do(a) = fight(gs, cfg, mem, now) {
                let goes_on = matches!(
                    a.command,
                    Command::Fight { .. } | Command::PlayerItemMove { .. }
                );
                if goes_on {
                    return Decision::Do(a);
                }
            }
        }
        return dress(gs, off);
    }
    if let Some(d) = errand(gs, cfg, mem, now) {
        return d;
    }
    fight(gs, cfg, mem, now)
}

#[cfg(test)]
pub mod tests {
    use super::super::tests::state;
    use super::*;
    use chrono::Duration;
    use sf_api::gamestate::{
        items::ItemType,
        social::{HallOfFamePlayer, OtherPlayer},
    };

    pub fn cfg() -> Config {
        let mut cfg = super::super::tests::cfg();
        cfg.play.tasks = true;
        cfg
    }
    /// Only this task is open, and "weak" stands in the Hall of Fame.
    pub fn with_task(typ: TaskType, target: u64) -> GameState {
        let mut gs = state();
        let task = &mut gs.specials.tasks.daily.tasks[0];
        (task.typ, task.current, task.target) = (typ, 0, target);
        gs.specials.tasks.daily.tasks.truncate(1);
        gs.specials.tasks.daily.rewards[0].required_points = 1;
        gs.character.level = 20;
        gs.character.rank = 100;
        gs.character.silver = 100_000;
        gs.character.inventory.backpack.fill(None);
        gs.arena.next_free_fight = Some(Local::now() - Duration::minutes(5));
        gs.hall_of_fames.players_total = 5100;
        gs.hall_of_fames.players = vec![HallOfFamePlayer {
            rank: 5000,
            name: "weak".into(),
            guild: None,
            level: 1,
            honor: 1,
            class: Class::Mage,
            flag: None,
        }];
        gs
    }
    pub fn weak(gs: &GameState) -> OtherPlayer {
        OtherPlayer {
            player_id: 77,
            name: "weak".into(),
            level: 1,
            class: gs.character.class,
            ..OtherPlayer::default()
        }
    }
    fn know(gs: &mut GameState, p: &OtherPlayer) {
        let mut raw = serde_json::to_value(&gs.lookup).unwrap();
        raw["players"]["77"] = serde_json::to_value(p).unwrap();
        raw["name_to_id"]["weak"] = 77.into();
        gs.lookup = serde_json::from_value(raw).unwrap();
    }
    fn command(gs: &GameState, cfg: &Config, mem: &Memory) -> Option<Command> {
        match decide(gs, cfg, mem, Local::now()) {
            Decision::Do(a) => {
                assert!(super::super::is_allowed(&a.command, cfg), "{a:?}");
                Some(a.command)
            }
            _ => None,
        }
    }

    #[test]
    fn looks_first_then_takes_the_weapon_off() {
        let (cfg, mem) = (cfg(), Memory::default());
        let mut gs = with_task(TaskType::WinFightsBareHands, 1);
        let look = Command::ViewPlayer {
            ident: "weak".into(),
        };
        assert_eq!(command(&gs, &cfg, &mem), Some(look));
        let p = weak(&gs);
        know(&mut gs, &p);
        let next = command(&gs, &cfg, &mem).unwrap();
        let u = takes_off(&next, &gs).unwrap();
        assert_eq!(u.slot, EquipmentSlot::Weapon);

        // Not without the switch, the room or a free fight.
        let mut other = cfg.clone();
        other.play.tasks_gear = false;
        assert_eq!(command(&gs, &other, &mem), None);
        let mut full = gs.clone();
        full.character.inventory.backpack = vec![gs.character.equipment.0[u.slot].clone(); 5];
        assert_eq!(command(&full, &cfg, &mem), None);
        let mut early = gs.clone();
        early.arena.next_free_fight = Some(Local::now() + Duration::minutes(5));
        assert_eq!(command(&early, &cfg, &mem), None);

        // Undressed: the fight, and the weapon again as soon as that is over.
        let mut mem = Memory::default();
        mem.today.undressed = vec![u];
        let item = gs.character.equipment.0[EquipmentSlot::Weapon].take();
        gs.character.inventory.backpack[3] = item;
        assert!(
            matches!(command(&gs, &cfg, &mem), Some(Command::Fight { name, use_mushroom: false }) if name == "weak")
        );
        gs.arena.next_free_fight = Some(Local::now() + Duration::minutes(10));
        let back = command(&gs, &cfg, &mem).unwrap();
        assert!(puts_back(&back, &gs, &mem.today.undressed), "{back:?}");
        assert!(!puts_back(&back, &gs, &[]));
        // Also at once if the bot has to stop.
        gs.arena.next_free_fight = Some(Local::now() - Duration::minutes(10));
        mem.hurry = true;
        assert_eq!(command(&gs, &cfg, &mem), Some(back));
    }

    /// Seen live: with one epic left the bot took the weapon off and fought for
    /// the other task.
    #[test]
    fn stays_with_the_task_it_undresses_for() {
        let (cfg, mut mem) = (cfg(), Memory::default());
        let mut gs = with_task(TaskType::WinFightsNoEpicsLegendaries, 5);
        let tasks = &mut gs.specials.tasks.daily.tasks;
        let bare_hands = Task {
            typ: TaskType::WinFightsBareHands,
            ..tasks[0]
        };
        tasks.insert(0, bare_hands);
        let gear = &mut gs.character.equipment.0;
        let weapon = gear[EquipmentSlot::Weapon].clone().unwrap();
        for item in gear.values_mut().flatten() {
            item.model_id = 1;
        }
        for (n, slot) in [EquipmentSlot::Hat, EquipmentSlot::Ring, EquipmentSlot::Belt]
            .into_iter()
            .enumerate()
        {
            let mut item = weapon.clone();
            item.typ = ItemType::Ring;
            item.model_id = 50 + n as u16;
            gear[slot] = Some(item);
        }
        gs.character.inventory.backpack = vec![None; 5];
        let p = weak(&gs);
        know(&mut gs, &p);
        for bag in 0..3 {
            let next = command(&gs, &cfg, &mem).unwrap();
            let u = takes_off(&next, &gs).unwrap();
            assert_ne!(u.slot, EquipmentSlot::Weapon);
            gs.character.inventory.backpack[bag] = gs.character.equipment.0[u.slot].take();
            mem.today.undressed.push(u);
        }
        let next = command(&gs, &cfg, &mem);
        assert!(matches!(next, Some(Command::Fight { .. })), "{next:?}");
    }

    #[test]
    fn strong_opponents_keep_the_gear_on() {
        let (cfg, mut mem) = (cfg(), Memory::default());
        let mut gs = with_task(TaskType::WinFightsNoGear, 1);
        let mut p = weak(&gs);
        p.level = 20;
        for a in p.attribute_basis.values_mut() {
            *a = 10_000;
        }
        know(&mut gs, &p);
        // Only at the very end of the list, then a rest.
        for page in [95, 98, 90] {
            assert_eq!(
                command(&gs, &cfg, &mem),
                Some(Command::HallOfFamePage { page })
            );
            mem.task_pages.push(page);
        }
        assert!(matches!(
            decide(&gs, &cfg, &mem, Local::now()),
            Decision::Rest(_)
        ));
    }

    #[test]
    fn a_task_can_ask_for_a_class_or_a_higher_rank() {
        let (cfg, mem) = (cfg(), Memory::default());
        let looks = |typ| {
            let gs = with_task(typ, 1);
            matches!(command(&gs, &cfg, &mem), Some(Command::ViewPlayer { .. }))
        };
        assert!(looks(TaskType::WinFightsInHoF));
        assert!(looks(TaskType::WinFightsAgainst(Class::Mage)));
        assert!(!looks(TaskType::WinFightsAgainst(Class::Bard)));
        // "weak" is on rank 5000, the character on 100.
        assert!(!looks(TaskType::FightHigherRankedPlayer));
    }

    #[test]
    fn errands_stay_within_the_budget() {
        let (mut cfg, mem) = (cfg(), Memory::default());
        (cfg.play.silver_reserve, cfg.play.tasks_spend_pct) = (0, 10);
        let mut gs = with_task(TaskType::Upgrade(AttributeType::Strength), 5);
        assert!(matches!(
            command(&gs, &cfg, &mem),
            Some(Command::IncreaseAttribute {
                attribute: AttributeType::Strength,
                ..
            })
        ));
        // The server did not count them, so it ends here.
        let mut paid = Memory::default();
        paid.today.done.insert("task Strength".into(), 5);
        assert_eq!(command(&gs, &cfg, &paid), None);
        gs.character.attribute_times_bought[AttributeType::Strength] = 300;
        assert_eq!(command(&gs, &cfg, &mem), None);
        let mut gs = with_task(TaskType::BuyWeaponInWeaponsShop, 1);
        let mut item = gs.character.equipment.0[EquipmentSlot::Weapon]
            .clone()
            .unwrap();
        (item.price, item.mushroom_price) = (500, 0);
        gs.shops[ShopType::Weapon].items[0] = item;
        assert!(matches!(
            command(&gs, &cfg, &mem),
            Some(Command::BuyShop { .. })
        ));
        gs.character.silver = 1000;
        assert!(command(&gs, &cfg, &mem).is_none());
    }

    /// Without weapon or armor nobody near the own rank will do, however weak.
    #[test]
    fn undressed_only_against_the_very_last() {
        let (cfg, mem) = (cfg(), Memory::default());
        for (typ, near) in [
            (TaskType::WinFightsBareHands, false),
            (TaskType::WinFightsInHoF, true),
        ] {
            let mut gs = with_task(typ, 1);
            gs.hall_of_fames.players[0].rank = 3000;
            let looks = matches!(command(&gs, &cfg, &mem), Some(Command::ViewPlayer { .. }));
            assert_eq!(looks, near, "{typ:?}");
        }
    }

    #[test]
    fn mushrooms_only_with_permission() {
        let mem = Memory::default();
        for (typ, want) in [
            (
                TaskType::RequestNewGoods,
                Command::RefreshShop {
                    shop: ShopType::Magic,
                },
            ),
            (TaskType::DrinkBeer, Command::BuyBeer),
        ] {
            let mut gs = with_task(typ, 1);
            gs.character.mushrooms = 100;
            gs.tavern.beer_max = 10;
            gs.tavern.thirst_for_adventure_sec = 1000;
            let with = |n| {
                let mut cfg = cfg();
                cfg.mushrooms.task_mushrooms = n;
                command(&gs, &cfg.for_now(&mem.today, &gs), &mem)
            };
            assert_eq!(with(0), None);
            assert_eq!(with(1), Some(want));
        }
    }

    #[test]
    fn the_wheel_takes_the_free_turn_then_coins_then_mushrooms() {
        let mut gs = with_task(TaskType::SpinWheelOfFortune, 5);
        gs.character.mushrooms = 100;
        let now = Local::now();
        let turn = |gs: &GameState, turns_today, mushrooms| {
            let mut cfg = cfg();
            cfg.mushrooms.task_mushrooms = mushrooms;
            let mem = Memory {
                wheels: Some((
                    now,
                    vec![wheel::Wheel {
                        kind: 0,
                        turns_today,
                        next_free: Some(now - Duration::hours(1)),
                    }],
                )),
                ..Memory::default()
            };
            command(gs, &cfg.for_now(&mem.today, gs), &mem)
        };
        assert_eq!(
            command(&gs, &cfg(), &Memory::default()),
            Some(wheel::look())
        );
        gs.specials.wheel.lucky_coins = 10;
        assert_eq!(turn(&gs, 0, 5), Some(wheel::spin(0)));
        assert_eq!(turn(&gs, 1, 5), Some(wheel::coin_spin(0)));
        gs.specials.wheel.lucky_coins = 9;
        assert_eq!(turn(&gs, 1, 5), Some(wheel::paid_spin(0)));
        assert_eq!(turn(&gs, 1, 0), None);
        assert_eq!(turn(&gs, 20, 5), None);
    }

    #[test]
    fn dice_keep_the_most_frequent_kind() {
        use DiceType::*;
        let (cfg, mem) = (cfg(), Memory::default());
        let mut gs = with_task(TaskType::PlayGameOfDice, 1);
        let roll = |dices| {
            Some(Command::RollDice {
                payment: RollDicePrice::Free,
                dices,
            })
        };
        gs.tavern.dice_game.remaining = 0;
        assert_eq!(command(&gs, &cfg, &mem), None);
        gs.tavern.dice_game.remaining = 20;
        gs.tavern.dice_game.next_free = None;
        gs.tavern.dice_game.current_dice = vec![ReRoll; 5];
        gs.dungeons.light[LightDungeon::Tower] = DungeonProgress::Locked;
        assert_eq!(command(&gs, &cfg, &mem), None);
        gs.dungeons.light[LightDungeon::Tower] = DungeonProgress::Open { finished: 0 };
        gs.pets = None;
        assert_eq!(command(&gs, &cfg, &mem), None);
        gs.pets = Some(Default::default());
        assert_eq!(command(&gs, &cfg, &mem), roll([ReRoll; 5]));
        gs.tavern.dice_game.next_free = Some(Local::now() + Duration::minutes(5));
        assert_eq!(command(&gs, &cfg, &mem), None);
        gs.tavern.dice_game.next_free = Some(Local::now() - Duration::minutes(1));
        assert_eq!(command(&gs, &cfg, &mem), roll([ReRoll; 5]));
        gs.tavern.dice_game.current_dice = vec![Wood, Silver, Wood, Souls, Stone];
        let keep = roll([Wood, ReRoll, Wood, ReRoll, ReRoll]);
        assert_eq!(command(&gs, &cfg, &mem), keep);
        // The old dice of a finished game are no reason to throw again.
        let over = Memory {
            dice_over: true,
            ..Memory::default()
        };
        assert_eq!(command(&gs, &cfg, &over), roll([ReRoll; 5]));
        gs.tavern.dice_game.next_free = Some(Local::now() + Duration::minutes(59));
        assert_eq!(command(&gs, &cfg, &over), None);
        assert_eq!(command(&gs, &cfg, &mem), None);
        gs.tavern.dice_game.next_free = Some(Local::now() - Duration::minutes(1));
        // Seen live: the eighth of ten games lay on the table and nobody went on.
        let mut mem = Memory::default();
        mem.today.done.insert(today::DICE.into(), 15);
        assert_eq!(command(&gs, &cfg, &mem), keep);
        mem.today.done.insert(today::DICE.into(), DICE);
        assert_eq!(command(&gs, &cfg, &mem), None);
    }

    #[test]
    fn enough_points_for_every_chest_end_the_work() {
        let mut gs = with_task(TaskType::WinFightsInHoF, 1);
        let play = cfg().play;
        assert_eq!(open(&gs, &play, Local::now()).len(), 1);
        for chest in &mut gs.specials.tasks.daily.rewards {
            chest.required_points = 0;
        }
        assert!(open(&gs, &play, Local::now()).is_empty());
    }
}
