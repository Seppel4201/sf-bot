//! Backpack: drink potions, wear better gear, give away the rest.
//!
//! Spare items wait in the backpack while there is room, because the cauldron
//! pays twice the price and the toilet and the blacksmith want some every day.
//! If it gets full, they are sold. If that is not enough, some of the
//! protected things go too, see `Release`.
use super::{act, gems, nothing, tasks, witch, Decision, Memory};
use crate::{
    profiles::profile,
    settings::{Release, Settings},
};
use chrono::{DateTime, Local};
use sf_api::{
    command::Command,
    gamestate::{
        character::{Character, Class},
        dungeons::CompanionClass,
        items::{
            Equipment, Gem, GemSlot, GemType, Item, ItemType, PlayerItemPosition, Potion,
            PotionType,
        },
        GameState,
    },
};

pub fn score(item: &Item, class: Class, play: &Settings) -> f64 {
    let weight = |percent: u8| f64::from(percent) / 100.0;
    let weights = [
        100,
        play.item_constitution,
        play.item_luck,
        play.item_side1,
        play.item_side2,
    ];
    let mut s: f64 = Settings::attributes(class)
        .into_iter()
        .zip(weights)
        .map(|(a, w)| f64::from(item.attributes[a]) * weight(w))
        .sum();
    s += f64::from(item.armor()) * weight(play.item_armor);
    match item.typ {
        ItemType::Weapon { min_dmg, max_dmg } => {
            s += f64::from(min_dmg + max_dmg) * weight(play.item_damage);
        }
        ItemType::Shield { block_chance } => s += f64::from(block_chance) * weight(play.item_block),
        _ => {}
    }
    if let Some(GemSlot::Filled(gem)) = &item.gem_slot {
        let times = if item.typ.is_weapon() { 2.0 } else { 1.0 };
        s += gems::score(gem, class, play) * times;
    }
    s
}

fn drinkable(c: &Character, potion: &Potion, play: &Settings) -> bool {
    let rule = play.potions.rule(c.class, potion.typ);
    play.drink_potions && rule.drink && rule.drink_from.accepts(potion.size)
}

/// A potion the bot would never drink, if the user wants those sold.
pub fn is_spare_potion(c: &Character, item: &Item, play: &Settings) -> bool {
    matches!(&item.typ, ItemType::Potion(p)
        if play.drink_potions
            && play.potions.rule(c.class, p.typ).sell
            && !drinkable(c, p, play))
}

/// Worth buying at this price: to drink it now, or for the stock.
pub fn wants_potion(
    c: &Character,
    potion: &Potion,
    price: u64,
    play: &Settings,
    now: DateTime<Local>,
) -> bool {
    let rule = play.potions.rule(c.class, potion.typ);
    let dear = (rule.max_price > 0 && price > rule.max_price)
        || u128::from(price) * 100 > u128::from(c.silver) * u128::from(rule.max_share);
    if !rule.buy || dear || !rule.buy_from.accepts(potion.size) || !drinkable(c, potion, play) {
        return false;
    }
    let stock = c.inventory.iter().filter(|(_, i)| {
        i.is_some_and(|i| {
            matches!(&i.typ, ItemType::Potion(p) if p.typ == potion.typ && drinkable(c, p, play))
        })
    });
    should_drink(c, potion, play, now) || stock.count() < usize::from(rule.stock)
}

pub fn should_drink(c: &Character, potion: &Potion, play: &Settings, now: DateTime<Local>) -> bool {
    if !drinkable(c, potion, play) {
        return false;
    }
    let active: Vec<_> = c
        .active_potions
        .iter()
        .flatten()
        .filter(|p| p.expires.is_none_or(|t| t > now))
        .collect();
    match active.iter().find(|p| p.typ == potion.typ) {
        // Only ever replace a weaker one.
        Some(old) => play.potions.rule(c.class, potion.typ).replace && old.size < potion.size,
        None => active.len() < 3,
    }
}

