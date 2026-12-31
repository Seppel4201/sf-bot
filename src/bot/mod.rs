//! Decision logic. Everything here is a pure function of the game state, the
//! config, the time and a small memory. Sending happens in runner.rs.
pub mod arena;
pub mod dungeons;
pub mod events;
pub mod fortress;
pub mod gems;
pub mod guild;
pub mod idle;
pub mod items;
pub mod legendary;
pub mod mount;
pub mod pets;
pub mod rewards;
pub mod runner;
pub mod runs;
pub mod scrapbook;
pub mod shop;
pub mod tasks;
pub mod tavern;
pub mod training;
pub mod underworld;
pub mod watch;
pub mod wheel;
pub mod witch;

use crate::{
    config::Config,
    mushrooms,
    settings::Settings,
    today::{Today, SKIPPED},
};
use chrono::{DateTime, Duration, Local, Timelike};
use serde::{Deserialize, Serialize};
use sf_api::{
    command::{BlacksmithAction, Command, RollDicePrice, TimeSkip},
    gamestate::{
        items::{GemSlot, Item, ItemType, PlayerItemPosition},
        tavern::CurrentAction,
        GameState,
    },
    PlayerId,
};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// In the default priority order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub enum Module {
    Rewards,
    /// Before the items, so a gem is out before its old item could go.
    Gems,
    /// The witch and the toilet take items that would be sold otherwise.
    Witch,
    Toilet,
    Items,
    Mount,
    Hellevator,
    WorldBoss,
    Legendary,
    Pets,
    Guild,
    Fortress,
    Underworld,
    /// Before the arena, because both share the free fight.
    Tasks,
    Shop,
    Training,
    Arena,
    Dungeons,
    Tavern,
    /// Nearly always has something to buy.
    Idle,
    /// Looks at other players when nothing else is due.
    Scrapbook,
}
impl Module {
    pub const ALL: [Module; 21] = [
        Module::Rewards,
        Module::Gems,
        Module::Witch,
        Module::Toilet,
        Module::Items,
        Module::Mount,
        Module::Hellevator,
        Module::WorldBoss,
        Module::Legendary,
        Module::Pets,
        Module::Guild,
        Module::Fortress,
        Module::Underworld,
        Module::Tasks,
        Module::Shop,
        Module::Training,
        Module::Arena,
        Module::Dungeons,
        Module::Tavern,
        Module::Idle,
        Module::Scrapbook,
    ];
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub text: String,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Do(Action),
    WaitUntil(DateTime<Local>, String),
    Nothing(String),
    /// Nobody and nothing good enough. Not worth another look for a while.
    Rest(String),
    /// Unknown state. The module pauses for a while and the user is told why.
    Halt(String),
}

pub fn act(text: impl Into<String>, command: Command) -> Decision {
    Decision::Do(Action {
        text: text.into(),
        command,
    })
}
/// The game shows 100 silver as one gold. Inside everything counts in silver.
pub fn gold(silver: u64) -> String {
    match silver % 100 {
        0 => format!("{} gold", silver / 100),
        rest => format!("{}.{rest:02} gold", silver / 100),
    }
}
pub fn nothing(reason: impl Into<String>) -> Decision {
    Decision::Nothing(reason.into())
}

/// How far the search for a hero to lure is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Lure {
    #[default]
    Start,
    Asked,
    Found,
}

/// A step the server did not accept. It is left out for a while.
#[derive(Debug, Clone)]
pub struct Refusal {
    pub command: Command,
    pub module: Module,
    pub text: String,
    pub why: String,
    pub at: DateTime<Local>,
}
/// Nearly every requirement takes longer than this, a building even days.
const REFUSED: Duration = Duration::hours(3);

