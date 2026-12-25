//! Puts gems from the backpack into empty sockets and lets the blacksmith save
//! precious ones. Filled sockets are never touched, a new gem destroys the old
//! one (official FAQ, article 31). The blacksmith part is not live-tested.
use super::{act, items, nothing, witch, Decision, Memory};
use crate::{
    config::Config,
    profiles::profile,
    settings::{GemWish, Settings},
};
use chrono::{DateTime, Local};
use sf_api::{
    command::{AttributeType, BlacksmithAction, Command},
    gamestate::{
        character::Class,
        items::{EquipmentSlot, Gem, GemSlot, GemType, Item, ItemType},
        GameState,
    },
};

/// Official FAQ, article 35.
const BLACKSMITH_LEVEL: u16 = 90;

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
        Some(GemSlot::Filled(Gem {
            typ: GemType::Legendary | GemType::All,
            ..
        }))
    )
}

/// The blacksmith takes apart some items a day.
pub fn can_dismantle(gs: &GameState, play: &Settings) -> bool {
    play.gems
        && play.dismantle_items
        && gs.character.level >= BLACKSMITH_LEVEL
        && gs.blacksmith.is_some()
}

fn blacksmith(
    gs: &GameState,
    play: &Settings,
    mem: &Memory,
    gem_waits: bool,
    now: DateTime<Local>,
) -> Option<Decision> {
    let c = &gs.character;
    let smith = gs.blacksmith.as_ref()?;
    // Every action costs metal and splinters. The server does not tell how much.
    if c.level < BLACKSMITH_LEVEL || smith.metal == 0 || smith.arcane == 0 {
        return None;
    }
    if play.dismantle_items && smith.dismantle_left > 0 {
        if let Some((item_pos, item)) = items::spare_gear(gs, play)
            .into_iter()
            .find(|(_, i)| !witch::dances_with(gs, play, mem, i, now))
        {
            return Some(act(
                format!("Dismantle {:?}", item.typ),
                Command::Blacksmith {
                    item_pos,
                    action: BlacksmithAction::Dismantle,
                    item_ident: item.command_ident(),
                },
            ));
        }
    }
    c.inventory.iter().find_map(|(pos, item)| {
        let item = item?;
        item.typ.equipment_slot()?;
        let better = items::is_upgrade(c, item, play);
        let job = |text: String, action| {
            Some(act(
                text,
                Command::Blacksmith {
                    item_pos: pos.into(),
                    action,
                    item_ident: item.command_ident(),
                },
            ))
        };
        // Only items that lost their place, because this destroys them.
        if play.extract_gems && holds_precious_gem(item) && !better && !item.is_epic() {
            return job(
                format!("Take the gem out of {:?}, destroys the item", item.typ),
                BlacksmithAction::GemExtract,
            );
        }
        if play.add_sockets
            && gem_waits
            && better
            && item.gem_slot.is_none()
            && !item.typ.is_shield()
        {
            return job(
                format!("Add a socket to {:?}", item.typ),
                BlacksmithAction::SocketUpgrade,
            );
        }
        None
    })
}

fn extract_for_mushrooms(gs: &GameState, cfg: &Config, mem: &Memory) -> Option<Decision> {
    let (c, play) = (&gs.character, &cfg.play);
    if !play.extract_gems || c.level < BLACKSMITH_LEVEL || gs.blacksmith.is_none() {
        return None;
    }
    let (pos, item) = c.inventory.iter().find_map(|(pos, item)| {
        let item = item.filter(|i| i.typ.equipment_slot().is_some())?;
        let lost = !items::is_upgrade(c, item, play) && !item.is_epic();
        (holds_precious_gem(item) && lost).then_some((pos, item))
    })?;
    let command = Command::Blacksmith {
        item_pos: pos.into(),
        action: BlacksmithAction::GemExtractWithMushrooms,
        item_ident: item.command_ident(),
    };
    (cfg.purse.allows(&command) && !mem.refused(&command)).then(|| {
        act(
            format!("Take the gem out of {:?} for 10 mushrooms", item.typ),
            command,
        )
    })
}