/// Whether `new` should replace `old`. Armor grows much faster with the level
/// than attributes, so an item without the main attribute never replaces one
/// that has it, whatever the scores say.
fn better(new: &Item, old: &Item, class: Class, play: &Settings) -> bool {
    let has_main = |i: &Item| i.attributes[profile(class).main] > 0;
    (has_main(new) || !has_main(old)) && score(new, class, play) > score(old, class, play)
}

/// Whether a backpack item is better than the worn one.
pub fn is_upgrade(c: &Character, item: &Item, play: &Settings) -> bool {
    let Some(slot) = item.typ.equipment_slot() else {
        return false;
    };
    let usable =
        item.can_be_equipped_by(c.class) && (!item.typ.is_shield() || c.class.can_wear_shield());
    let old = c.equipment.0[slot].as_ref();
    usable && old.is_none_or(|old| better(item, old, c.class, play))
}

/// Whether the bot may put it on now. An upgrade that has to stay off is still
/// kept, the user decides.
pub fn should_equip(c: &Character, item: &Item, play: &Settings) -> bool {
    let Some(slot) = item.typ.equipment_slot() else {
        return false;
    };
    if !is_upgrade(c, item, play) || play.equip_skip.contains(&slot) {
        return false;
    }
    c.equipment.0[slot].as_ref().is_none_or(|old| {
        let least = score(old, c.class, play) * (1.0 + f64::from(play.equip_min_gain) / 100.0);
        score(item, c.class, play) > least
            && (play.equip_over_gem || !gems::holds_precious_gem(old))
            && (play.equip_over_enchant || old.enchantment.is_none())
    })
}
/// Never sold, sacrificed or thrown into a cauldron, however full it gets.
fn is_untouchable(item: &Item, play: &Settings) -> bool {
    let kept = |slot| play.never_sell.contains(&slot);
    (play.protect_legendary && item.is_legendary())
        || (play.protect_enchanted && item.enchantment.is_some())
        || item.typ.equipment_slot().is_some_and(kept)
        || gems::holds_precious_gem(item)
}
fn is_kept_epic(item: &Item, play: &Settings) -> bool {
    play.protect_epics && item.is_epic() && !item.is_legendary()
}
/// The ordinary gem that protects this item.
fn kept_gem<'a>(item: &'a Item, play: &Settings) -> Option<&'a Gem> {
    match &item.gem_slot {
        Some(GemSlot::Filled(gem)) if play.protect_gems => Some(gem),
        _ => None,
    }
}
/// Not given away while there is enough room.
pub fn is_protected(item: &Item, play: &Settings) -> bool {
    is_untouchable(item, play) || is_kept_epic(item, play) || kept_gem(item, play).is_some()
}

fn class_of(who: CompanionClass) -> Class {
    match who {
        CompanionClass::Warrior => Class::Warrior,
        CompanionClass::Mage => Class::Mage,
        CompanionClass::Scout => Class::Scout,
    }
}

/// Better than what one of the companions wears. The bot does not dress them,
/// but their next item should not be sold. Only the best one for each place,
/// otherwise the backpack fills up with them.
fn helps_companion(gs: &GameState, item: &Item, play: &Settings) -> bool {
    let Some(slot) = item.typ.equipment_slot() else {
        return false;
    };
    gs.dungeons.companions.iter().flatten().any(|(who, x)| {
        let class = class_of(who);
        let worn = x.equipment.0[slot].as_ref();
        // Without the tower there are companions with level 0.
        play.keep_for.contains(&who)
            && x.level > 0
            && item.can_be_equipped_by(class)
            && worn.is_none_or(|w| {
                let least = score(w, class, play) * (1.0 + f64::from(play.keep_for_gain) / 100.0);
                better(item, w, class, play) && score(item, class, play) > least
            })
            && !gs.character.inventory.iter().any(|(_, other)| {
                other.is_some_and(|o| {
                    o.typ.equipment_slot() == Some(slot)
                        && o.can_be_equipped_by(class)
                        // That one will be worn by the character.
                        && !is_upgrade(&gs.character, o, play)
                        && better(o, item, class, play)
                })
            })
    })
}

