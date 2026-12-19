//! The witch and the arcane toilet. Both take items the bot would sell
//! otherwise, so they come before the backpack. Not live-tested.
use super::{act, gold, items, nothing, Decision, Memory};
use crate::{config::Config, settings::ENCHANTMENTS};
use sf_api::{command::Command, gamestate::GameState};

/// Official FAQ, article 466.
const TOILET_LEVEL: u16 = 100;

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory) -> Decision {
    let Some(w) = &gs.witch else {
        return nothing("the witch is still locked");
    };
    let (c, play) = (&gs.character, &cfg.play);
    if play.witch_cauldron && !w.cauldron_bubbling {
        let wanted = items::junk(gs, &cfg.play)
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
    if cfg.play.toilet_flush
        && t.mana_total > 0
        && t.mana_currently >= t.mana_total
        && gs.character.inventory.free_slot().is_some()
    {
        return act("Flush the toilet", Command::ToiletFlush);
    }
    if cfg.play.toilet_drop && t.sacrifices_left > 0 {
        let next = items::junk(gs, &cfg.play)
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
        let buys = |cfg: &Config| command(decide(&gs, cfg, &Memory::default())).is_some();
        assert!(buys(&cfg));
        cfg.play.witch_enchants.clear();
        assert!(!buys(&cfg));
    }
}
