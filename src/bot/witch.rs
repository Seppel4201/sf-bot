//! The witch and the arcane toilet. Both take items the bot would sell
//! otherwise, so they come before the backpack. Not live-tested.
use super::{act, gems, gold, items, nothing, Decision, Memory, Module};
use crate::{
    config::Config,
    settings::{Settings, ENCHANTMENTS},
};
use chrono::{DateTime, Local};
use sf_api::{
    command::Command,
    gamestate::{items::Item, rewards::Event, GameState},
};

/// Official FAQ, article 466.
const TOILET_LEVEL: u16 = 100;

/// The end of the Witches' Dance, if the cauldron takes every kind of item now.
/// It does that only once all scrolls are found (official FAQ, article 130).
pub fn dance(gs: &GameState, now: DateTime<Local>) -> Option<DateTime<Local>> {
    let events = &gs.specials.events;
    let all = |w: &sf_api::gamestate::unlockables::Witch| {
        ENCHANTMENTS.iter().all(|e| w.enchantments[*e].is_some())
    };
    events
        .ends
        .filter(|end| *end > now && events.active.contains(&Event::WitchesDance))
        .filter(|_| gs.witch.as_ref().is_some_and(all))
}

/// False if the witch refused something a short while ago, or rests.
fn is_open(gs: &GameState, play: &Settings, mem: &Memory, now: DateTime<Local>) -> bool {
    let refused = |c: &Command| matches!(c, Command::WitchDropCauldron { .. });
    gs.witch.is_some()
        && play.witch
        && play.witch_cauldron
        && !mem.disabled.contains(&Module::Witch)
        && !mem.rests(Module::Witch, now)
        && !mem.refused.iter().any(|r| refused(&r.command))
}

/// Whether this item goes into the cauldron because every item does now.
/// `cauldron_bubbling` means nothing then: sf-api derives it from the missing
/// wish of the day.
fn any_goes(gs: &GameState, play: &Settings, mem: &Memory, now: DateTime<Local>) -> bool {
    play.witch_dance && is_open(gs, play, mem, now) && dance(gs, now).is_some()
}

/// Items without a socket belong to the witch during the dance.
pub fn dances_with(
    gs: &GameState,
    play: &Settings,
    mem: &Memory,
    item: &Item,
    now: DateTime<Local>,
) -> bool {
    item.gem_slot.is_none() && any_goes(gs, play, mem, now)
}

/// Whether the cauldron takes this item now. It pays twice the price of the
/// shop (official FAQ, article 42), so nothing of that is sold.
pub fn takes(
    gs: &GameState,
    play: &Settings,
    mem: &Memory,
    item: &Item,
    now: DateTime<Local>,
) -> bool {
    let Some(slot) = item.typ.equipment_slot() else {
        return false;
    };
    let wish = gs
        .witch
        .as_ref()
        .is_some_and(|w| !w.cauldron_bubbling && w.required_item == Some(slot));
    is_open(gs, play, mem, now) && (wish || any_goes(gs, play, mem, now))
}

/// The toilet takes one item a day.
fn toilet_waits(gs: &GameState, play: &Settings, mem: &Memory) -> bool {
    let refused = |c: &Command| matches!(c, Command::ToiletDrop { .. });
    has_toilet(gs, play)
        && gs
            .tavern
            .toilet
            .as_ref()
            .is_some_and(|t| t.sacrifices_left > 0)
        && !mem.refused.iter().any(|r| refused(&r.command))
}
fn has_toilet(gs: &GameState, play: &Settings) -> bool {
    let open = gs.tavern.toilet.as_ref().is_some_and(|t| t.aura > 0);
    play.toilet && play.toilet_drop && open && gs.character.level >= TOILET_LEVEL
}

