//! Puts gems from the backpack into empty sockets. Filled sockets are never
//! touched, because the old gem might be lost.
use super::{act, nothing, Decision};
use crate::{profiles::profile, settings::Settings};
use sf_api::{
    command::{AttributeType, Command},
    gamestate::{
        character::Class,
        items::{EquipmentSlot, Gem, GemSlot, GemType, Item, ItemType},
        GameState,
    },
};

/// Value with the same weights as item scores. sf-api counts a legendary gem
/// as main attribute plus constitution.
pub fn score(gem: &Gem, class: Class, play: &Settings) -> f64 {
    let main = profile(class).main;
    let con = f64::from(play.item_constitution) / 100.0;
    let luck = f64::from(play.item_luck) / 100.0;
    let weight = match gem.typ {
        GemType::Legendary => 1.0 + con,
        GemType::All => 1.0 + con + luck,
        GemType::Constitution => con,
        GemType::Luck => luck,
        GemType::Strength if main == AttributeType::Strength => 1.0,
        GemType::Dexterity if main == AttributeType::Dexterity => 1.0,
        GemType::Intelligence if main == AttributeType::Intelligence => 1.0,
        _ => 0.0,
    };
    f64::from(gem.value) * weight
}

/// Items holding one of these are never sold.
pub fn holds_precious_gem(item: &Item) -> bool {
    matches!(
        item.gem_slot,
        Some(GemSlot::Filled(Gem { typ: GemType::Legendary | GemType::All, .. }))
    )
}

pub fn decide(gs: &GameState, play: &Settings) -> Decision {
    let c = &gs.character;
    let best = c
        .inventory
        .iter()
        .filter_map(|(pos, item)| {
            let item = item?;
            let ItemType::Gem(gem) = item.typ else { return None };
            Some((score(&gem, c.class, play), pos, item, gem))
        })
        .filter(|(value, ..)| *value > 0.0)
        .max_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, pos, item, gem)) = best else {
        return nothing("no useful gem in the backpack");
    };
    let empty = |slot: EquipmentSlot| {
        c.equipment.0[slot]
            .as_ref()
            .is_some_and(|i| i.gem_slot == Some(GemSlot::Empty))
    };
    // A gem counts twice in the weapon, so fill that one first.
    let slot = if empty(EquipmentSlot::Weapon) {
        Some(EquipmentSlot::Weapon)
    } else {
        c.equipment.0.iter().map(|(slot, _)| slot).find(|s| empty(*s))
    };
    match slot {
        Some(to_slot) => act(
            format!("Put {:?} gem ({}) into {to_slot:?}", gem.typ, gem.value),
            Command::Equip {
                from_pos: pos.into(),
                to_slot,
                item_ident: item.command_ident(),
            },
        ),
        None => nothing("no empty socket for the gem"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{items, tests::state};
    use super::*;

    #[test]
    fn legendary_gems_are_recognised_socketed_and_never_sold() {
        let mut gs = state();
        let weapon = gs.character.equipment.0[EquipmentSlot::Weapon].clone().unwrap();
        let gem = |typ, value| Gem { typ, value };
        let mut item = weapon.clone();
        item.typ = ItemType::Gem(gem(GemType::Legendary, 10));
        gs.character.inventory.backpack[0] = Some(item);
        // No socket yet.
        assert!(matches!(decide(&gs, &Settings::default()), Decision::Nothing(_)));
        let worn = |gs: &mut GameState, slot| {
            gs.character.equipment.0[EquipmentSlot::Weapon].as_mut().unwrap().gem_slot =
                Some(slot);
        };
        worn(&mut gs, GemSlot::Filled(gem(GemType::Luck, 1)));
        assert!(matches!(decide(&gs, &Settings::default()), Decision::Nothing(_)));
        worn(&mut gs, GemSlot::Empty);
        let Decision::Do(a) = decide(&gs, &Settings::default()) else { panic!() };
        assert!(a.text.contains("Legendary"), "{}", a.text);

        // A weak item with a legendary gem stays in the backpack.
        let mut weak = weapon;
        weak.typ = ItemType::Weapon { min_dmg: 0, max_dmg: 1 };
        weak.gem_slot = Some(GemSlot::Filled(gem(GemType::Legendary, 1)));
        gs.character.inventory.backpack[0] = Some(weak);
        assert!(matches!(
            items::decide(&gs, &Default::default(), chrono::Local::now()),
            Decision::Nothing(_)
        ));
    }
}
