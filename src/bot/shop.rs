//! Buys gear and potions that cost silver only and beat training per silver.
//! The backpack module then equips or drinks them.
use super::{act, items, nothing, training, Decision};
use crate::{config::Config, mushrooms::Spend, profiles::profile, settings::Settings};
use chrono::{DateTime, Local};
use sf_api::{
    command::{AttributeType, Command, ShopType},
    gamestate::{
        items::{Item, ItemType, PotionType},
        GameState,
    },
};

/// Weighted points an item adds over what is worn now.
fn gain(gs: &GameState, item: &Item, play: &Settings) -> f64 {
    let c = &gs.character;
    let Some(slot) = item.typ.equipment_slot() else {
        return 0.0;
    };
    if !item.can_be_equipped_by(c.class) || (item.typ.is_shield() && !c.class.can_wear_shield()) {
        return 0.0;
    }
    let old = c.equipment.0[slot]
        .as_ref()
        .map_or(0.0, |i| items::score(i, c.class, play));
    let gain = items::score(item, c.class, play) - old;
    if gain > old * f64::from(play.buy_min_gain) / 100.0 {
        gain
    } else {
        0.0
    }
}

pub fn decide(gs: &GameState, cfg: &Config, now: DateTime<Local>) -> Decision {
    let c = &gs.character;
    let play = &cfg.play;
    // New gear is useless if nobody puts it on.
    let gear = play.buy_gear && play.items && play.equip_items;
    let potions = play.buy_potions && play.items;
    let Some(slot) = c.inventory.free_slot() else {
        return nothing("backpack is full");
    };
    let budget = c.silver.saturating_sub(cfg.play.silver_reserve);
    let share = u128::from(c.silver) * u128::from(play.buy_max_share) / 100;
    // One more main attribute point costs this much, so an item has to give
    // more weighted points per silver.
    let main = profile(c.class).main;
    let point_price = training::cost(c.attribute_times_bought[main]) as f64;

    let best = gs
        .shops
        .iter()
        .filter(|(shop, _)| match shop {
            ShopType::Weapon => play.shop_weapon,
            ShopType::Magic => play.shop_magic,
        })
        .flat_map(|(_, s)| s.iter())
        .filter(|(_, i)| i.mushroom_price == 0 && i.price > 0 && u64::from(i.price) <= budget)
        .filter(|(_, i)| u128::from(i.price) <= share)
        .filter_map(|(pos, i)| {
            let value = match &i.typ {
                ItemType::Potion(p)
                    if potions && {
                        let max = play.potion_max_price;
                        (max == 0 || u64::from(i.price) <= max)
                            && items::wants_potion(c, p, play, now)
                    } =>
                {
                    // A potion boosts the attribute for days, rate it as if
                    // half of the bonus were permanent.
                    // Whoever switches a kind on wants it, so none counts for less
                    // than a third of the main attribute.
                    let con = AttributeType::Constitution;
                    let basis = Settings::attributes(c.class)
                        .into_iter()
                        .find(|a| PotionType::from(*a) == p.typ)
                        .unwrap_or(con);
                    let least = f64::from(c.attribute_basis[main]) / 3.0;
                    f64::from(c.attribute_basis[basis]).max(least) * p.size.effect() * 0.5
                }
                ItemType::Potion(_) => 0.0,
                _ if gear => gain(gs, i, &cfg.play),
                _ => 0.0,
            };
            let per_silver = value / f64::from(i.price);
            (per_silver * point_price > 1.0).then_some((per_silver, pos, i))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0));
    match best {
        Some((_, shop_pos, i)) => act(
            format!("Buy {:?} for {} silver", i.typ, i.price),
            Command::BuyShop {
                shop_pos,
                new_pos: slot.into(),
                item_ident: i.command_ident(),
            },
        ),
        None => {
            // Both shops in turn, the one with the gear first.
            let shop = match (gear, potions) {
                (true, _)
                    if play.shop_weapon && (cfg.purse.used(Spend::Shop) % 2 == 0 || !potions) =>
                {
                    ShopType::Weapon
                }
                (false, false) => return nothing("no offer beats training"),
                _ if !play.shop_magic => return nothing("no offer beats training"),
                _ => ShopType::Magic,
            };
            let command = Command::RefreshShop { shop };
            if budget > 0 && cfg.purse.allows(&command) {
                return act(format!("New offers in the {shop:?} shop"), command);
            }
            nothing("no offer beats training")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        is_allowed,
        tests::{cfg, state},
    };
    use super::*;

    #[test]
    fn buys_only_useful_silver_offers() {
        let mut gs = state();
        let now = Local::now();
        // At 25 silver per point only the cheap dexterity potion is worth it.
        let Decision::Do(a) = decide(&gs, &cfg(), now) else {
            panic!()
        };
        assert!(a.text.contains("Dexterity"), "{}", a.text);
        gs.character.silver = 17;
        assert!(matches!(decide(&gs, &cfg(), now), Decision::Nothing(_)));
        // Once training is expensive, gear pays off too.
        gs.character.silver = 10_000;
        for n in gs.character.attribute_times_bought.values_mut() {
            *n = 60;
        }
        let Decision::Do(a) = decide(&gs, &cfg(), now) else {
            panic!()
        };
        assert!(matches!(a.command, Command::BuyShop { .. }));
        assert!(is_allowed(&a.command, &cfg()));
        for shop in gs.shops.values_mut() {
            for item in &mut shop.items {
                item.mushroom_price = 1;
            }
        }
        assert!(matches!(decide(&gs, &cfg(), now), Decision::Nothing(_)));
    }

    #[test]
    fn mushroom_items_are_refused_by_the_allow_list() {
        let gs = state();
        let (shop_pos, item) = gs
            .shops
            .values()
            .flat_map(|s| s.iter())
            .find(|(_, i)| i.mushroom_price > 0)
            .unwrap();
        let cmd = Command::BuyShop {
            shop_pos,
            new_pos: gs.character.inventory.free_slot().unwrap().into(),
            item_ident: item.command_ident(),
        };
        assert!(!is_allowed(&cmd, &cfg()));
    }
}