/// Equipment that nobody will ever wear and that is not protected.
pub fn is_junk(gs: &GameState, item: &Item, play: &Settings) -> bool {
    let c = &gs.character;
    item.typ.equipment_slot().is_some()
        && !is_upgrade(c, item, play)
        && !is_protected(item, play)
        && !helps_companion(gs, item, play)
}

/// Fewer free places than the user wants. A small backpack needs only half.
pub fn is_tight(gs: &GameState, play: &Settings) -> bool {
    let bag = &gs.character.inventory;
    let wanted = usize::from(play.bag_free).min(bag.backpack.len().div_ceil(2));
    bag.count_free_slots() < wanted
}

/// No socket is empty and every gem in them is at least as good.
fn is_weak_gem(gem: &Gem, worn: &Equipment, class: Class, play: &Settings) -> bool {
    let value = gems::score(gem, class, play);
    let mut sockets = worn
        .0
        .values()
        .flatten()
        .filter_map(|i| i.gem_slot.as_ref())
        .peekable();
    value == 0.0
        || sockets.peek().is_some()
            && sockets.all(|s| match s {
                GemSlot::Filled(old) => gems::score(old, class, play) >= value,
                GemSlot::Empty => false,
            })
}

/// Which rule lets this protected thing go if the backpack is nearly full.
pub fn release(gs: &GameState, item: &Item, play: &Settings) -> Option<Release> {
    let c = &gs.character;
    let may = |r| play.bag_release.contains(&r).then_some(r);
    // Companions are dressed by hand, so their gems only count if they come first.
    let weak = |gem: &Gem| {
        let team = gs.dungeons.companions.iter().flatten();
        is_weak_gem(gem, &c.equipment, c.class, play)
            && (may(Release::Companions).is_some()
                || team
                    .filter(|(who, x)| play.keep_for.contains(who) && x.level > 0)
                    .all(|(who, x)| is_weak_gem(gem, &x.equipment, class_of(who), play)))
    };
    match &item.typ {
        ItemType::Potion(p) => {
            let useless =
                play.drink_potions && p.typ != PotionType::EternalLife && !drinkable(c, p, play);
            return may(Release::Potions).filter(|_| useless);
        }
        ItemType::Gem(gem) => {
            let precious = matches!(gem.typ, GemType::Legendary | GemType::All);
            return may(Release::Gems).filter(|_| !precious && weak(gem));
        }
        _ => {}
    }
    let slot = item.typ.equipment_slot()?;
    if is_upgrade(c, item, play) || is_untouchable(item, play) {
        return None;
    }
    let mut rule = None;
    if let Some(gem) = kept_gem(item, play) {
        rule = Some(may(Release::Gems).filter(|_| weak(gem))?);
    }
    let helps = helps_companion(gs, item, play);
    if helps {
        rule = Some(may(Release::Companions)?);
    }
    if is_kept_epic(item, play) {
        let replaced = c.equipment.0[slot].as_ref().is_some_and(Item::is_epic);
        rule = Some(may(Release::Epics).filter(|_| replaced && !helps)?);
    }
    rule
}

/// Whether this backpack item may leave the bot in the current state.
pub fn may_go(gs: &GameState, item: &Item, play: &Settings) -> bool {
    is_junk(gs, item, play) || (is_tight(gs, play) && release(gs, item, play).is_some())
}

/// What may go now, best first: junk, and if there is none but the backpack is
/// nearly full, the first kind that is released.
pub fn spare<'a>(gs: &'a GameState, play: &Settings) -> Vec<(PlayerItemPosition, &'a Item)> {
    spare_of(gs, play, |_| true)
}

