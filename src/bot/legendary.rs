//! Legendary Dungeon. The planner looks at the current state and names the next
//! move, `decide` turns that into a step for the bot. The first five floors were played live.
use super::{act, nothing, runs::Learned, Decision, Memory};
use crate::{config::Config, settings::DungeonStyle};
use chrono::{DateTime, Duration, Local};
use sf_api::{
    command::Command,
    gamestate::{
        character::Class,
        items::{BagPosition, Item},
        legendary_dungeon::*,
        GameState,
    },
};
use std::collections::BTreeMap;

/// Optional rooms that cost HP are only used above this share.
const HIGH_HP: f64 = 0.70;
/// No chest is worth a life that ends a day of playing.
const CHEST_HP: f64 = 0.10;
/// The wishing well costs gold. Skip it while we are poor.
const MIN_SILVER_FOR_WELL: u64 = 1_000;
/// From zero to full life, the same as in sf-api.
pub const HEALING: Duration = Duration::hours(24);
/// From the publisher's FAQ (57-legendary-dungeon). The game state itself does
/// not contain a requirement.
pub const MIN_LEVEL: u16 = 50;

#[derive(Debug, PartialEq)]
pub enum Move {
    /// Exactly one command would be sent.
    Send(Command),
    /// Nothing to do until later (healing). Never skipped with mushrooms.
    Wait,
    /// Unknown or finished. A human has to look at it.
    Stop,
}

#[derive(Debug, PartialEq)]
pub struct Plan {
    pub next: Move,
    pub reason: String,
}

/// Facts from outside the dungeon that the planner needs.
pub struct Ctx {
    pub class: Class,
    pub level: u16,
    pub theme: Option<LegendaryDungeonEventTheme>,
    /// New runs may start. They end a day before the event closes.
    pub new_runs: bool,
    pub silver: u64,
    pub free_slot: Option<BagPosition>,
    /// Below this HP share the bot avoids fights and traps.
    pub low_hp: f64,
    /// Added to the score of a door, from earlier runs.
    pub bonus: BTreeMap<String, i32>,
}
impl Ctx {
    pub fn new(gs: &GameState, cfg: &Config, learned: Option<&Learned>) -> Self {
        let c = &gs.character;
        let learned = learned.filter(|_| cfg.play.legendary_style == DungeonStyle::Stats);
        let flee = learned.and_then(|l| l.flee);
        Self {
            class: c.class,
            level: c.level,
            theme: gs.legendary_dungeon.theme,
            new_runs: gs.legendary_dungeon.end.is_some_and(|t| t > Local::now()),
            silver: c.silver,
            free_slot: c.inventory.free_slot(),
            low_hp: f64::from(flee.unwrap_or(cfg.play.legendary_min_hp)) / 100.0,
            bonus: learned.map(|l| l.doors.clone()).unwrap_or_default(),
        }
    }
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    use LegendaryDungeonStatus as S;
    let ctx = Ctx::new(gs, cfg, mem.learned.as_ref());
    let status = with_ambush(gs.legendary_dungeon.status(), mem.ambush);
    let plan = plan(&status, &ctx);
    match plan.next {
        Move::Send(command) if mem.no_effect.contains(&command) => {
            match other_way(&status, &mem.no_effect) {
                Some(other) => act(
                    format!("No effect, try something else: {}", plan.reason),
                    other,
                ),
                None => Decision::Halt(format!("Nothing helps in this room: {}", plan.reason)),
            }
        }
        Move::Send(command) => act(plan.reason, command),
        Move::Wait => {
            let healed = match status {
                S::Healing { started, .. } => started + HEALING,
                _ => now,
            };
            Decision::WaitUntil(healed.max(now + Duration::minutes(1)), plan.reason)
        }
        Move::Stop => match status {
            S::PickGem { .. } => unknown_gems(mem, now),
            S::Unavailable | S::Ended(_) | S::NotEntered(_) | S::TakeItem { .. } => {
                nothing(plan.reason)
            }
            _ => Decision::Halt(plan.reason),
        },
    }
}

/// The value 23 of `iadungeon`, which the library skips. Seen live: a skeleton
/// was used, -5001 stood there, the server ignored "collect" and "continue" and
/// only took "escape".
pub fn ambush(raw: &str) -> Option<u16> {
    let value: i64 = raw.split('/').nth(23)?.trim().parse().ok()?;
    u16::try_from(value.checked_neg()?).ok().filter(|m| *m > 0)
}
/// A monster that came out of something is played like one that was there before.
fn with_ambush(
    status: LegendaryDungeonStatus<'_>,
    ambush: Option<u16>,
) -> LegendaryDungeonStatus<'_> {
    match (status, ambush) {
        (
            LegendaryDungeonStatus::Room {
                dungeon,
                status: RoomStatus::Interacted,
                encounter,
                typ: typ @ (RoomType::Generic | RoomType::Encounter),
            },
            Some(id),
        ) if !matches!(encounter, RoomEncounter::Monster(_)) => LegendaryDungeonStatus::Room {
            dungeon,
            status: RoomStatus::Entered,
            encounter: RoomEncounter::Monster(id),
            typ,
        },
        (status, _) => status,
    }
}