pub fn decide(gs: &GameState, cfg: &Config, mem: &Memory, now: DateTime<Local>) -> Decision {
    let play = &cfg.play;
    let c = &gs.character;
    let loose: Vec<_> = c
        .inventory
        .iter()
        .filter_map(|(pos, item)| {
            let item = item?;
            let ItemType::Gem(gem) = item.typ else {
                return None;
            };
            Some((score(&gem, c.class, play), pos, item, gem))
        })
        .filter(|(value, ..)| *value > 0.0)
        .collect();
    let best = loose.iter().max_by(|a, b| a.0.total_cmp(&b.0));
    if let Some(d) = blacksmith(gs, play, mem, best.is_some(), now) {
        // Without enough metal the server refuses, and mushrooms can help.
        match d {
            Decision::Do(a) if mem.refused(&a.command) => {}
            d => return d,
        }
    }
    if let Some(d) = extract_for_mushrooms(gs, cfg, mem) {
        return d;
    }
    if best.is_none() {
        return nothing("no useful gem in the backpack");
    }
    // Otherwise the gem would go into an item that is about to be replaced.
    if play.items
        && play.equip_items
        && c.inventory
            .iter()
            .any(|(_, i)| i.is_some_and(|i| items::should_equip(c, i, play)))
    {
        return nothing("better items come first");
    }
    let empty = |slot: EquipmentSlot| {
        c.equipment.0[slot]
            .as_ref()
            .is_some_and(|i| i.gem_slot == Some(GemSlot::Empty))
    };
    // A gem counts twice in the weapon, so fill that one first.
    let slots = std::iter::once(EquipmentSlot::Weapon)
        .chain(c.equipment.0.iter().map(|(slot, _)| slot))
        .filter(|s| empty(*s));
    for to_slot in slots {
        let wish = match to_slot {
            EquipmentSlot::Weapon => play.gem_weapon,
            _ => play.gem_rest,
        };
        let fitting = loose
            .iter()
            .filter(|(.., gem)| suits(gem, wish, c.class))
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, pos, item, gem)) = fitting {
            return act(
                format!("Put {:?} gem ({}) into {to_slot:?}", gem.typ, gem.value),
                Command::Equip {
                    from_pos: (*pos).into(),
                    to_slot,
                    item_ident: item.command_ident(),
                },
            );
        }
    }
    nothing("no empty socket for the gem")
}