/// Someone will have a better use for spare items than the shop.
pub fn wants_stock(gs: &GameState, play: &Settings, mem: &Memory) -> bool {
    let cauldron = gs.witch.is_some()
        && play.witch
        && play.witch_cauldron
        && !mem.disabled.contains(&Module::Witch);
    cauldron || has_toilet(gs, play) || gems::can_dismantle(gs, play)
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let Some(w) = &gs.witch else {
        return nothing("the witch is still locked");
    };
    let (c, play) = (&gs.character, &cfg.play);
    let mut wanted = items::spare_gear(gs, play);
    // The last one is for the toilet, that brings more than gold.
    if any_goes(gs, play, mem, now) && !(wanted.len() == 1 && toilet_waits(gs, play, mem)) {
        // Items with a socket are for the others, unless the room is needed.
        if wanted.iter().any(|(_, i)| i.gem_slot.is_none()) || !items::is_tight(gs, play) {
            wanted.retain(|(_, i)| i.gem_slot.is_none());
        }
    } else {
        wanted.retain(|(_, i)| w.required_item == i.typ.equipment_slot());
    }
    let wanted = wanted
        .into_iter()
        .find(|(_, i)| takes(gs, play, mem, i, now));
    if let Some((item_pos, item)) = wanted {
        return act(
            format!("Throw {:?} into the cauldron", item.typ),
            Command::WitchDropCauldron { item_pos },
        );
    }
    let silver = c.silver.saturating_sub(play.silver_reserve);
    let dear = play.witch_max_price > 0 && w.enchantment_price > play.witch_max_price;
    if play.witch_enchant && !dear && w.enchantment_price <= silver {
        let chosen = ENCHANTMENTS
            .iter()
            .filter(|e| play.witch_enchants.contains(e));
        for e in chosen.copied() {
            let (Some(enchantment), Some(item)) =
                (w.enchantments[e], &c.equipment.0[e.equipment_slot()])
            else {
                continue;
            };
            let command = Command::WitchEnchant { enchantment };
            // The enchantment is lost together with the item.
            if item.enchantment.is_none()
                && (item.is_epic() || !play.witch_epic_only)
                && !mem.refused(&command)
            {
                return act(
                    format!("Enchant with {e:?} for {}", gold(w.enchantment_price)),
                    command,
                );
            }
        }
    }
    nothing("nothing due at the witch")
}

