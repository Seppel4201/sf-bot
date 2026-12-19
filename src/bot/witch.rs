//! The witch and the arcane toilet. Both take items the bot would sell
//! otherwise, so they come before the backpack. Not live-tested.
use super::{act, items, nothing, Decision, Memory};
use crate::config::Config;
use sf_api::{
    command::Command,
    gamestate::{
        items::{Enchantment, Item, PlayerItemPosition},
        GameState,
    },
};

/// Official FAQ, article 466.
const TOILET_LEVEL: u16 = 100;
/// Best first. The thirsty wanderer (extra beer) and mario's beard only help
/// with mushrooms, so they come last.
const ENCHANTMENTS: [Enchantment; 9] = [
    Enchantment::SwordOfVengeance,
    Enchantment::ShadowOfTheCowboy,
    Enchantment::AdventurersArchaeologicalAura,
    Enchantment::TheGraveRobbersPrayer,
    Enchantment::UnholyAcquisitiveness,
    Enchantment::ManyFeetBoots,
    Enchantment::RobberBaronRitual,
    Enchantment::MariosBeard,
    Enchantment::ThirstyWanderer,
];

/// Backpack items nobody needs, cheapest first.
fn junk<'a>(gs: &'a GameState, cfg: &Config) -> Vec<(PlayerItemPosition, &'a Item)> {
    let c = &gs.character;
    let mut list: Vec<_> = c
        .inventory
        .iter()
        .filter_map(|(pos, i)| Some((pos.into(), i?)))
        .filter(|(_, i)| items::is_junk(gs, i, &cfg.play))
        .collect();
    list.sort_by_key(|(_, i)| i.price);
    list
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory) -> Decision {
    let Some(w) = &gs.witch else {
        return nothing("the witch is still locked");
    };
    let (c, play) = (&gs.character, &cfg.play);
    if play.witch_cauldron && !w.cauldron_bubbling {
        let wanted = junk(gs, cfg)
            .into_iter()
            .find(|(_, i)| w.required_item.is_some() && i.typ.equipment_slot() == w.required_item);
        if let Some((item_pos, item)) = wanted {
            return act(
                format!("Throw {:?} into the cauldron", item.typ),
                Command::WitchDropCauldron { item_pos },
            );
        }
    }
    let silver = c.silver.saturating_sub(play.silver_reserve);
    if play.witch_enchant && w.enchantment_price <= silver {
        for e in ENCHANTMENTS {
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
                    format!("Enchant with {e:?} for {} silver", w.enchantment_price),
                    command,
                );
            }
        }
    }
    nothing("nothing due at the witch")
}

pub fn toilet(gs: &GameState, cfg: &Config, mem: &Memory) -> Decision {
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
    if t.mana_total > 0
        && t.mana_currently >= t.mana_total
        && gs.character.inventory.free_slot().is_some()
    {
        return act("Flush the toilet", Command::ToiletFlush);
    }
    if t.sacrifices_left > 0 {
        let next = junk(gs, cfg)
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
    use sf_api::gamestate::{items::EquipmentSlot, tavern::Toilet, unlockables::Witch};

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
        assert_eq!(command(decide(&gs, &cfg, &mem)), None);
        gs.witch = Some(Witch {
            enchantment_price: u64::MAX,
            required_item: Some(EquipmentSlot::Hat),
            ..Witch::default()
        });
        assert_eq!(command(decide(&gs, &cfg, &mem)), None);
        gs.witch.as_mut().unwrap().required_item = Some(EquipmentSlot::Weapon);
        assert!(matches!(
            command(decide(&gs, &cfg, &mem)),
            Some(Command::WitchDropCauldron { .. })
        ));
        // Epics are never junk.
        gs.character.inventory.backpack[0]
            .as_mut()
            .unwrap()
            .model_id = 55;
        assert_eq!(command(decide(&gs, &cfg, &mem)), None);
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
        assert_eq!(command(toilet(&gs, &cfg, &mem)), Some(Command::ToiletOpen));
        set(&mut gs, 3, 100, 100, 1);
        assert_eq!(command(toilet(&gs, &cfg, &mem)), Some(Command::ToiletFlush));
        set(&mut gs, 3, 10, 100, 1);
        assert!(matches!(
            command(toilet(&gs, &cfg, &mem)),
            Some(Command::ToiletDrop { .. })
        ));
        set(&mut gs, 3, 10, 100, 0);
        assert_eq!(command(toilet(&gs, &cfg, &mem)), None);
        gs.character.level = 50;
        set(&mut gs, 0, 0, 0, 1);
        assert_eq!(command(toilet(&gs, &cfg, &mem)), None);
    }
}