/// The next thing to try in a room where the planned step changed nothing. The
/// server ignores what does not fit. A fight may cost the run, so it comes last.
fn other_way(status: &LegendaryDungeonStatus<'_>, tried: &[Command]) -> Option<Command> {
    use Command as C;
    let LegendaryDungeonStatus::Room { typ, encounter, .. } = status else {
        return None;
    };
    // Leaving a flooded room is deadly.
    if *typ == RoomType::FloodedRoom {
        return None;
    }
    let fight = matches!(encounter, RoomEncounter::Monster(_));
    [
        C::LegendaryDungeonForcedContinue,
        C::LegendaryDungeonMonsterCollectKey,
        C::LegendaryDungeonMonsterEscape,
        C::LegendaryDungeonEncounterLeave,
        C::LegendaryDungeonRoomLeave,
    ]
    .into_iter()
    .chain(fight.then_some(C::LegendaryDungeonMonsterFight))
    .find(|c| !tried.contains(c))
}

const PICK_GEM: &str = "IADungeonSelectSoulStone";
/// Picks a gem by its number, for those without a name in the library.
fn gem(number: u32) -> Command {
    Command::Custom {
        cmd_name: PICK_GEM.into(),
        arguments: vec![number.to_string()],
    }
}
pub fn is_gem(cmd: &Command) -> bool {
    matches!(cmd, Command::Custom { cmd_name, arguments } if cmd_name == PICK_GEM
        && matches!(arguments.as_slice(), [n] if n.parse::<u32>().is_ok_and(|n| n > 0)))
}
/// The numbers of the gems on offer in `iadungeonsoulstones`: six values per
/// gem, the first three are those we own.
pub fn gem_offers(raw: &str) -> Vec<u32> {
    let all: Vec<i64> = raw
        .split('/')
        .map(|v| v.trim().parse().unwrap_or(0))
        .collect();
    let types = all.as_chunks::<6>().0.iter().skip(3).map(|gem| gem[0]);
    types
        .filter_map(|t| u32::try_from(t).ok().filter(|t| *t > 0))
        .collect()
}

/// A boss is beaten, but no gem with a name is there. Reported by a user, and
/// another bot (Dejwwik/SFgame_bot) goes on without a gem then.
fn unknown_gems(mem: &Memory, now: DateTime<Local>) -> Decision {
    let asked = mem.asked.get(&super::Module::Legendary);
    if let Some(number) = mem.gem_offers.first() {
        act(format!("Take the unknown gem {number}"), gem(*number))
    } else if asked.is_some_and(|t| now - *t < Duration::minutes(5)) {
        act(
            "No gem on offer, go on",
            Command::LegendaryDungeonForcedContinue,
        )
    } else {
        act("Ask again for the gems", Command::Update)
    }
}

fn send(cmd: Command, reason: impl Into<String>) -> Plan {
    Plan {
        next: Move::Send(cmd),
        reason: reason.into(),
    }
}
fn stop(reason: impl Into<String>) -> Plan {
    Plan {
        next: Move::Stop,
        reason: reason.into(),
    }
}

fn hp_share(d: &LegendaryDungeon) -> f64 {
    if d.max_hp <= 0 {
        return 0.0;
    }
    d.current_hp as f64 / d.max_hp as f64
}

fn has_blessing(d: &LegendaryDungeon, typ: DungeonEffectType) -> bool {
    d.blessings
        .iter()
        .flatten()
        .any(|b| b.typ == typ && b.remaining_uses > 0)
}
fn has_curse(d: &LegendaryDungeon, typ: DungeonEffectType) -> bool {
    d.curses
        .iter()
        .flatten()
        .any(|c| c.typ == typ && c.remaining_uses > 0)
}

pub fn plan(status: &LegendaryDungeonStatus<'_>, ctx: &Ctx) -> Plan {
    use LegendaryDungeonStatus as S;
    match status {
        S::Unavailable => stop("The event is not open"),
        // The library takes this for the end of the event, but it is the end of a
        // run. From the publisher's FAQ (57): whoever beats the boss on floor 100
        // may enter again for free.
        S::Ended(_) => match ctx.theme.filter(|_| ctx.new_runs) {
            Some(theme) => send(
                Command::LegendaryDungeonEnter { theme },
                "The run is finished, start a new one",
            ),
            None => stop("The run is finished"),
        },
        S::Unknown => stop("Unknown dungeon stage"),
        S::NotEntered(_) if ctx.level < MIN_LEVEL => stop(format!(
            "Level {} is below {MIN_LEVEL} (required per official FAQ)",
            ctx.level
        )),
        S::NotEntered(_) if !ctx.new_runs => stop("The time for new runs is over"),
        S::NotEntered(theme) => send(
            Command::LegendaryDungeonEnter { theme: *theme },
            "Event is open and no run is active",
        ),
        S::Healing {
            current_health_percent,
            ..
        } => {
            if *current_health_percent >= 100 {
                // Another bot (Dejwwik/SFgame_bot) continues like this. Not
                // tested by us.
                match ctx.theme {
                    Some(theme) => send(
                        Command::LegendaryDungeonEnter { theme },
                        "Healed, go on with the run",
                    ),
                    None => stop("Healed, but the event theme is unknown"),
                }
            } else {
                Plan {
                    next: Move::Wait,
                    reason: format!("Healing, {current_health_percent}% so far"),
                }
            }
        }
        S::TakeItem { items, .. } => plan_item(items, ctx),
        S::PickGem { available_gems, .. } => plan_gem(available_gems),
        S::DoorSelect { dungeon, doors } => plan_door(dungeon, doors, ctx),
        S::Room {
            dungeon,
            status,
            encounter,
            typ,
        } => plan_room(dungeon, *status, *encounter, *typ, ctx),
    }
}