pub fn toilet(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let Some(t) = &gs.tavern.toilet else {
        return nothing("the toilet is still locked");
    };
    if gs.character.level < TOILET_LEVEL {
        return nothing("the toilet is still locked");
    }
    if t.aura == 0 && t.mana_total == 0 {
        if mem.refused(&Command::ToiletOpen) {
            return nothing("the toilet is still locked");
        }
        return act("Open the toilet door", Command::ToiletOpen);
    }
    if cfg.play.toilet_flush
        && t.mana_total > 0
        && t.mana_currently >= t.mana_total
        && gs.character.inventory.free_slot().is_some()
    {
        return act("Flush the toilet", Command::ToiletFlush);
    }
    if cfg.play.toilet_drop && t.sacrifices_left > 0 {
        let mut spare = items::spare_gear(gs, &cfg.play);
        // What the witch does not want so much comes first.
        spare.sort_by_key(|(_, i)| dances_with(gs, &cfg.play, mem, i, now));
        let next = spare
            .into_iter()
            .map(|(item_pos, item)| (Command::ToiletDrop { item_pos }, item))
            .find(|(command, _)| !mem.refused(command));
        if let Some((command, item)) = next {
            return act(format!("Throw {:?} into the toilet", item.typ), command);
        }
        return nothing("no spare item for the toilet");
    }
    nothing("the toilet is done for today")
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;
    use sf_api::gamestate::{
        items::{EquipmentSlot, GemSlot},
        tavern::Toilet,
        unlockables::Witch,
    };

    /// The worn weapon once more in the backpack, so it is no upgrade.
    fn with_spare() -> GameState {
        let mut gs = state();
        gs.character.level = 120;
        gs.character.inventory.backpack.fill(None);
        gs.character.inventory.backpack[0] =
            gs.character.equipment.0[EquipmentSlot::Weapon].clone();
        gs
    }
    fn command(d: Decision) -> Option<Command> {
        match d {
            Decision::Do(a) => Some(a.command),
            _ => None,
        }
    }

    #[test]
    fn the_cauldron_gets_only_the_wanted_junk() {
        let (mut gs, cfg, mem) = (with_spare(), cfg(), Memory::default());
        assert_eq!(command(decide(&gs, &cfg, &mem, Local::now())), None);
        gs.witch = Some(Witch {
            enchantment_price: u64::MAX,
            required_item: Some(EquipmentSlot::Hat),
            ..Witch::default()
        });
        assert_eq!(command(decide(&gs, &cfg, &mem, Local::now())), None);
        gs.witch.as_mut().unwrap().required_item = Some(EquipmentSlot::Weapon);
        assert!(matches!(
            command(decide(&gs, &cfg, &mem, Local::now())),
            Some(Command::WitchDropCauldron { .. })
        ));
        // Epics are never junk.
        gs.character.inventory.backpack[0]
            .as_mut()
            .unwrap()
            .model_id = 55;
        assert_eq!(command(decide(&gs, &cfg, &mem, Local::now())), None);
    }

    #[test]
    fn the_toilet_opens_flushes_and_takes_one_item() {
        let (mut gs, cfg, mem) = (with_spare(), cfg(), Memory::default());
        let set = |gs: &mut GameState, aura, mana_currently, mana_total, sacrifices_left| {
            gs.tavern.toilet = Some(Toilet {
                aura,
                mana_currently,
                mana_total,
                sacrifices_left,
            })
        };
        set(&mut gs, 0, 0, 0, 1);
        assert_eq!(
            command(toilet(&gs, &cfg, &mem, Local::now())),
            Some(Command::ToiletOpen)
        );
        set(&mut gs, 3, 100, 100, 1);
        assert_eq!(
            command(toilet(&gs, &cfg, &mem, Local::now())),
            Some(Command::ToiletFlush)
        );
        set(&mut gs, 3, 10, 100, 1);
        assert!(matches!(
            command(toilet(&gs, &cfg, &mem, Local::now())),
            Some(Command::ToiletDrop { .. })
        ));
        set(&mut gs, 3, 10, 100, 0);
        assert_eq!(command(toilet(&gs, &cfg, &mem, Local::now())), None);
        gs.character.level = 50;
        set(&mut gs, 0, 0, 0, 1);
        assert_eq!(command(toilet(&gs, &cfg, &mem, Local::now())), None);
    }

    #[test]
    fn only_chosen_enchantments_are_bought() {
        let (mut gs, mut cfg) = (state(), cfg());
        (cfg.play.silver_reserve, cfg.play.witch_epic_only) = (0, false);
        gs.character.silver = 1000;
        for item in gs.character.equipment.0.values_mut().flatten() {
            item.enchantment = None;
        }
        let mut w = Witch {
            enchantment_price: 10,
            ..Witch::default()
        };
        let mut all = state().witch.unwrap_or_default().enchantments;
        let id: sf_api::gamestate::unlockables::EnchantmentIdent =
            serde_json::from_value(serde_json::json!(2)).unwrap();
        for e in ENCHANTMENTS {
            all[e] = Some(id);
        }
        w.enchantments = all;
        gs.witch = Some(w);
        let buys =
            |cfg: &Config| command(decide(&gs, cfg, &Memory::default(), Local::now())).is_some();
        assert!(buys(&cfg));
        cfg.play.witch_enchants.clear();
        assert!(!buys(&cfg));
    }

    /// Spare weapons in ten places. `sockets` tells which of them have one.
    fn at_the_dance(sockets: &[bool]) -> GameState {
        let mut gs = with_spare();
        let mut item = gs.character.inventory.backpack[0].clone().unwrap();
        let mut bag: Vec<_> = sockets
            .iter()
            .map(|socket| {
                item.gem_slot = socket.then_some(GemSlot::Empty);
                Some(item.clone())
            })
            .collect();
        bag.resize(10, None);
        gs.character.inventory.backpack = bag;
        let mut w = Witch {
            // This is how sf-api reads a day without a wish.
            cauldron_bubbling: true,
            enchantment_price: u64::MAX,
            ..Witch::default()
        };
        let id: sf_api::gamestate::unlockables::EnchantmentIdent =
            serde_json::from_value(serde_json::json!(2)).unwrap();
        for e in ENCHANTMENTS {
            w.enchantments[e] = Some(id);
        }
        gs.witch = Some(w);
        gs.specials.events.active.insert(Event::WitchesDance);
        gs.specials.events.ends = Some(Local::now() + chrono::Duration::hours(1));
        gs
    }
    fn thrown(gs: &GameState, cfg: &Config, mem: &Memory) -> Option<usize> {
        match command(decide(gs, cfg, mem, Local::now())) {
            Some(cmd @ Command::WitchDropCauldron { item_pos }) => {
                assert!(super::super::spares_items(&cmd, gs, &cfg.play));
                Some(item_pos.position)
            }
            None => None,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn at_the_dance_items_without_a_socket_go_first() {
        let (cfg, mem) = (cfg(), Memory::default());
        let mut gs = at_the_dance(&[true, false, true]);
        assert_eq!(thrown(&gs, &cfg, &mem), Some(1));
        // Those with a socket stay while there is room.
        assert_eq!(thrown(&at_the_dance(&[true; 3]), &cfg, &mem), None);
        assert_eq!(thrown(&at_the_dance(&[true; 6]), &cfg, &mem), Some(0));

        // Not after the event, without all the scrolls or if it is off.
        gs.specials.events.ends = Some(Local::now() - chrono::Duration::hours(1));
        assert_eq!(thrown(&gs, &cfg, &mem), None);
        let mut gs = at_the_dance(&[false]);
        let mut off = cfg.clone();
        off.play.witch_dance = false;
        assert_eq!(thrown(&gs, &off, &mem), None);
        gs.witch.as_mut().unwrap().enchantments[ENCHANTMENTS[0]] = None;
        assert_eq!(thrown(&gs, &cfg, &mem), None);
    }

    #[test]
    fn the_last_spare_item_is_for_the_toilet() {
        let (cfg, mut mem) = (cfg(), Memory::default());
        let mut gs = at_the_dance(&[false]);
        gs.tavern.toilet = Some(Toilet {
            aura: 3,
            mana_currently: 10,
            mana_total: 100,
            sacrifices_left: 1,
        });
        assert_eq!(thrown(&gs, &cfg, &mem), None);
        let Some(drop) = command(toilet(&gs, &cfg, &mem, Local::now())) else {
            panic!()
        };
        mem.refuse(super::super::tests::refusal(drop));
        assert_eq!(thrown(&gs, &cfg, &mem), Some(0));
    }

    #[test]
    fn spare_items_wait_for_the_witch_and_are_sold_when_it_gets_tight() {
        let (cfg, mut mem) = (cfg(), Memory::default());
        let sells = |gs: &GameState, mem: &Memory| {
            command(items::decide(gs, &cfg.play, mem, Local::now())).is_some()
        };
        let quiet = |n| {
            let mut gs = at_the_dance(&vec![false; n]);
            gs.specials.events.active.clear();
            gs
        };
        assert!(!sells(&quiet(5), &mem));
        assert!(sells(&quiet(6), &mem));
        let mut alone = quiet(5);
        alone.witch = None;
        assert!(sells(&alone, &mem));
        // The cauldron pays more, but not if it refuses.
        let gs = at_the_dance(&[false; 6]);
        assert!(!sells(&gs, &mem));
        let Some(drop) = command(decide(&gs, &cfg, &mem, Local::now())) else {
            panic!()
        };
        mem.refuse(super::super::tests::refusal(drop));
        assert_eq!(thrown(&gs, &cfg, &mem), None);
        assert!(sells(&gs, &mem));
    }
}