/// The same for the witch, the toilet and the blacksmith, who only take gear.
pub fn spare_gear<'a>(gs: &'a GameState, play: &Settings) -> Vec<(PlayerItemPosition, &'a Item)> {
    spare_of(gs, play, |i| i.typ.equipment_slot().is_some())
}

fn spare_of<'a>(
    gs: &'a GameState,
    play: &Settings,
    wanted: impl Fn(&Item) -> bool,
) -> Vec<(PlayerItemPosition, &'a Item)> {
    // Junk is always gear.
    let list = junk(gs, play);
    if !list.is_empty() || !is_tight(gs, play) {
        return list;
    }
    let mut list: Vec<_> = gs
        .character
        .inventory
        .iter()
        .filter_map(|(pos, i)| Some((release(gs, i?, play)?, pos.into(), i?)))
        .filter(|(_, _, i)| wanted(i))
        .collect();
    list.sort_by_key(|(rule, _, i)| (*rule as u8, i.price));
    let first = list.first().map(|(rule, ..)| *rule);
    list.retain(|(rule, ..)| Some(*rule) == first);
    list.into_iter().map(|(_, pos, i)| (pos, i)).collect()
}

/// Why something is still in the backpack, for the user.
pub fn why_kept(gs: &GameState, item: &Item, play: &Settings) -> &'static str {
    let gear = item.typ.equipment_slot().is_some();
    match &item.typ {
        ItemType::Potion(_) | ItemType::Gem(_) if may_go(gs, item, play) => "spare",
        ItemType::Potion(_) => "potion",
        ItemType::Gem(_) => "gem",
        _ if !gear => "other",
        _ if is_upgrade(&gs.character, item, play) => "upgrade",
        _ if may_go(gs, item, play) => "spare",
        _ if is_untouchable(item, play) => "rule",
        _ if is_kept_epic(item, play) => "epic",
        _ if kept_gem(item, play).is_some() => "with_gem",
        _ => "companion",
    }
}

fn slot_name(item: &Item) -> String {
    item.typ
        .equipment_slot()
        .map_or_else(String::new, |s| format!("{s:?}"))
}

/// Backpack items nobody needs, cheapest first.
pub fn junk<'a>(gs: &'a GameState, play: &Settings) -> Vec<(PlayerItemPosition, &'a Item)> {
    let c = &gs.character;
    let mut list: Vec<_> = c
        .inventory
        .iter()
        .filter_map(|(pos, i)| Some((pos.into(), i?)))
        .filter(|(_, i)| is_junk(gs, i, play))
        .collect();
    list.sort_by_key(|(_, i)| i.price);
    list
}

/// Sells what nobody has a better use for.
fn sell(gs: &GameState, play: &Settings, mem: &Memory, now: DateTime<Local>) -> Option<Decision> {
    let room = gs.character.inventory.count_free_slots() >= tasks::room(gs, play, now);
    if room && !is_tight(gs, play) && play.bag_stock && witch::wants_stock(gs, play, mem) {
        return None;
    }
    let (item_pos, item) = spare(gs, play)
        .into_iter()
        .find(|(_, i)| !witch::takes(gs, play, mem, i, now))?;
    let what = match &item.typ {
        ItemType::Potion(p) => format!("the {:?} {:?} potion", p.size, p.typ),
        ItemType::Gem(g) => format!("the {:?} gem ({})", g.typ, g.value),
        _ => {
            let value = score(item, gs.character.class, play);
            format!("{}, score {value:.1}", slot_name(item))
        }
    };
    Some(act(
        format!("Sell {what}"),
        Command::SellShop {
            item_pos,
            item_ident: item.command_ident(),
        },
    ))
}