/// Legendary and all-attribute gems contain every wish.
fn suits(gem: &Gem, wish: GemWish, class: Class) -> bool {
    let attribute = match gem.typ {
        GemType::Legendary | GemType::All => return true,
        GemType::Strength => AttributeType::Strength,
        GemType::Dexterity => AttributeType::Dexterity,
        GemType::Intelligence => AttributeType::Intelligence,
        GemType::Constitution => AttributeType::Constitution,
        GemType::Luck => AttributeType::Luck,
    };
    match wish {
        GemWish::Best => true,
        GemWish::Main => attribute == profile(class).main,
        GemWish::Constitution => attribute == AttributeType::Constitution,
        GemWish::Luck => attribute == AttributeType::Luck,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{items, tests::state};
    use super::*;

    fn decide(gs: &GameState, play: &Settings) -> Decision {
        let play = play.clone();
        super::decide(
            gs,
            &Config {
                play,
                ..Config::default()
            },
            &Memory::default(),
            Local::now(),
        )
    }

    #[test]
    fn legendary_gems_are_recognised_socketed_and_never_sold() {
        let mut gs = state();
        let weapon = gs.character.equipment.0[EquipmentSlot::Weapon]
            .clone()
            .unwrap();
        let gem = |typ, value| Gem { typ, value };
        let mut item = weapon.clone();
        item.typ = ItemType::Gem(gem(GemType::Legendary, 10));
        gs.character.inventory.backpack[0] = Some(item);
        // No socket yet.
        assert!(matches!(
            decide(&gs, &Settings::all_on()),
            Decision::Nothing(_)
        ));
        let worn = |gs: &mut GameState, slot| {
            gs.character.equipment.0[EquipmentSlot::Weapon]
                .as_mut()
                .unwrap()
                .gem_slot = Some(slot);
        };
        worn(&mut gs, GemSlot::Filled(gem(GemType::Luck, 1)));
        assert!(matches!(
            decide(&gs, &Settings::all_on()),
            Decision::Nothing(_)
        ));
        worn(&mut gs, GemSlot::Empty);
        let Decision::Do(a) = decide(&gs, &Settings::all_on()) else {
            panic!()
        };
        assert!(a.text.contains("Legendary"), "{}", a.text);

        // A weak item with a legendary gem stays in the backpack.
        let mut weak = weapon;
        weak.typ = ItemType::Weapon {
            min_dmg: 0,
            max_dmg: 1,
        };
        weak.gem_slot = Some(GemSlot::Filled(gem(GemType::Legendary, 1)));
        gs.character.inventory.backpack[0] = Some(weak);
        assert!(matches!(
            items::decide(&gs, &Default::default(), &Memory::default(), Local::now()),
            Decision::Nothing(_)
        ));
    }

    #[test]
    fn the_blacksmith_saves_gems_only_from_replaced_items() {
        use super::super::{is_allowed, tests::cfg};
        use sf_api::gamestate::unlockables::Blacksmith;
        let mut gs = state();
        let mut play = Settings::all_on();
        let legendary = Gem {
            typ: GemType::Legendary,
            value: 1,
        };
        let mut old = gs.character.equipment.0[EquipmentSlot::Weapon]
            .clone()
            .unwrap();
        old.typ = ItemType::Weapon {
            min_dmg: 0,
            max_dmg: 1,
        };
        old.gem_slot = Some(GemSlot::Filled(legendary));
        gs.character.inventory.backpack[0] = Some(old);
        gs.character.level = 90;
        let stock = |metal, arcane| {
            Some(Blacksmith {
                metal,
                arcane,
                dismantle_left: 0,
                last_dismantled: None,
            })
        };
        let action = |gs: &GameState, play: &Settings| match decide(gs, play) {
            Decision::Do(a) => {
                assert!(is_allowed(&a.command, &cfg()));
                match a.command {
                    Command::Blacksmith { action, .. } => Some(action),
                    _ => None,
                }
            }
            _ => None,
        };
        gs.blacksmith = stock(100, 0);
        assert_eq!(action(&gs, &play), None);
        gs.blacksmith = stock(100, 100);
        assert_eq!(action(&gs, &play), Some(BlacksmithAction::GemExtract));
        play.extract_gems = false;
        assert_eq!(action(&gs, &play), None);
        play.extract_gems = true;

        // Dismantling takes junk only, never an item with a precious gem.
        play.extract_gems = false;
        play.dismantle_items = true;
        gs.blacksmith.as_mut().unwrap().dismantle_left = 1;
        assert_eq!(action(&gs, &play), None);
        let mut plain = gs.character.inventory.backpack[0].clone();
        plain.as_mut().unwrap().gem_slot = None;
        gs.character.inventory.backpack[1] = plain;
        assert_eq!(action(&gs, &play), Some(BlacksmithAction::Dismantle));
        gs.blacksmith.as_mut().unwrap().dismantle_left = 0;
        assert_eq!(action(&gs, &play), None);
        gs.character.inventory.backpack[1] = None;
        play.extract_gems = true;

        let item = gs.character.inventory.backpack[0].as_mut().unwrap();
        // An epic stays whole.
        item.model_id = 50;
        assert_eq!(action(&gs, &play), None);
        // A better item gets worn and keeps its gem.
        let item = gs.character.inventory.backpack[0].as_mut().unwrap();
        item.model_id = 1;
        item.typ = ItemType::Weapon {
            min_dmg: 500,
            max_dmg: 900,
        };
        assert_eq!(action(&gs, &play), None);

        // A better item without a socket gets one if a gem is waiting.
        play.add_sockets = true;
        gs.character.inventory.backpack[0]
            .as_mut()
            .unwrap()
            .gem_slot = None;
        assert_eq!(action(&gs, &play), None);
        let mut loose = gs.character.inventory.backpack[0].clone().unwrap();
        loose.typ = ItemType::Gem(legendary);
        gs.character.inventory.backpack[1] = Some(loose);
        assert_eq!(action(&gs, &play), Some(BlacksmithAction::SocketUpgrade));
        gs.character.level = 89;
        assert_eq!(action(&gs, &play), None);
    }
}