fn plan_item(items: &[Item], ctx: &Ctx) -> Plan {
    let Some(slot) = ctx.free_slot else {
        return stop("An item is waiting but the backpack is full");
    };
    let best = items.iter().enumerate().max_by_key(|(_, i)| {
        (
            i.is_legendary(),
            i.can_be_used_by(ctx.class),
            i.is_epic(),
            i.price,
        )
    });
    let Some((item_idx, item)) = best else {
        return stop("No item to take");
    };
    if item.price == u32::MAX {
        return stop("The waiting item could not be read");
    }
    send(
        Command::LegendaryDungeonTakeItem {
            item_idx,
            inventory_to: slot.into(),
            item_ident: item.command_ident(),
        },
        format!("Take the best of {} item(s)", items.len()),
    )
}

fn plan_gem(gems: &[GemOfFate]) -> Plan {
    let best = gems
        .iter()
        .filter(|g| g.typ != GemOfFateType::Unknown)
        .max_by_key(|g| gem_score(g));
    match best {
        Some(g) => send(
            Command::LegendaryDungeonPickGem { gem_type: g.typ },
            format!("Gem score {}", gem_score(g)),
        ),
        None => stop("No known gem on offer"),
    }
}

/// How much an effect matters, regardless of its direction.
fn effect_weight(e: GemOfFateEffect) -> i32 {
    use GemOfFateEffect::*;
    match e {
        DamageFromMonsters => 10,
        HealingFromBlessings | ChanceOfKeys => 7,
        ChanceOfBlessingAfterFight | ChanceOfCurseAfterFight => 6,
        DamageFromTraps | DurationOfBlessings | DurationOfCurses => 5,
        BlessingsInBarrelsChestsCorpses | ChanceOfStrongerCurses => 4,
        EscapeChance | DamageFromEscape | BlessingOrCurseAfterRevive => 3,
        ChanceOfBlessingsInBarrels | ChanceOfBetterBlessingsInBarrels => 2,
        ChanceOfKeyAfterEscape | ChanceOfCurseAfterEscape => 2,
        // We avoid these doors and chests anyway.
        DamageFromSacDoors | DamageFromChests => 1,
        Unknown => 0,
    }
}

fn gem_score(g: &GemOfFate) -> i32 {
    use GemOfFateSpecialDisadvantage::*;
    let plus = g.advantage.map_or(0, effect_weight);
    let minus = match g.disadvantage {
        Some(GemOfFateEffect::Unknown) => 8,
        Some(e) => effect_weight(e),
        None => 0,
    };
    let special = match g.disadvantage_effect {
        None => 0,
        Some(WeakerMonstersSpawn | FewerSacDoors | FewerCursedDoors) => -2,
        Some(ChanceOfUnlockedDoors | FewerMysteriousRooms) => 0,
        Some(MoreSacDoors | MoreCursedDoors | MoreMysteriousRooms) => 3,
        Some(ChanceOfEpicDoors | ChanceOfDoubleLockedDoor) => 3,
        Some(SacChestsSpawnBehindClosedDoors) => 4,
        Some(CursedChestsSpawnBehindClosedDoors) => 4,
        Some(MoreTrapsSpawn | AlwaysOneLock) => 6,
        Some(AlwaysOneTrap | TrapsInflictCurse | NoMoreEpicChests) => 8,
        Some(StrongerMonstersSpawn | MonstersBehindDoors) => 10,
        Some(Unknown) => 8,
    };
    plus - minus - special
}

fn key_cost(d: &LegendaryDungeon, typ: DoorType) -> u32 {
    let base = match typ {
        DoorType::LockedDoor | DoorType::EpicDoor => 1,
        DoorType::DoubleLockedDoor => 2,
        _ => return 0,
    };
    if has_blessing(d, DungeonEffectType::LockPick) {
        0
    } else if has_curse(d, DungeonEffectType::HardLock) {
        base * 2
    } else {
        base
    }
}

/// `None` means the door must not or cannot be taken.
fn door_score(d: &LegendaryDungeon, door: &Door, low_hp: f64) -> Option<i32> {
    use DoorType::*;
    if key_cost(d, door.typ) > d.keys {
        return None;
    }
    let low = hp_share(d) < low_hp;
    let mut score = match door.typ {
        Blocked | Unknown => return None,
        EpicDoor => 100,
        BlessingDoor => 90,
        DoubleLockedDoor => 75,
        GoldenDoor => 70,
        LockedDoor => 60,
        KeyMasterShop if d.keys > 0 => 60,
        TrialRoomExit => 55,
        OpenDoor => 50,
        Boss1 | Boss2 => 45,
        MysteryDoor => 40,
        Monster1 => 35,
        Monster2 => 30,
        Monster3 => 25,
        KeyMasterShop => 30,
        Wheel => 25,
        TrialRoom1 | TrialRoom2 | TrialRoom3 | TrialRoom4 | TrialRoom5 => 20,
        SacrificialDoor => 10,
        // These eat resources the player may want to keep.
        Wood | Stone | Souls | Metal | Arcane | QuicksandGlasses => 5,
        CursedDoor => 0,
    };
    if low {
        score -= match door.typ {
            SacrificialDoor => 80,
            Monster1 | Monster2 | Monster3 | Boss1 | Boss2 => 40,
            MysteryDoor | CursedDoor => 15,
            _ => 0,
        };
    }
    if door.trap.is_some() && !has_blessing(d, DungeonEffectType::DisarmTraps) {
        score -= if low { 60 } else { 30 };
    }
    Some(score)
}

