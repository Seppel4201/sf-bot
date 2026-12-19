//! Backpack: drink potions, wear better gear, sell the rest.
use super::{act, gems, nothing, Decision};
use crate::{profiles::profile, settings::Settings};
use chrono::{DateTime, Local};
use sf_api::{
    command::{AttributeType, Command},
    gamestate::{
        character::{Character, Class},
        dungeons::CompanionClass,
        items::{GemSlot, Item, ItemType, PlayerItemPosition, Potion, PotionType},
        GameState,
    },
};

pub fn score(item: &Item, class: Class, play: &Settings) -> f64 {
    let main = profile(class).main;
    let weight = |percent: u8| f64::from(percent) / 100.0;
    let mut s = f64::from(item.attributes[main])
        + f64::from(item.attributes[AttributeType::Constitution]) * weight(play.item_constitution)
        + f64::from(item.attributes[AttributeType::Luck]) * weight(play.item_luck)
        + f64::from(item.armor()) * weight(play.item_armor);
    match item.typ {
        ItemType::Weapon { min_dmg, max_dmg } => {
            s += f64::from(min_dmg + max_dmg) / 2.0 * 2.0;
        }
        ItemType::Shield { block_chance } => s += f64::from(block_chance) * 0.3,
        _ => {}
    }
    if let Some(GemSlot::Filled(gem)) = &item.gem_slot {
        let times = if item.typ.is_weapon() { 2.0 } else { 1.0 };
        s += gems::score(gem, class, play) * times;
    }
    s
}

pub fn should_drink(c: &Character, potion: &Potion, play: &Settings, now: DateTime<Local>) -> bool {
    let wanted = play.potions(c.class);
    if !wanted.iter().any(|a| PotionType::from(*a) == potion.typ) {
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
        Some(old) => old.size < potion.size,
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

/// Never sold, sacrificed or thrown into a cauldron.
pub fn is_protected(item: &Item, play: &Settings) -> bool {
    (play.protect_epics && (item.is_epic() || item.is_legendary()))
        || (play.protect_gems && matches!(item.gem_slot, Some(GemSlot::Filled(_))))
        || gems::holds_precious_gem(item)
}

/// Better than what one of the companions wears. The bot does not dress them,
/// but their next item should not be sold.
fn helps_companion(gs: &GameState, item: &Item, play: &Settings) -> bool {
    let Some(slot) = item.typ.equipment_slot() else {
        return false;
    };
    gs.dungeons.companions.iter().flatten().any(|(who, x)| {
        let class = match who {
            CompanionClass::Warrior => Class::Warrior,
            CompanionClass::Mage => Class::Mage,
            CompanionClass::Scout => Class::Scout,
        };
        let worn = x.equipment.0[slot].as_ref();
        // Without the tower there are companions with level 0.
        x.level > 0
            && item.can_be_equipped_by(class)
            && worn.is_none_or(|w| better(item, w, class, play))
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

pub fn decide(gs: &GameState, play: &Settings, now: DateTime<Local>) -> Decision {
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
        if is_upgrade(c, item, play) {
            if !play.equip_items {
                continue;
            }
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
        if let Some((item_pos, item)) = junk(gs, play).into_iter().next() {
            let value = score(item, c.class, play);
            return act(
                format!("Sell {}, score {value:.1}", slot_name(item)),
                Command::SellShop {
                    item_pos,
                    item_ident: item.command_ident(),
                },
            );
        }
    }
    nothing("backpack is sorted")
}

#[cfg(test)]
mod tests {
    use super::super::tests::state;
    use super::*;
    use sf_api::gamestate::items::{EquipmentSlot, PotionSize};

    fn weapon(gs: &GameState, min_dmg: u32, max_dmg: u32) -> Item {
        let mut i = gs.character.equipment.0[EquipmentSlot::Weapon]
            .clone()
            .unwrap();
        i.typ = ItemType::Weapon { min_dmg, max_dmg };
        i
    }
    fn command(gs: &GameState) -> Option<Command> {
        match decide(gs, &Settings::default(), Local::now()) {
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
}