/// What the bot remembers within one run.
#[derive(Debug, Default)]
pub struct Memory {
    pub disabled: HashSet<Module>,
    pub arena_checked: Option<DateTime<Local>>,
    pub dungeons_checked: Option<DateTime<Local>>,
    pub viewed: HashSet<PlayerId>,
    /// The scrapbook is loaded at most once per run, even if that fails.
    pub scrapbook_asked: bool,
    /// After a fight the loaded scrapbook is old.
    pub scrapbook_old: bool,
    /// Who wears what on this server.
    pub players: Option<scrapbook::Cache>,
    /// When the scrapbook looked something up.
    pub lookups: VecDeque<DateTime<Local>>,
    pub no_lookups_until: Option<DateTime<Local>>,
    /// Another character looks up players on this server right now.
    pub search_taken: bool,
    /// Good opponents that are known, and the lookups since they were counted.
    pub good: Option<(usize, usize)>,
    /// When the list of players was last written, None if there is nothing new.
    pub players_unsaved: Option<DateTime<Local>>,
    /// Players looked at for a fight since the last one.
    pub hunted: HashSet<String>,
    /// Not again today: already fought, gone or too strong.
    pub not_again: HashSet<String>,
    /// Chosen by hand in the GUI.
    pub target: Option<String>,
    pub lure: Lure,
    /// For the fight for a task: pages and players looked at since the last one.
    pub task_pages: Vec<usize>,
    pub task_looks: HashSet<String>,
    /// The dice in the state are from a game that is over.
    pub dice_over: bool,
    /// The bot is about to stop, so everything taken off goes back on right away.
    pub hurry: bool,
    /// Arena manager purchases.
    pub idle_buys: Vec<DateTime<Local>>,
    /// The last time an area was refreshed.
    pub asked: HashMap<Module, DateTime<Local>>,
    /// Commands the server answered with an error. The late areas try something
    /// else then, because not every requirement is in the state.
    pub refused: Vec<Refusal>,
    /// Areas that rest because something went wrong, and what.
    pub trouble: HashMap<Module, String>,
    /// The raw types of the gems on offer in the Legendary Dungeon.
    pub gem_offers: Vec<u32>,
    /// The monster that came out of a corpse or chest in the current room.
    pub ambush: Option<u16>,
    /// What changed nothing in the current room of the Legendary Dungeon.
    pub no_effect: Vec<Command>,
    /// Unknown until the bot looked, and again after a spin.
    pub wheels: Option<(DateTime<Local>, Vec<wheel::Wheel>)>,
    /// Deliveries that were claimed in this run.
    pub claimed: HashSet<i64>,
    pub today: Today,
    /// What earlier runs in the Legendary Dungeon taught. None: not looked yet.
    pub learned: Option<runs::Learned>,
    /// Why an area did not fight, so the log says it only once.
    pub said: HashMap<Module, String>,
    /// Areas that found nothing good enough, until when and why.
    pub rest: HashMap<Module, (DateTime<Local>, String)>,
    pub watch: watch::Watch,
    /// When the watchdog last reloaded this character.
    pub reloaded: Option<DateTime<Local>>,
}
/// Looking again sooner would only ask the server the same things.
const REST: Duration = Duration::minutes(30);
impl Memory {
    /// Forgets who was looked at, so the next look is a fresh one.
    pub fn rest(&mut self, module: Module, why: String, now: DateTime<Local>) {
        self.rest.insert(module, (now + REST, why));
        if module == Module::Arena {
            self.arena_checked = None;
            self.viewed.clear();
            self.hunted.clear();
        }
        if module == Module::Tasks {
            self.task_pages.clear();
            self.task_looks.clear();
        }
    }
    pub fn rests(&self, module: Module, now: DateTime<Local>) -> bool {
        self.rest.get(&module).is_some_and(|(t, _)| *t > now)
    }

    /// Something is off for a fight and can go back on.
    pub fn undressed(&self, now: DateTime<Local>) -> bool {
        !self.today.undressed.is_empty() && !self.rests(Module::Tasks, now)
    }

    /// Trouble never ends an area for the day. It rests and gets another try.
    pub fn pause(&mut self, module: Module, why: String, now: DateTime<Local>) {
        self.trouble.insert(module, why.clone());
        self.rest(module, why, now);
    }
    pub fn refuse(&mut self, refusal: Refusal) {
        self.refused.retain(|r| r.command != refusal.command);
        self.refused.push(refusal);
    }
    pub fn refused(&self, cmd: &Command) -> bool {
        use Command::FortressBuildUnit as Train;
        self.refused.iter().any(|r| match (&r.command, cmd) {
            // The number changes with the wood, the reason does not.
            (Train { unit: a, .. }, Train { unit: b, .. }) => a == b,
            (a, b) => a == b,
        })
    }
    /// Forgets what is over and lists the rest for the user.
    pub fn troubles(&mut self, now: DateTime<Local>) -> BTreeMap<String, String> {
        self.refused.retain(|r| now - r.at < REFUSED);
        let rest = &self.rest;
        self.trouble
            .retain(|m, _| rest.get(m).is_some_and(|(t, _)| *t > now));
        let mut out: BTreeMap<_, _> = self
            .trouble
            .iter()
            .map(|(m, why)| (format!("{m:?}"), why.clone()))
            .collect();
        for r in self
            .refused
            .iter()
            .filter(|r| !self.trouble.contains_key(&r.module))
        {
            out.insert(
                format!("{SKIPPED}{:?}", r.module),
                format!("{}: {}", r.text, r.why),
            );
        }
        out
    }
}