fn plan_door(d: &LegendaryDungeon, doors: &[Door; 2], ctx: &Ctx) -> Plan {
    let scores = [0, 1].map(|i| {
        let typ = doors[i].typ;
        let bonus = ctx.bonus.get(&format!("{typ:?}")).copied().unwrap_or(0);
        door_score(d, &doors[i], ctx.low_hp).map(|s| s + bonus)
    });
    let pos = match scores {
        [None, None] => {
            return stop(format!("No usable door: {doors:?}, keys {}", d.keys));
        }
        // Ties go to the left door.
        [l, r] => usize::from(r > l),
    };
    send(
        Command::LegendaryDungeonPickDoor {
            pos,
            typ: doors[pos].typ,
        },
        format!(
            "Left {:?} trap {:?} score {:?}, right {:?} trap {:?} score {:?}",
            doors[0].typ, doors[0].trap, scores[0], doors[1].typ, doors[1].trap, scores[1],
        ),
    )
}

fn plan_room(
    d: &LegendaryDungeon,
    status: RoomStatus,
    encounter: RoomEncounter,
    typ: RoomType,
    ctx: &Ctx,
) -> Plan {
    // Leaving a flooded room means death, so this comes before everything.
    if typ == RoomType::FloodedRoom && status != RoomStatus::Finished {
        return send(
            Command::LegendaryDungeonRoomInteract,
            "Flooded room: get out, never 'leave' (that drowns us)",
        );
    }
    match status {
        RoomStatus::Finished => send(Command::LegendaryDungeonForcedContinue, "Room is done"),
        // Seen live: after a crate the server ignores `ForcedContinue`. Despite
        // its name this command ends every used room, not only fights.
        RoomStatus::Interacted => send(
            Command::LegendaryDungeonMonsterCollectKey,
            "Collect what is left in the room",
        ),
        // The same bot does this in every room but the one with the gems.
        RoomStatus::Special => send(
            Command::LegendaryDungeonForcedContinue,
            format!("Special stage in {typ:?}, go on"),
        ),
        RoomStatus::Entered => plan_entered(d, encounter, typ, ctx),
    }
}

fn plan_entered(d: &LegendaryDungeon, encounter: RoomEncounter, typ: RoomType, ctx: &Ctx) -> Plan {
    use RoomType::*;
    let hp = hp_share(d);
    let interact = |why: &str| send(Command::LegendaryDungeonRoomInteract, why);
    let leave = |why: &str| send(Command::LegendaryDungeonRoomLeave, why);

    match typ {
        Generic | Encounter | BossRoom | FinalBossRoom | MonsterCat1 | MonsterCat2 => {
            plan_encounter(d, encounter, typ, ctx.low_hp)
        }
        Empty => send(Command::LegendaryDungeonForcedContinue, "Empty room"),

        FountainOfLife => interact("Free healing"),
        DungeonNarrator => interact("Tea heals and gives a blessing"),
        PileOfRocks | PileOfWood => interact("Must be cleared, gives resources"),
        HoleInTheFloor | TheFloorIsLava => interact("No other way through"),
        Sewers | LockerRoom | UnlockedSarcophagus | SoulBath | ArcaneSplintersCave
        | AuctionHouse | Armory => interact("Free loot"),

        WishingWell if ctx.silver >= MIN_SILVER_FOR_WELL => {
            interact("Item or blessing for a little gold")
        }
        WishingWell => leave("Not enough gold to spare"),
        PigRoom if hp >= HIGH_HP => interact("Win gives back more HP than it costs"),
        FlyingTube if hp >= HIGH_HP => interact("Win gives ten lucky coins"),

        KeyMasterShop => plan_shop(d),

        PigRoom | FlyingTube | RockPaperScissors | UndeadFiend | Valaraukar | WheelOfFortune
        | SpiderWeb | BetaRoom | KeyToFailureShop | RainbowRoom => leave("Risky room"),

        // The rooms behind the doors `Monster2` and `Monster3` have the numbers of
        // these doors, 2 and 3. The library only knows 1, 4 and 5. Seen live: the
        // server ignores "leave" there, but fleeing works.
        RoomType::Unknown if matches!(encounter, RoomEncounter::Monster(_)) => {
            plan_encounter(d, encounter, typ, ctx.low_hp)
        }
        RoomType::Unknown => leave("Unknown room"),
        // Handled in plan_room before we get here.
        FloodedRoom => stop("Flooded room"),
    }
}

fn plan_encounter(
    d: &LegendaryDungeon,
    encounter: RoomEncounter,
    typ: RoomType,
    low_hp: f64,
) -> Plan {
    use RoomEncounter::*;
    let hp = hp_share(d);
    let boss = matches!(typ, RoomType::BossRoom | RoomType::FinalBossRoom);
    match encounter {
        Monster(id) => {
            if boss {
                send(Command::LegendaryDungeonMonsterFight, format!("Boss {id}"))
            } else if has_blessing(d, DungeonEffectType::OneHitWonder) {
                send(
                    Command::LegendaryDungeonMonsterFight,
                    format!("Monster {id}, dies in one hit"),
                )
            } else if hp >= low_hp {
                send(
                    Command::LegendaryDungeonMonsterFight,
                    format!("Monster {id}, {:.0}% HP is enough", hp * 100.0),
                )
            } else {
                send(
                    Command::LegendaryDungeonMonsterEscape,
                    format!("Monster {id}, only {:.0}% HP", hp * 100.0),
                )
            }
        }
        // A run on floor 18 ended at a silver chest, with 5% of the life gone.
        BronzeChest | SilverChest | EpicChest | PrizeChest if hp < CHEST_HP => send(
            Command::LegendaryDungeonEncounterLeave,
            format!("{encounter:?} is risky"),
        ),
        BronzeChest | SilverChest | EpicChest | Crate1 | Crate2 | Crate3 | WarriorSkeleton
        | Barrel | PrizeChest | SatedChest => send(
            Command::LegendaryDungeonEncounterInteract,
            format!("{encounter:?} is loot"),
        ),
        SacrificialChest if hp >= HIGH_HP => send(
            Command::LegendaryDungeonEncounterInteract,
            "Enough HP for the sacrificial chest",
        ),
        SacrificialChest | MageSkeleton | MimicChest | CurseChest => send(
            Command::LegendaryDungeonEncounterLeave,
            format!("{encounter:?} is risky"),
        ),
        Unknown => send(
            Command::LegendaryDungeonEncounterLeave,
            format!("Unknown encounter in {typ:?}"),
        ),
    }
}