pub fn decide(gs: &GameState, play: &Settings, mem: &Memory, now: DateTime<Local>) -> Decision {
    let c = &gs.character;
    for (pos, item) in c.inventory.iter() {
        let Some(item) = item else { continue };
        if let ItemType::Potion(p) = &item.typ {
            if should_drink(c, p, play, now) {
                return act(
                    format!("Drink {:?} {:?} potion", p.size, p.typ),
                    Command::UsePotion {
                        from: pos.into(),
                        item_ident: item.command_ident(),
                    },
                );
            }
            if play.sell_items && is_spare_potion(c, item, play) {
                return act(
                    format!("Sell the {:?} {:?} potion", p.size, p.typ),
                    Command::SellShop {
                        item_pos: pos.into(),
                        item_ident: item.command_ident(),
                    },
                );
            }
            continue;
        }
        // Keys, glasses, gems, the scrapbook and unknown things stay.
        let Some(slot) = item.typ.equipment_slot() else {
            continue;
        };
        let new = score(item, c.class, play);
        let old = c.equipment.0[slot]
            .as_ref()
            .map(|i| score(i, c.class, play));
        if play.equip_items && should_equip(c, item, play) {
            return act(
                format!("Equip {slot:?}, score {new:.1} over {old:?}"),
                Command::Equip {
                    from_pos: pos.into(),
                    to_slot: slot,
                    item_ident: item.command_ident(),
                },
            );
        }
    }
    if play.sell_items {
        if let Some(d) = sell(gs, play, mem, now) {
            return d;
        }
    }
    nothing("backpack is sorted")
}

#[cfg(test)]
mod tests {
    use super::super::tests::state;
    use super::*;
    use sf_api::{
        command::AttributeType,
        gamestate::items::{EquipmentSlot, PotionSize, PotionType},
    };

    fn weapon(gs: &GameState, min_dmg: u32, max_dmg: u32) -> Item {
        let mut i = gs.character.equipment.0[EquipmentSlot::Weapon]
            .clone()
            .unwrap();
        i.typ = ItemType::Weapon { min_dmg, max_dmg };
        i
    }
    fn command(gs: &GameState) -> Option<Command> {
        command_with(gs, &Settings::default())
    }
    fn command_with(gs: &GameState, play: &Settings) -> Option<Command> {
        match decide(gs, play, &Memory::default(), Local::now()) {
            Decision::Do(a) => Some(a.command),
            _ => None,
        }
    }

    #[test]
    fn score_uses_the_weights() {
        let gs = state();
        let mut i = weapon(&gs, 2, 6);
        assert_eq!(score(&i, Class::PlagueDoctor, &Settings::default()), 8.0);
        i.attributes[AttributeType::Dexterity] = 10;
        i.attributes[AttributeType::Constitution] = 10;
        i.attributes[AttributeType::Luck] = 10;
        i.attributes[AttributeType::Strength] = 99;
        assert!((score(&i, Class::PlagueDoctor, &Settings::default()) - 28.5).abs() < 1e-9);
    }

    /// Seen live: gloves with much armor but without the main attribute would
    /// have replaced epic ones.
    #[test]
    fn armor_does_not_replace_the_main_attribute() {
        let play = Settings::default();
        let mut gs = state();
        let mut gloves = weapon(&gs, 0, 0);
        gloves.typ = ItemType::Gloves;
        // The class of the copied weapon may not fit gloves.
        gloves.class = None;
        gloves.gem_slot = None;
        gloves.attributes = Default::default();
        let mut worn = gloves.clone();
        worn.type_specific_val = 692;
        worn.attributes[profile(gs.character.class).main] = 127;
        gloves.type_specific_val = 2057;
        gs.character.equipment.0[EquipmentSlot::Gloves] = Some(worn);
        assert!(!is_upgrade(&gs.character, &gloves, &play));
        gloves.attributes[profile(gs.character.class).main] = 127;
        assert!(is_upgrade(&gs.character, &gloves, &play));
    }