/// Timers get a margin, because fighting too early would cost a mushroom.
pub fn timer_done(t: DateTime<Local>, now: DateTime<Local>) -> bool {
    t + Duration::seconds(10) <= now
}
pub fn after_timer(t: DateTime<Local>) -> DateTime<Local> {
    t + Duration::seconds(11)
}

/// Quests and the city guard block fights, unless the character owns the magic
/// mirror. sf-api does not expose the mirror, so assume it is missing.
/// Expeditions do not block fights.
pub fn blocks_fights(gs: &GameState) -> bool {
    matches!(
        gs.tavern.current_action,
        CurrentAction::Quest { .. } | CurrentAction::CityGuard { .. } | CurrentAction::Unknown(_)
    )
}

/// The night break or an hour without play. Days off are another matter.
fn is_break(cfg: &Config, hour: u32) -> bool {
    let (from, to) = (cfg.sleep_from_hour, cfg.sleep_to_hour);
    let night = if from <= to {
        (from..to).contains(&hour)
    } else {
        hour >= from || hour < to
    };
    night || !cfg.play.is_awake(hour)
}
/// The night break of all characters, or outside the hours of this one.
pub fn is_night(cfg: &Config, now: DateTime<Local>) -> bool {
    is_break(cfg, now.hour()) || is_day_off(cfg, now)
}
pub fn is_day_off(cfg: &Config, now: DateTime<Local>) -> bool {
    !cfg.play
        .play_days
        .contains(&chrono::Datelike::weekday(&now))
}
/// Full hours until the break ends.
pub fn night_left(cfg: &Config, now: DateTime<Local>) -> u32 {
    (1..24)
        .find(|h| !is_night(cfg, now + chrono::Duration::hours(i64::from(*h))))
        .unwrap_or(24)
}

pub fn decide(
    module: Module,
    gs: &GameState,
    cfg: &Config,
    mem: &Memory,
    now: DateTime<Local>,
) -> Decision {
    // Nobody stays undressed because of a break or a switch.
    if module == Module::Tasks && mem.undressed(now) {
        return tasks::decide(gs, cfg, mem, now);
    }
    if mem.disabled.contains(&module) {
        return nothing("switched off for this run");
    }
    if is_night(cfg, now) && module != Module::Tavern {
        return nothing("night break");
    }
    if let Some((t, why)) = mem.rest.get(&module).filter(|(t, _)| *t > now) {
        return Decision::WaitUntil(*t, why.clone());
    }
    let play = &cfg.play;
    let on = match module {
        Module::Rewards => play.rewards,
        Module::Gems => play.gems,
        Module::Items => play.items,
        Module::Mount => play.mount,
        Module::Shop => play.buy_items,
        Module::Training => play.training,
        Module::Arena => play.arena,
        Module::Witch => play.witch,
        Module::Toilet => play.toilet,
        Module::Hellevator => play.hellevator,
        Module::WorldBoss => play.world_boss,
        Module::Legendary => play.legendary,
        Module::Pets => play.pets,
        Module::Guild => play.guild,
        Module::Fortress => play.fortress,
        Module::Underworld => play.underworld,
        Module::Tasks => play.tasks,
        Module::Idle => play.idle,
        Module::Scrapbook => play.scrapbook && play.scrapbook_crawl,
        // These have one switch per part.
        Module::Dungeons | Module::Tavern => true,
    };
    if !on {
        return nothing("switched off in the settings");
    }
    match module {
        Module::Rewards => rewards::decide(gs, cfg, mem, now),
        Module::Items => items::decide(gs, &cfg.play, mem, now),
        Module::Shop => shop::decide(gs, cfg, now),
        Module::Training => training::decide(gs, cfg),
        Module::Gems => gems::decide(gs, cfg, mem, now),
        Module::Mount => mount::decide(gs, cfg, mem, now),
        Module::Arena => arena::decide(gs, cfg, mem, now),
        Module::Dungeons => dungeons::decide(gs, cfg, mem, now),
        Module::Tavern => tavern::decide(gs, cfg, mem, now),
        Module::Witch => witch::decide(gs, cfg, mem, now),
        Module::Toilet => witch::toilet(gs, cfg, mem, now),
        Module::Hellevator => events::hellevator(gs, cfg, mem, now),
        Module::WorldBoss => events::world_boss(gs, cfg, mem, now),
        Module::Legendary => legendary::decide(gs, cfg, mem, now),
        Module::Pets => pets::decide(gs, cfg, mem, now),
        Module::Guild => guild::decide(gs, cfg, mem, now),
        Module::Fortress => fortress::decide(gs, cfg, mem, now),
        Module::Underworld => underworld::decide(gs, cfg, mem, now),
        Module::Tasks => tasks::decide(gs, cfg, mem, now),
        Module::Idle => idle::decide(gs, cfg, mem, now),
        Module::Scrapbook => scrapbook::decide(gs, cfg, mem, now),
    }
}