fn plan_shop(d: &LegendaryDungeon) -> Plan {
    use DungeonEffectType::*;
    let full = d.blessings.iter().all(Option::is_some);
    let low = hp_share(d) < HIGH_HP;
    let score = |o: &MerchantOffer| match o.typ {
        // Heals at once, so it needs no free blessing slot.
        ElixirOfLife if low => 10,
        _ if full || has_blessing(d, o.typ) => 0,
        RoadToRecovery => 9,
        OneHitWonder => 8,
        DisarmTraps => 6,
        LockPick => 5,
        KeyMoment => 4,
        _ => 0,
    };
    let best = d
        .merchant_offers
        .iter()
        .filter(|o| o.keys <= d.keys && score(o) > 0)
        .max_by_key(|o| score(o));
    match best {
        Some(o) => send(
            Command::LegendaryDungeonBuyBlessing {
                effect: o.typ,
                keys: o.keys,
            },
            format!("{:?} for {} of {} keys", o.typ, o.keys, d.keys),
        ),
        None => send(
            Command::LegendaryDungeonRoomLeave,
            "Nothing useful and affordable in the shop",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::Module;
    use LegendaryDungeonStatus as S;

    fn ctx() -> Ctx {
        Ctx {
            class: Class::PlagueDoctor,
            level: 50,
            theme: Some(LegendaryDungeonEventTheme::LordOfTheThings),
            new_runs: true,
            silver: 100,
            free_slot: None,
            low_hp: 0.4,
            bonus: BTreeMap::new(),
        }
    }
    fn dungeon(hp: i64, keys: u32) -> LegendaryDungeon {
        let mut d = LegendaryDungeon::default();
        d.current_hp = hp;
        d.max_hp = 100;
        d.keys = keys;
        d
    }
    fn blessing(typ: DungeonEffectType) -> Option<DungeonEffect> {
        Some(DungeonEffect {
            typ,
            remaining_uses: 1,
            max_uses: 1,
            strength: 1,
        })
    }
    fn door(typ: DoorType) -> Door {
        Door { typ, trap: None }
    }
    fn pick(d: &LegendaryDungeon, doors: [Door; 2]) -> Move {
        plan(
            &S::DoorSelect {
                dungeon: d,
                doors: &doors,
            },
            &ctx(),
        )
        .next
    }
    fn door_move(pos: usize, typ: DoorType) -> Move {
        Move::Send(Command::LegendaryDungeonPickDoor { pos, typ })
    }
    fn room(
        d: &LegendaryDungeon,
        typ: RoomType,
        encounter: RoomEncounter,
        status: RoomStatus,
    ) -> Move {
        plan(
            &S::Room {
                dungeon: d,
                status,
                encounter,
                typ,
            },
            &ctx(),
        )
        .next
    }

    /// Floors 1 to 5 of a real run. Every command here had the expected effect.
    #[test]
    fn plays_the_recorded_run_again() {
        let states: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../testdata/legendary.json")).unwrap();
        let sent = [
            "PickDoor { pos: 1, typ: MysteryDoor }",
            "EncounterLeave",
            "ForcedContinue",
            "PickDoor { pos: 0, typ: MysteryDoor }",
            "EncounterInteract",
            "TakeItem",
            "MonsterCollectKey",
            "ForcedContinue",
            "PickDoor { pos: 1, typ: Monster1 }",
            "MonsterFight",
            "MonsterCollectKey",
            "ForcedContinue",
            "PickDoor { pos: 0, typ: MysteryDoor }",
            "EncounterInteract",
            "TakeItem",
            "MonsterCollectKey",
            "ForcedContinue",
            "PickDoor { pos: 1, typ: KeyMasterShop }",
            "BuyBlessing { effect: OneHitWonder, keys: 0 }",
            "ForcedContinue",
        ];
        assert_eq!(states.len(), sent.len());
        let ctx = Ctx {
            free_slot: crate::bot::tests::state().character.inventory.free_slot(),
            ..ctx()
        };
        for (i, (state, sent)) in states.into_iter().zip(sent).enumerate() {
            let event: LegendaryDungeonEvent = serde_json::from_value(serde_json::json!({
                "theme": "LordOfTheThings",
                "start": "2026-01-01T00:00:00+01:00",
                "end": "2099-01-01T00:00:00+01:00",
                "close": "2099-01-02T00:00:00+01:00",
                "active": state,
            }))
            .unwrap();
            let next = format!("{:?}", plan(&event.status(), &ctx).next);
            assert!(
                next.starts_with(&format!("Send(LegendaryDungeon{sent}")),
                "state {i}: {next}"
            );
        }
    }

    #[test]
    fn enters_open_event() {
        let theme = LegendaryDungeonEventTheme::LordOfTheThings;
        assert_eq!(
            plan(&S::NotEntered(theme), &ctx()).next,
            Move::Send(Command::LegendaryDungeonEnter { theme })
        );
    }

    /// Reported by a user: after floor 100 the dungeon stayed finished.
    #[test]
    fn starts_again_after_the_last_floor() {
        let theme = LegendaryDungeonEventTheme::LordOfTheThings;
        let now = Local::now();
        let decide_until = |end: DateTime<Local>| {
            let mut run = serde_json::to_value(dungeon(80, 2)).unwrap();
            run["stage"] = "Finished".into();
            run["current_floor"] = 100.into();
            let mut gs = crate::bot::tests::state();
            gs.character.level = 60;
            gs.legendary_dungeon = serde_json::from_value(serde_json::json!({
                "theme": "LordOfTheThings", "active": run,
                "start": now - Duration::days(5), "end": end, "close": now + Duration::days(2),
            }))
            .unwrap();
            let cfg = Config::default();
            let running = crate::bot::events::running(&gs, now);
            let first = running.iter().any(|(m, _)| *m == Module::Legendary);
            (decide(&gs, &cfg, &Memory::default(), now), first)
        };
        let (next, first) = decide_until(now + Duration::days(1));
        let enter = Command::LegendaryDungeonEnter { theme };
        assert!(
            matches!(&next, Decision::Do(a) if a.command == enter),
            "{next:?}"
        );
        assert!(first);
        // Only runs that have begun may go on now.
        let (next, first) = decide_until(now - Duration::hours(1));
        assert!(matches!(next, Decision::Nothing(_)), "{next:?}");
        assert!(!first);
        let late = Ctx {
            new_runs: false,
            ..ctx()
        };
        assert_eq!(plan(&S::NotEntered(theme), &late).next, Move::Stop);
    }

    #[test]
    fn low_level_does_not_enter() {
        let theme = LegendaryDungeonEventTheme::LordOfTheThings;
        let low = Ctx { level: 1, ..ctx() };
        assert_eq!(plan(&S::NotEntered(theme), &low).next, Move::Stop);
    }

    #[test]
    fn locked_doors_need_keys() {
        use DoorType::*;
        let doors = || [door(Monster1), door(EpicDoor)];
        assert_eq!(pick(&dungeon(100, 0), doors()), door_move(0, Monster1));
        assert_eq!(pick(&dungeon(100, 1), doors()), door_move(1, EpicDoor));

        let mut cursed = dungeon(100, 1);
        cursed.curses[0] = blessing(DungeonEffectType::HardLock);
        assert_eq!(pick(&cursed, doors()), door_move(0, Monster1));

        let mut pick_lock = dungeon(100, 0);
        pick_lock.blessings[0] = blessing(DungeonEffectType::LockPick);
        assert_eq!(pick(&pick_lock, doors()), door_move(1, EpicDoor));
    }

    #[test]
    fn avoids_traps_unless_disarmed() {
        use DoorType::*;
        let doors = || {
            [
                Door {
                    typ: OpenDoor,
                    trap: Some(DoorTrap::Guillotine),
                },
                door(Monster1),
            ]
        };
        let mut d = dungeon(100, 0);
        assert_eq!(pick(&d, doors()), door_move(1, Monster1));
        d.blessings[0] = blessing(DungeonEffectType::DisarmTraps);
        assert_eq!(pick(&d, doors()), door_move(0, OpenDoor));
    }

    #[test]
    fn statistics_count_only_if_wanted() {
        use DoorType::*;
        let learned = Learned {
            doors: [("MysteryDoor".to_string(), -20)].into(),
            flee: Some(65),
            ..Learned::default()
        };
        let (gs, mut cfg) = (crate::bot::tests::state(), crate::bot::tests::cfg());
        let doors = [door(MysteryDoor), door(Monster1)];
        let d = dungeon(100, 0);
        let left_or_right = |cfg: &Config| {
            let ctx = Ctx::new(&gs, cfg, Some(&learned));
            (plan_door(&d, &doors, &ctx).next, ctx.low_hp)
        };
        assert_eq!(left_or_right(&cfg), (door_move(0, MysteryDoor), 0.4));
        cfg.play.legendary_style = DungeonStyle::Stats;
        assert_eq!(left_or_right(&cfg), (door_move(1, Monster1), 0.65));
        // Without enough cases everything stays as it is.
        let ctx = Ctx::new(&gs, &cfg, Some(&Learned::default()));
        assert_eq!((ctx.low_hp, ctx.bonus.len()), (0.4, 0));
        // A closed door stays closed, whatever the numbers say.
        let sure = Ctx {
            bonus: [("Blocked".to_string(), 30)].into(),
            ..ctx
        };
        let doors = [door(Blocked), door(CursedDoor)];
        assert_eq!(plan_door(&d, &doors, &sure).next, door_move(1, CursedDoor));
    }

    #[test]
    fn no_chest_with_the_last_bit_of_life() {
        for (hp, want) in [
            (5, Command::LegendaryDungeonEncounterLeave),
            (30, Command::LegendaryDungeonEncounterInteract),
        ] {
            let d = dungeon(hp, 0);
            let plan = plan_encounter(&d, RoomEncounter::SilverChest, RoomType::Encounter, 0.4);
            assert_eq!(plan.next, Move::Send(want), "{hp}");
        }
    }

    #[test]
    fn blocked_and_unknown_doors() {
        use DoorType::*;
        let d = dungeon(10, 0);
        assert_eq!(
            pick(&d, [door(Blocked), door(SacrificialDoor)]),
            door_move(1, SacrificialDoor)
        );
        assert_eq!(pick(&d, [door(Blocked), door(Unknown)]), Move::Stop);
    }

    #[test]
    fn fights_or_flees_by_hp() {
        use RoomEncounter::Monster;
        use RoomStatus::*;
        let fight = Move::Send(Command::LegendaryDungeonMonsterFight);
        let flee = Move::Send(Command::LegendaryDungeonMonsterEscape);
        let (high, low) = (dungeon(80, 0), dungeon(20, 0));
        let g = RoomType::Generic;
        assert_eq!(room(&high, g, Monster(1), Entered), fight);
        assert_eq!(room(&low, g, Monster(1), Entered), flee);
        assert_eq!(room(&low, RoomType::BossRoom, Monster(1), Entered), fight);
        let mut wonder = dungeon(20, 0);
        wonder.blessings[0] = blessing(DungeonEffectType::OneHitWonder);
        assert_eq!(room(&wonder, g, Monster(1), Entered), fight);
        assert_eq!(
            room(&high, g, Monster(1), Interacted),
            Move::Send(Command::LegendaryDungeonMonsterCollectKey)
        );
    }

    /// Reported by a user: "leave" does nothing in room 2, there is a monster.
    #[test]
    fn a_monster_in_an_unknown_room_is_a_monster() {
        use RoomEncounter::Monster;
        let step = |hp| {
            room(
                &dungeon(hp, 0),
                RoomType::Unknown,
                Monster(5003),
                RoomStatus::Entered,
            )
        };
        assert_eq!(step(80), Move::Send(Command::LegendaryDungeonMonsterFight));
        assert_eq!(step(5), Move::Send(Command::LegendaryDungeonMonsterEscape));
    }

    /// Values of a real room, without the number of the run.
    #[test]
    fn a_monster_out_of_a_skeleton_is_a_monster() {
        let raw = "0/0/2697/2697/8517286/0/0/0/102/0/0/0/0/0/10005/11/2/59/100/100/1/0/301/-5001/0";
        assert_eq!(ambush(raw), Some(5001));
        for raw in ["", "1/2", &raw.replace("-5001", "0"), &raw.replace("-", "")] {
            assert_eq!(ambush(raw), None, "{raw}");
        }
        let step = |hp, encounter, ambush| {
            let d = dungeon(hp, 0);
            let room = S::Room {
                dungeon: &d,
                status: RoomStatus::Interacted,
                encounter,
                typ: RoomType::Encounter,
            };
            plan(&with_ambush(room, ambush), &ctx()).next
        };
        let skeleton = RoomEncounter::WarriorSkeleton;
        let collect = Move::Send(Command::LegendaryDungeonMonsterCollectKey);
        let fight = Move::Send(Command::LegendaryDungeonMonsterFight);
        let flee = Move::Send(Command::LegendaryDungeonMonsterEscape);
        assert_eq!(step(80, skeleton, Some(5001)), fight);
        assert_eq!(step(5, skeleton, Some(5001)), flee);
        assert_eq!(step(80, skeleton, None), collect);
        // A beaten monster leaves something to collect.
        assert_eq!(step(80, RoomEncounter::Monster(1), Some(1)), collect);
    }

    #[test]
    fn tries_everything_else_before_it_gives_up() {
        use Command as C;
        let d = dungeon(5, 0);
        let status = |typ, encounter| S::Room {
            dungeon: &d,
            status: RoomStatus::Interacted,
            encounter,
            typ,
        };
        let all = |status: S<'_>| {
            let mut tried = Vec::new();
            while let Some(c) = other_way(&status, &tried) {
                tried.push(c);
            }
            tried
        };
        let chest = all(status(RoomType::Encounter, RoomEncounter::WarriorSkeleton));
        assert_eq!(chest[0], C::LegendaryDungeonForcedContinue);
        assert!(!chest.contains(&C::LegendaryDungeonMonsterFight));
        let monster = all(status(RoomType::Generic, RoomEncounter::Monster(1)));
        assert_eq!(monster.last(), Some(&C::LegendaryDungeonMonsterFight));
        assert!(all(status(RoomType::FloodedRoom, RoomEncounter::Unknown)).is_empty());
        let cfg = crate::bot::tests::cfg();
        assert!(monster.iter().all(|c| crate::bot::is_allowed(c, &cfg)));
    }

    #[test]
    fn never_leaves_a_flooded_room() {
        use RoomStatus::*;
        for hp in [1, 100] {
            for status in [Entered, Interacted, Special] {
                assert_eq!(
                    room(
                        &dungeon(hp, 0),
                        RoomType::FloodedRoom,
                        RoomEncounter::Unknown,
                        status
                    ),
                    Move::Send(Command::LegendaryDungeonRoomInteract)
                );
            }
        }
    }

    #[test]
    fn risky_and_unknown_rooms_are_left() {
        use RoomStatus::*;
        let d = dungeon(100, 0);
        let none = RoomEncounter::Unknown;
        for typ in [
            RoomType::WheelOfFortune,
            RoomType::SpiderWeb,
            RoomType::RockPaperScissors,
            RoomType::WishingWell,
        ] {
            assert_eq!(
                room(&d, typ, none, Entered),
                Move::Send(Command::LegendaryDungeonRoomLeave)
            );
        }
        assert_eq!(
            room(&d, RoomType::Unknown, none, Entered),
            Move::Send(Command::LegendaryDungeonRoomLeave)
        );
        assert_eq!(
            room(&d, RoomType::Generic, none, Entered),
            Move::Send(Command::LegendaryDungeonEncounterLeave)
        );
        assert_eq!(
            room(&d, RoomType::SoulBath, none, Special),
            Move::Send(Command::LegendaryDungeonForcedContinue)
        );
        assert_eq!(
            room(&d, RoomType::Generic, RoomEncounter::MimicChest, Entered),
            Move::Send(Command::LegendaryDungeonEncounterLeave)
        );
    }

    #[test]
    fn shop_buys_only_what_it_can_afford() {
        let offer = |typ, keys| MerchantOffer {
            typ,
            max_uses: 1,
            strength: 1,
            keys,
        };
        let mut d = dungeon(100, 2);
        d.merchant_offers = vec![
            offer(DungeonEffectType::RoadToRecovery, 3),
            offer(DungeonEffectType::DisarmTraps, 2),
        ];
        let shop = |d: &LegendaryDungeon| {
            room(
                d,
                RoomType::KeyMasterShop,
                RoomEncounter::Unknown,
                RoomStatus::Entered,
            )
        };
        assert_eq!(
            shop(&d),
            Move::Send(Command::LegendaryDungeonBuyBlessing {
                effect: DungeonEffectType::DisarmTraps,
                keys: 2
            })
        );
        d.keys = 0;
        assert_eq!(shop(&d), Move::Send(Command::LegendaryDungeonRoomLeave));
    }

    /// Reported by a user: "No known gem on offer" stopped the event.
    #[test]
    fn a_boss_without_a_known_gem_is_no_dead_end() {
        let mut gs = crate::bot::tests::state();
        gs.character.level = 300;
        let mut active = serde_json::to_value(dungeon(60, 1)).unwrap();
        active["stage"] = "RoomSpecial".into();
        active["room_type"] = "BossRoom".into();
        let mut step = |offers: serde_json::Value, mem: &Memory| {
            active["available_gems"] = offers;
            gs.legendary_dungeon = serde_json::from_value(serde_json::json!({
                "theme": "LordOfTheThings",
                "start": "2026-01-01T00:00:00+01:00",
                "end": "2099-01-01T00:00:00+01:00",
                "close": "2099-01-02T00:00:00+01:00",
                "active": active,
            }))
            .unwrap();
            match decide(&gs, &crate::bot::tests::cfg(), mem, Local::now()) {
                Decision::Do(a) => a.command,
                d => panic!("{d:?}"),
            }
        };
        let gem_of = |typ| {
            serde_json::to_value(GemOfFate {
                typ,
                ..Default::default()
            })
            .unwrap()
        };
        let mut mem = Memory::default();
        // Nothing there: ask once, then go on.
        let none = serde_json::json!([]);
        assert_eq!(step(none.clone(), &mem), Command::Update);
        mem.asked
            .insert(crate::bot::Module::Legendary, Local::now());
        assert_eq!(step(none, &mem), Command::LegendaryDungeonForcedContinue);
        // Only gems without a name: the first one, by its number.
        let odd = gem_of(GemOfFateType::Unknown);
        mem.gem_offers = vec![24, 25];
        let cmd = step(serde_json::json!([odd, odd]), &mem);
        assert_eq!(cmd, gem(24));
        let cfg = crate::bot::tests::cfg();
        assert!(crate::bot::is_allowed(&cmd, &cfg));
        assert!(!crate::bot::is_allowed(&gem(0), &cfg));
        // Mixed: the one we know.
        let known = gem_of(GemOfFateType::LodeStone);
        assert_eq!(
            step(serde_json::json!([odd, known]), &mem),
            Command::LegendaryDungeonPickGem {
                gem_type: GemOfFateType::LodeStone
            }
        );
    }

    #[test]
    fn the_numbers_of_the_offered_gems() {
        let own = "1/1/25/10/-5/2/0/0/0/0/0/0/0/0/0/0/0/0";
        assert_eq!(
            gem_offers(&format!("{own}/24/1/5/0/0/0/0/0/0/0/0/0/7/1/5/0/0/0")),
            [24, 7]
        );
        assert!(gem_offers(own).is_empty() && gem_offers("").is_empty());
    }

    #[test]
    fn gems_items_and_healing() {
        let d = dungeon(100, 0);
        let gem = |typ, adv, dis| GemOfFate {
            typ,
            advantage: Some(adv),
            disadvantage: Some(dis),
            ..Default::default()
        };
        let gems = [
            gem(
                GemOfFateType::LodeStone,
                GemOfFateEffect::EscapeChance,
                GemOfFateEffect::DamageFromMonsters,
            ),
            gem(
                GemOfFateType::SpyingGem,
                GemOfFateEffect::DamageFromMonsters,
                GemOfFateEffect::EscapeChance,
            ),
        ];
        assert_eq!(
            plan(
                &S::PickGem {
                    dungeon: &d,
                    available_gems: &gems
                },
                &ctx()
            )
            .next,
            Move::Send(Command::LegendaryDungeonPickGem {
                gem_type: GemOfFateType::SpyingGem
            })
        );
        // Full backpack: never guess, stop.
        assert_eq!(
            plan(
                &S::TakeItem {
                    dungeon: &d,
                    items: &[]
                },
                &ctx()
            )
            .next,
            Move::Stop
        );
        let healing = |p| S::Healing {
            dungeon: &d,
            started: chrono::Local::now(),
            current_health_percent: p,
        };
        assert_eq!(plan(&healing(40), &ctx()).next, Move::Wait);
        assert_eq!(
            plan(&healing(100), &ctx()).next,
            Move::Send(Command::LegendaryDungeonEnter {
                theme: LegendaryDungeonEventTheme::LordOfTheThings
            })
        );
    }
}