    #[test]
    fn equips_better_sells_worse_keeps_epics() {
        let mut gs = state();
        assert_eq!(command(&gs), None);
        gs.character.inventory.backpack[0] = Some(weapon(&gs, 5, 9));
        assert!(matches!(command(&gs), Some(Command::Equip { .. })));
        gs.character.inventory.backpack[0] = Some(weapon(&gs, 1, 2));
        assert!(matches!(command(&gs), Some(Command::SellShop { .. })));
        gs.character.inventory.backpack[0]
            .as_mut()
            .unwrap()
            .model_id = 50;
        assert_eq!(command(&gs), None);
    }

    #[test]
    fn items_for_a_companion_are_kept() {
        let mut gs = state();
        gs.character.inventory.backpack.fill(None);
        gs.character.inventory.backpack[0] = Some(weapon(&gs, 1, 2));
        let mut team: enum_map::EnumMap<_, sf_api::gamestate::dungeons::Companion> =
            Default::default();
        let mut sold = |gs: &mut GameState, level, worn| {
            let x = &mut team[CompanionClass::Scout];
            x.level = level;
            x.equipment.0[EquipmentSlot::Weapon] = worn;
            gs.dungeons.companions = Some(team.clone());
            matches!(command(gs), Some(Command::SellShop { .. }))
        };
        let (worse, better) = (weapon(&gs, 0, 1), weapon(&gs, 5, 9));
        let usable = worse.can_be_equipped_by(Class::Scout);
        assert!(sold(&mut gs, 0, None));
        assert_eq!(sold(&mut gs, 100, Some(worse)), !usable);
        assert!(sold(&mut gs, 100, Some(better)));
    }

    #[test]
    fn potions_follow_the_profile() {
        let potion = |typ, size| Potion {
            typ,
            size,
            expires: None,
        };
        let mut gs = state();
        let mut item = weapon(&gs, 1, 2);
        item.typ = ItemType::Potion(potion(PotionType::Dexterity, PotionSize::Small));
        gs.character.inventory.backpack[0] = Some(item.clone());
        assert!(matches!(command(&gs), Some(Command::UsePotion { .. })));
        // Never replace a stronger one.
        gs.character.active_potions[0] = Some(potion(PotionType::Dexterity, PotionSize::Large));
        assert_eq!(command(&gs), None);
        // Wrong attribute for this class: keep it.
        gs.character.active_potions[0] = None;
        item.typ = ItemType::Potion(potion(PotionType::Strength, PotionSize::Large));
        gs.character.inventory.backpack[0] = Some(item);
        assert_eq!(command(&gs), None);
    }

    #[test]
    fn potions_obey_size_stock_and_the_sell_switch() {
        let (mut gs, now) = (state(), Local::now());
        let potion = |typ, size| Potion {
            typ,
            size,
            expires: None,
        };
        let small = potion(PotionType::Dexterity, PotionSize::Small);
        let large = potion(PotionType::Dexterity, PotionSize::Large);
        let mut play = Settings::default();
        use crate::settings::MinSize;
        let c = &gs.character;
        assert!(should_drink(c, &small, &play, now));
        assert!(should_drink(
            c,
            &potion(PotionType::EternalLife, PotionSize::Large),
            &play,
            now
        ));
        play.potions.main.drink_from = MinSize::Large;
        assert!(!should_drink(c, &small, &play, now) && should_drink(c, &large, &play, now));

        // One is active, so more are only for the stock.
        gs.character.active_potions[0] = Some(large);
        assert!(!wants_potion(&gs.character, &large, 10, &play, now));
        play.potions.main.stock = 1;
        assert!(wants_potion(&gs.character, &large, 10, &play, now));
        // Price and size only limit buying.
        play.potions.main.max_price = 9;
        assert!(!wants_potion(&gs.character, &large, 10, &play, now));
        play.potions.main.max_price = 0;
        play.potions.main.max_share = 1;
        gs.character.silver = 900;
        assert!(!wants_potion(&gs.character, &large, 10, &play, now));
        gs.character.silver = 1000;
        assert!(wants_potion(&gs.character, &large, 10, &play, now));
        play.potions.main.buy = false;
        assert!(!wants_potion(&gs.character, &large, 10, &play, now));
        play.potions.main.buy = true;
        let mut item = weapon(&gs, 1, 2);
        item.typ = ItemType::Potion(large);
        gs.character.inventory.backpack.fill(None);
        gs.character.inventory.backpack[0] = Some(item.clone());
        assert!(!wants_potion(&gs.character, &large, 10, &play, now));

        // Wanted ones are never sold, the others only with the switch.
        play.potions.main.sell = true;
        play.potions.side1.sell = true;
        assert!(!is_spare_potion(&gs.character, &item, &play));
        item.typ = ItemType::Potion(potion(PotionType::Strength, PotionSize::Large));
        assert!(is_spare_potion(&gs.character, &item, &play));
        play.potions.side1.sell = false;
        assert!(!is_spare_potion(&gs.character, &item, &play));
    }