/// The areas in the order of their turn. Running events come first, because
/// they close and everything else is still there tomorrow.
pub fn order(gs: &GameState, cfg: &Config, now: DateTime<Local>) -> Vec<Module> {
    let mut list = Vec::new();
    if cfg.play.events_first {
        list.extend(events::running(gs, now).into_iter().map(|(m, _)| m));
    }
    let events = list.len();
    for m in &cfg.play.order {
        if !list[..events].contains(m) {
            list.push(*m);
        }
    }
    list
}

/// True if an event that closes soon has something to do right now.
pub fn event_waits(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> bool {
    let due = |m| matches!(decide(m, gs, cfg, mem, now), Decision::Do(_));
    cfg.play.events_first && events::running(gs, now).into_iter().any(|(m, _)| due(m))
}

/// The first module with something to do wins, otherwise the earliest timer.
pub fn next_action(
    gs: &GameState,
    cfg: &Config,
    mem: &Memory,
    now: DateTime<Local>,
) -> (Option<Module>, Decision) {
    next_action_with(gs, cfg, mem, now, |_, _, _| ())
}

/// Also tells why the areas before it have nothing to do, and if they should rest.
pub fn next_action_with(
    gs: &GameState,
    cfg: &Config,
    mem: &Memory,
    now: DateTime<Local>,
    mut idle: impl FnMut(Module, String, bool),
) -> (Option<Module>, Decision) {
    if mem.undressed(now) {
        let d = decide(Module::Tasks, gs, cfg, mem, now);
        if matches!(d, Decision::Do(_)) {
            return (Some(Module::Tasks), d);
        }
    }
    let mut wait: Option<(Module, DateTime<Local>, String)> = None;
    for module in order(gs, cfg, now) {
        match decide(module, gs, cfg, mem, now) {
            d @ (Decision::Do(_) | Decision::Halt(_)) => return (Some(module), d),
            Decision::WaitUntil(t, why) => {
                if wait.as_ref().is_none_or(|w| t < w.1) {
                    wait = Some((module, t, why));
                }
            }
            Decision::Nothing(why) => idle(module, why, false),
            Decision::Rest(why) => idle(module, why, true),
        }
    }
    match wait {
        Some((m, t, why)) => (Some(m), Decision::WaitUntil(t, why)),
        None => (None, nothing("nothing to do")),
    }
}

/// Last line of defence before anything is sent: an allow list. Commands that
/// cost mushrooms need a switch and must fit into the budget, all others are refused.
pub fn is_allowed(cmd: &Command, cfg: &Config) -> bool {
    use Command as C;
    // The chosen mount or a cheaper one, as long as the floor stays.
    if let C::BuyMount { mount } = cmd {
        let wanted = mount::chain(cfg.play.mount_best).contains(mount);
        let cost = mount.cost().mushrooms;
        return cost == 0 || wanted && cfg.purse.covers(cost.into());
    }
    if mushrooms::price(cmd).is_some() {
        return cfg.purse.allows(cmd);
    }
    match cmd {
        C::Update
        | C::UpdateDungeons
        | C::CheckArena
        | C::ViewScrapbook
        | C::HallOfFamePage { .. }
        | C::ViewPlayer { .. }
        | C::StartQuest {
            overwrite_inv: false,
            ..
        }
        | C::StartWork { .. }
        | C::SetQuestsInsteadOfExpeditions { .. }
        | C::FinishWork
        | C::IncreaseAttribute { .. }
        | C::CollectCalendar
        | C::CollectAdventsCalendar
        | C::CollectDailyQuestReward { .. }
        | C::CollectEventTaskReward { .. }
        | C::UnlockFeature { .. }
        | C::ClaimableClaim { .. }
        | C::SellShop { .. }
        | C::UsePotion { .. }
        | C::Equip { .. }
        | C::FightPortal
        | C::ExpeditionStart { .. }
        | C::ExpeditionContinue
        | C::ExpeditionPickEncounter { .. }
        | C::ExpeditionPickReward { .. }
        | C::FortressGather { .. }
        | C::FortressBuild { .. }
        | C::FortressBuildUnit { .. }
        | C::FortressGemStoneSearch
        | C::FortressUpgradeHallOfKnights
        | C::FortressUpgradeUnit { .. }
        | C::UnderworldCollect { .. }
        | C::UnderworldUnitUpgrade { .. }
        | C::UpdateLureSuggestion
        | C::ViewLureSuggestion { .. }
        | C::UnderworldAttack { .. }
        | C::PetFeed { .. }
        | C::FightPetOpponent { .. }
        | C::GuildJoinAttack
        | C::GuildJoinDefense
        | C::GuildPortalBattle
        | C::WitchDropCauldron { .. }
        | C::WitchEnchant { .. }
        | C::ToiletOpen
        | C::ToiletFlush
        | C::ToiletDrop { .. }
        | C::IdleUpgrade { .. }
        | C::IdleSacrifice
        | C::HellevatorEnter
        | C::HellevatorClaimDaily
        | C::HellevatorClaimDailyYesterday
        | C::HellevatorClaimFinal
        | C::WorldBossEnter
        | C::WorldBossUpdate
        | C::WorldBossChangeTarget { .. }
        | C::WorldBossCollectDailyChests
        | C::WorldBossCollectBattleRewards
        | C::WorldBossBuyCatapult { .. }
        | C::WorldBossProjectileBuy { .. } => true,
        // Only off the body and into the backpack.
        C::PlayerItemMove { from, to, .. } => {
            use sf_api::gamestate::items::PlayerItemPlace as P;
            cfg.play.tasks
                && cfg.play.tasks_gear
                && from.place == P::Equipment
                && matches!(to.place, P::MainInventory | P::ExtendedInventory)
        }
        C::RollDice { payment, .. } => *payment == RollDicePrice::Free,
        C::FortressBuildFinish { mushrooms, .. }
        | C::FortressGemStoneSearchFinish { mushrooms }
        | C::UnderworldUpgradeStart { mushrooms, .. }
        | C::UnderworldUpgradeFinish { mushrooms, .. } => *mushrooms == 0,
        C::GuildPetBattle { use_mushroom } | C::HellevatorFight { use_mushroom } => !use_mushroom,
        C::HellevatorBuy { use_mushroom, .. }
        | C::HellevatorJoinHellAttack { use_mushroom, .. } => !use_mushroom,
        C::FightPetDungeon { use_mush, .. } => !use_mush,
        C::WorldBossBuyUpgrade { use_mushrooms, .. } => !use_mushrooms,
        C::LegendaryDungeonEnter { .. }
        | C::LegendaryDungeonBuyBlessing { .. }
        | C::LegendaryDungeonEncounterInteract
        | C::LegendaryDungeonEncounterLeave
        | C::LegendaryDungeonForcedContinue
        | C::LegendaryDungeonMonsterCollectKey
        | C::LegendaryDungeonMonsterEscape
        | C::LegendaryDungeonMonsterFight
        | C::LegendaryDungeonPickDoor { .. }
        | C::LegendaryDungeonPickGem { .. }
        | C::LegendaryDungeonRoomInteract
        | C::LegendaryDungeonRoomLeave
        | C::LegendaryDungeonTakeItem { .. } => cfg.play.legendary,
        C::FinishQuest { skip } => matches!(skip, None | Some(TimeSkip::Glass)),
        C::ExpeditionSkipWait { typ } => *typ == TimeSkip::Glass,
        C::Fight { use_mushroom, .. } | C::FightDungeon { use_mushroom, .. } => !use_mushroom,
        C::FightTower { use_mush, .. } => !use_mush,
        C::Custom { .. } => wheel::is_free(cmd) || wheel::is_coin(cmd) || legendary::is_gem(cmd),
        // The other two actions cost mushrooms.
        C::Blacksmith { action, .. } => matches!(
            action,
            BlacksmithAction::SocketUpgrade
                | BlacksmithAction::GemExtract
                | BlacksmithAction::Dismantle
        ),
        // The ident ends with the mushroom price.
        C::BuyShop { item_ident, .. } => item_ident.to_string().ends_with("/0"),
        _ => false,
    }
}

/// The second line of defence, for items. Whatever an area decided, nothing
/// valuable or worn is given away, and nothing good is replaced.
pub fn spares_items(cmd: &Command, gs: &GameState, play: &Settings) -> bool {
    use Command as C;
    let c = &gs.character;
    let find = |pos: PlayerItemPosition| {
        c.inventory
            .iter()
            .find(|(p, _)| PlayerItemPosition::from(*p) == pos)
            .and_then(|(_, i)| i)
    };
    match cmd {
        // Never onto another item.
        C::PlayerItemMove { to, .. } => c
            .inventory
            .iter()
            .any(|(p, i)| PlayerItemPosition::from(p) == *to && i.is_none()),
        // An item that is not in the backpack is worn, so it stays.
        C::SellShop { item_pos, .. } => find(*item_pos)
            .is_some_and(|i| items::may_go(gs, i, play) || items::is_spare_potion(c, i, play)),
        C::ToiletDrop { item_pos } | C::WitchDropCauldron { item_pos } => find(*item_pos)
            .is_some_and(|i| i.typ.equipment_slot().is_some() && items::may_go(gs, i, play)),
        C::Blacksmith {
            item_pos,
            action: BlacksmithAction::Dismantle,
            ..
        } => {
            let ok = |i: &Item| i.typ.equipment_slot().is_some() && items::may_go(gs, i, play);
            play.dismantle_items && find(*item_pos).is_some_and(ok)
        }
        C::Blacksmith {
            item_pos,
            action: BlacksmithAction::GemExtract | BlacksmithAction::GemExtractWithMushrooms,
            ..
        } => {
            play.extract_gems
                && find(*item_pos).is_some_and(|i| !i.is_epic() && !items::is_upgrade(c, i, play))
        }
        C::Equip {
            from_pos, to_slot, ..
        } => find(*from_pos).is_some_and(|i| match i.typ {
            // A new gem would destroy the old one.
            ItemType::Gem(_) => c.equipment.0[*to_slot]
                .as_ref()
                .is_some_and(|w| w.gem_slot == Some(GemSlot::Empty)),
            _ => items::should_equip(c, i, play),
        }),
        _ => true,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use sf_api::gamestate::character::Mount;

    /// Saved state of a fresh level 1 character, with the expedition event
    /// moved to the present so the test does not depend on the date.
    pub fn state() -> GameState {
        let mut gs: GameState =
            serde_json::from_str(include_str!("../../testdata/level1.json")).unwrap();
        let now = Local::now();
        gs.tavern.expeditions.start = Some(now - Duration::days(1));
        gs.tavern.expeditions.end = Some(now + Duration::days(1));
        gs.arena.next_free_fight = Some(now - Duration::hours(1));
        gs.specials.calendar.next_possible = Some(now + Duration::hours(5));
        gs.specials.wheel.spins_today = 1;
        gs
    }
    /// No night break, so tests work at any hour.
    pub fn cfg() -> Config {
        Config {
            sleep_from_hour: 0,
            sleep_to_hour: 0,
            // The saved state has open tasks, they would come before most areas.
            play: Settings {
                tasks: false,
                ..Settings::all_on()
            },
            ..Config::default()
        }
    }

    pub fn refusal(command: Command) -> Refusal {
        Refusal {
            command,
            module: Module::Fortress,
            text: "step".into(),
            why: "no".into(),
            at: Local::now(),
        }
    }

    #[test]
    fn first_action_on_the_saved_state_is_the_mount() {
        let (module, d) = next_action(&state(), &cfg(), &Memory::default(), Local::now());
        assert_eq!(module, Some(Module::Mount));
        let Decision::Do(a) = d else { panic!("{d:?}") };
        assert_eq!(a.command, Command::BuyMount { mount: Mount::Cow });
    }

    #[test]
    fn every_planned_action_is_allowed() {
        let (gs, cfg) = (state(), cfg());
        for m in Module::ALL {
            if let Decision::Do(a) = decide(m, &gs, &cfg, &Memory::default(), Local::now()) {
                assert!(is_allowed(&a.command, &cfg), "{a:?}");
            }
        }
    }

    #[test]
    fn mushroom_and_social_commands_are_refused() {
        let cfg = cfg();
        for cmd in [
            Command::BuyBeer,
            Command::BuyMount {
                mount: Mount::Tiger,
            },
            Command::BuyMount {
                mount: Mount::Dragon,
            },
            Command::FinishQuest {
                skip: Some(TimeSkip::Mushroom),
            },
            Command::ExpeditionSkipWait {
                typ: TimeSkip::Mushroom,
            },
            Command::Fight {
                name: "x".into(),
                use_mushroom: true,
            },
            Command::FightTower {
                current_level: 1,
                use_mush: true,
            },
            Command::SpinWheelOfFortune {
                payment: sf_api::command::FortunePayment::Mushrooms,
            },
            Command::Blacksmith {
                item_pos: sf_api::gamestate::items::EquipmentSlot::Weapon.into(),
                action: BlacksmithAction::GemExtractWithMushrooms,
                item_ident: state().character.equipment.0
                    [sf_api::gamestate::items::EquipmentSlot::Weapon]
                    .as_ref()
                    .unwrap()
                    .command_ident(),
            },
            Command::RollDice {
                payment: RollDicePrice::Mushrooms,
                dices: [sf_api::command::DiceType::ReRoll; 5],
            },
            Command::GambleSilver { amount: 1 },
            Command::GambleMushrooms { amount: 1 },
            Command::SetDescription {
                description: "x".into(),
            },
            Command::LegendaryDungeonMerchantNewGoods,
            Command::FortressGemStoneSearchFinish { mushrooms: 1 },
            Command::UnderworldUpgradeFinish {
                building: sf_api::gamestate::underworld::UnderworldBuildingType::Gate,
                mushrooms: 1,
            },
            Command::HellevatorFight { use_mushroom: true },
            Command::HellevatorRefreshShop,
            Command::HellevatorJoinHellAttack {
                use_mushroom: true,
                plain: 0,
            },
            Command::HellevatorBuy {
                position: 0,
                typ: Default::default(),
                price: 1,
                use_mushroom: true,
            },
            Command::GuildPetBattle { use_mushroom: true },
            Command::WorldBossBuyUpgrade {
                offer_idx: 0,
                use_mushrooms: true,
            },
            Command::FortressAttack { soldiers: 1 },
            Command::GuildLoadMushrooms,
            Command::GuildAttack { guild: "x".into() },
            Command::GuildSendChat {
                message: "x".into(),
            },
        ] {
            assert!(!is_allowed(&cmd, &cfg), "{cmd:?}");
        }
        assert!(is_allowed(
            &Command::BuyMount {
                mount: Mount::Horse
            },
            &cfg
        ));
    }

    #[test]
    fn valuable_and_worn_items_are_never_given_away() {
        use sf_api::gamestate::items::{EquipmentSlot, Gem, GemType};
        let mut gs = state();
        let play = Settings::default();
        gs.character.inventory.backpack.fill(None);
        let worn = gs.character.equipment.0[EquipmentSlot::Weapon]
            .clone()
            .unwrap();
        let put = |gs: &mut GameState, item: &sf_api::gamestate::items::Item| {
            gs.character.inventory.backpack[0] = Some(item.clone());
        };
        put(&mut gs, &worn);
        let bag = gs.character.inventory.iter().next().unwrap().0;
        let ways = |pos: PlayerItemPosition| {
            [
                Command::SellShop {
                    item_pos: pos,
                    item_ident: worn.command_ident(),
                },
                Command::ToiletDrop { item_pos: pos },
                Command::WitchDropCauldron { item_pos: pos },
            ]
        };
        let ok =
            |gs: &GameState, pos, play: &Settings| ways(pos).map(|c| spares_items(&c, gs, play));
        assert_eq!(ok(&gs, bag.into(), &play), [true; 3]);
        assert_eq!(ok(&gs, EquipmentSlot::Weapon.into(), &play), [false; 3]);

        let mut epic = worn.clone();
        epic.model_id = 55;
        put(&mut gs, &epic);
        assert_eq!(ok(&gs, bag.into(), &play), [false; 3]);

        let gem = |typ| {
            let mut i = worn.clone();
            i.gem_slot = Some(GemSlot::Filled(Gem { typ, value: 0 }));
            i
        };
        put(&mut gs, &gem(GemType::Strength));
        assert_eq!(ok(&gs, bag.into(), &play), [false; 3]);
        let loose = Settings {
            protect_gems: false,
            ..Settings::default()
        };
        assert_eq!(ok(&gs, bag.into(), &loose), [true; 3]);
        // Legendary gems stay in any case.
        put(&mut gs, &gem(GemType::Legendary));
        assert_eq!(ok(&gs, bag.into(), &loose), [false; 3]);

        // The same item again is no improvement.
        put(&mut gs, &worn);
        let equip = Command::Equip {
            from_pos: bag.into(),
            to_slot: EquipmentSlot::Weapon,
            item_ident: worn.command_ident(),
        };
        assert!(!spares_items(&equip, &gs, &play));
    }

    /// A step the user started in the game is not finished by the bot.
    #[test]
    fn nothing_is_sent_for_an_area_that_is_off() {
        let (mut gs, mut cfg, now) = (state(), cfg(), Local::now());
        let off: serde_json::Map<_, _> = crate::settings::AREAS
            .iter()
            .map(|k| (k.to_string(), false.into()))
            .collect();
        cfg.play = cfg.play.with(&off).unwrap();
        for action in [
            CurrentAction::Idle,
            CurrentAction::Expedition,
            CurrentAction::CityGuard {
                hours: 1,
                busy_until: now - Duration::hours(1),
            },
            CurrentAction::Quest {
                quest_idx: 0,
                busy_until: now - Duration::hours(1),
            },
            CurrentAction::Quest {
                quest_idx: 0,
                busy_until: now + Duration::hours(1),
            },
        ] {
            gs.tavern.current_action = action;
            for m in Module::ALL {
                let d = decide(m, &gs, &cfg, &Memory::default(), now);
                assert!(!matches!(d, Decision::Do(_)), "{m:?}: {d:?}");
            }
        }
    }

    #[test]
    fn night_only_starts_the_city_guard() {
        let mut cfg = cfg();
        let now = Local::now();
        cfg.sleep_from_hour = now.hour();
        cfg.sleep_to_hour = (now.hour() + 3) % 24;
        let mut gs = state();
        assert_eq!(next_action(&gs, &cfg, &Memory::default(), now).0, None);
        gs.character.level = 12;
        let (m, d) = next_action(&gs, &cfg, &Memory::default(), now);
        assert_eq!(m, Some(Module::Tavern));
        let Decision::Do(a) = d else { panic!("{d:?}") };
        assert_eq!(a.command, Command::StartWork { hours: 3 });
    }

    #[test]
    fn money_is_shown_in_gold() {
        let shown = [0, 5, 100, 5390, 1_083_964_224].map(gold);
        assert_eq!(
            shown,
            [
                "0 gold",
                "0.05 gold",
                "1 gold",
                "53.90 gold",
                "10839642.24 gold"
            ]
        );
    }

    #[test]
    fn every_area_can_be_switched_off_and_sorted() {
        let (gs, mem, now) = (state(), Memory::default(), Local::now());
        let mut cfg = cfg();
        cfg.play.order.rotate_left(14);
        assert_eq!(cfg.play.order[0], Module::Shop);
        let first = next_action(&gs, &cfg, &mem, now).0;
        assert_ne!(first, Some(Module::Mount));
        for key in [
            "rewards",
            "gems",
            "items",
            "mount",
            "buy_items",
            "training",
            "arena",
            "dungeons",
            "tower",
            "portal",
            "quests",
            "expeditions",
            "guard",
            "witch",
            "toilet",
            "hellevator",
            "world_boss",
            "legendary",
            "pets",
            "guild",
            "fortress",
            "underworld",
            "idle",
            "tasks",
        ] {
            let off = serde_json::Map::from_iter([(key.to_string(), false.into())]);
            cfg.play = cfg.play.with(&off).unwrap();
        }
        assert_eq!(next_action(&gs, &cfg, &mem, now).0, None);
    }

    #[test]
    fn days_off_and_rules_for_one_dungeon() {
        let mut cfg = cfg();
        let now = Local::now();
        assert!(!is_day_off(&cfg, now));
        cfg.play
            .play_days
            .retain(|d| *d != chrono::Datelike::weekday(&now));
        assert!(is_day_off(&cfg, now) && is_night(&cfg, now));
    }

    #[test]
    fn trouble_is_over_after_a_while() {
        let (mut mem, now) = (Memory::default(), Local::now());
        mem.pause(Module::Arena, "x".into(), now);
        mem.refuse(Refusal {
            command: Command::FortressGemStoneSearch,
            module: Module::Fortress,
            text: "Search for a gem".into(),
            why: "no".into(),
            at: now,
        });
        let list = |mem: &mut Memory, minutes| {
            let all = mem.troubles(now + Duration::minutes(minutes));
            all.into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            list(&mut mem, 29),
            ["Arena=x", "skip Fortress=Search for a gem: no"]
        );
        assert!(mem.rests(Module::Arena, now + Duration::minutes(29)));
        assert!(!mem.rests(Module::Arena, now + Duration::minutes(31)));
        assert_eq!(list(&mut mem, 31), ["skip Fortress=Search for a gem: no"]);
        assert!(mem.refused(&Command::FortressGemStoneSearch));
        assert!(list(&mut mem, 181).is_empty());
        assert!(!mem.refused(&Command::FortressGemStoneSearch));
    }
}