    #[test]
    fn places_gain_and_gems_can_keep_an_item_on() {
        use sf_api::gamestate::items::{Gem, GemType};
        let mut gs = state();
        let new = weapon(&gs, 50, 60);
        let mut play = Settings::default();
        assert!(should_equip(&gs.character, &new, &play));
        play.equip_skip = vec![EquipmentSlot::Weapon];
        assert!(!should_equip(&gs.character, &new, &play));
        // It stays an upgrade, so nobody sells it.
        assert!(!is_junk(&gs, &new, &play));
        play.equip_skip.clear();
        gs.character.equipment.0[EquipmentSlot::Weapon] = Some(weapon(&gs, 48, 58));
        play.equip_min_gain = 20;
        assert!(!should_equip(&gs.character, &new, &play));
        play.equip_min_gain = 0;
        assert!(should_equip(&gs.character, &new, &play));
        let mut precious = weapon(&gs, 1, 2);
        precious.gem_slot = Some(GemSlot::Filled(Gem {
            typ: GemType::Legendary,
            value: 1,
        }));
        gs.character.equipment.0[EquipmentSlot::Weapon] = Some(precious);
        assert!(!should_equip(&gs.character, &new, &play));
        play.equip_over_gem = true;
        assert!(should_equip(&gs.character, &new, &play));

        let mut junk = weapon(&gs, 0, 1);
        junk.gem_slot = None;
        assert!(!is_protected(&junk, &play));
        play.never_sell = vec![EquipmentSlot::Weapon];
        assert!(is_protected(&junk, &play));
    }

    /// Nothing but `item` in a backpack with this many places.
    fn full_of(item: &Item, places: usize) -> GameState {
        let mut gs = state();
        gs.character.inventory.backpack = vec![Some(item.clone()); places];
        gs
    }

    #[test]
    fn a_full_backpack_gives_up_protected_things_in_order() {
        use crate::settings::Release as R;
        use sf_api::gamestate::items::{Gem, GemType};
        let base = weapon(&state(), 0, 1);
        let gem = |typ, value| Gem { typ, value };
        let potion = |typ| {
            let size = PotionSize::Large;
            let expires = None;
            Item {
                typ: ItemType::Potion(Potion { typ, size, expires }),
                ..base.clone()
            }
        };
        let holding = |g| Item {
            gem_slot: Some(GemSlot::Filled(g)),
            ..base.clone()
        };
        let mut gs = full_of(&base, 10);
        let play = Settings::default();
        // One socket, with a gem that is better than the small ones.
        gs.character.equipment.0[EquipmentSlot::Weapon] =
            Some(holding(gem(GemType::Dexterity, 50)));
        let rule = |gs: &GameState, i: &Item, play: &Settings| release(gs, i, play);

        let strength = potion(PotionType::Strength);
        assert_eq!(rule(&gs, &strength, &play), Some(R::Potions));
        assert_eq!(rule(&gs, &potion(PotionType::Dexterity), &play), None);
        assert_eq!(rule(&gs, &potion(PotionType::EternalLife), &play), None);

        let loose = |g| Item {
            typ: ItemType::Gem(g),
            ..base.clone()
        };
        for item in [&loose as &dyn Fn(Gem) -> Item, &holding] {
            assert_eq!(
                rule(&gs, &item(gem(GemType::Dexterity, 9)), &play),
                Some(R::Gems)
            );
            assert_eq!(rule(&gs, &item(gem(GemType::Dexterity, 90)), &play), None);
            assert_eq!(rule(&gs, &item(gem(GemType::Legendary, 1)), &play), None);
        }

        let mut epic = base.clone();
        epic.model_id = 50;
        epic.gem_slot = None;
        let brave = Settings {
            bag_release: vec![R::Epics],
            ..Settings::default()
        };
        assert_eq!(rule(&gs, &epic, &play), None);
        // Only if an epic is worn there.
        assert_eq!(rule(&gs, &epic, &brave), None);
        gs.character.equipment.0[EquipmentSlot::Weapon]
            .as_mut()
            .unwrap()
            .model_id = 50;
        assert_eq!(rule(&gs, &epic, &brave), Some(R::Epics));
        epic.model_id = 200;
        assert_eq!(rule(&gs, &epic, &brave), None);

        // With room nothing protected goes. Without it the potions go first.
        let mut bag = vec![None; 10];
        bag[0] = Some(holding(gem(GemType::Dexterity, 9)));
        bag[1] = Some(strength.clone());
        gs.character.inventory.backpack = bag.clone();
        assert_eq!(command_with(&gs, &play), None);
        assert!(!may_go(&gs, &strength, &play));
        for place in &mut bag[2..6] {
            *place = Some(Item {
                typ: ItemType::Scrapbook,
                ..base.clone()
            });
        }
        gs.character.inventory.backpack = bag;
        assert!(is_tight(&gs, &play));
        let sold = |gs: &GameState| match command_with(gs, &play) {
            Some(cmd @ Command::SellShop { item_pos, .. }) => {
                assert!(super::super::spares_items(&cmd, gs, &play));
                Some(item_pos.position)
            }
            None => None,
            other => panic!("{other:?}"),
        };
        assert_eq!(sold(&gs), Some(1));
        gs.character.inventory.backpack[1] = gs.character.inventory.backpack[2].clone();
        assert_eq!(sold(&gs), Some(0));
        gs.character.inventory.backpack[0] = gs.character.inventory.backpack[2].clone();
        assert_eq!(sold(&gs), None);
    }

    #[test]
    fn only_the_best_item_for_a_companion_is_kept() {
        let mut gs = state();
        let c = &gs.character;
        let class = Class::Scout;
        let mut old = weapon(&gs, 0, 1);
        old.gem_slot = None;
        old.class = Some(class);
        let mut team: enum_map::EnumMap<_, sf_api::gamestate::dungeons::Companion> =
            Default::default();
        team[CompanionClass::Scout].level = 100;
        team[CompanionClass::Scout].equipment.0[EquipmentSlot::Weapon] = Some(old.clone());
        assert_ne!(c.class, class);
        let with = |max_dmg| {
            let mut i = old.clone();
            i.typ = ItemType::Weapon {
                min_dmg: 1,
                max_dmg,
            };
            i
        };
        gs.dungeons.companions = Some(team);
        let (good, best) = (with(5), with(50));
        gs.character.inventory.backpack = vec![None; 10];
        gs.character.inventory.backpack[0] = Some(good.clone());
        let play = Settings::default();
        assert!(!is_junk(&gs, &good, &play));
        gs.character.inventory.backpack[1] = Some(best.clone());
        assert!(is_junk(&gs, &good, &play) && !is_junk(&gs, &best, &play));
        assert_eq!(why_kept(&gs, &best, &play), "companion");
    }
}
