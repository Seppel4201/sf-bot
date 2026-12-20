//! Buys the attribute that is furthest below its target share.
use super::{act, gold, nothing, Decision};
use crate::{config::Config, settings::Settings};
use sf_api::{
    command::{AttributeType, Command},
    gamestate::GameState,
};

/// Estimated silver price of the next point after `n` bought ones. Formula from
/// HafisCZ/sf-tools (goldAttributeCost). Live prices up to the 101st point matched.
pub fn cost(n: u32) -> u64 {
    let top = 1 + (n as usize).div_ceil(5);
    let mut curve: Vec<u64> = vec![0, 25, 50, 75];
    for i in 4..=top.min(640) {
        let next = (curve[i - 1] + curve[i / 2] / 3 + curve[i / 3] / 4) / 5 * 5;
        curve.push(next.min(1_000_000_000));
    }
    let price: u64 = (0..5)
        .map(|i| curve[(1 + (n as usize + i) / 5).min(640)])
        .sum();
    let silver = 5 * (price / 5 / 5);
    silver.min(1_000_000_000)
}

/// Luck per level of the enemy for the highest critical chance of 50%. The
/// simulation of sf-api counts 5 luck / (2 levels) percent.
const FULL_CRIT: u32 = 20;

pub fn decide(gs: &GameState, cfg: &Config) -> Decision {
    let c = &gs.character;
    let p = &cfg.play;
    let names = Settings::attributes(c.class);
    let shares = [
        p.train_main,
        p.train_constitution,
        p.train_luck,
        p.train_side1,
        p.train_side2,
    ];
    let wanted = names.into_iter().zip(shares).filter(|w| w.1 > 0);
    let total: u32 = wanted.clone().map(|(a, _)| c.attribute_basis[a]).sum();
    let gap = |(a, share): &(AttributeType, u8)| {
        f32::from(*share) / 100.0 - c.attribute_basis[*a] as f32 / total.max(1) as f32
    };
    let allowed = |a: AttributeType| {
        let dear = p.train_max_price > 0 && cost(c.attribute_times_bought[a]) > p.train_max_price;
        let most = match a {
            AttributeType::Luck => p.train_luck_max,
            AttributeType::Constitution => p.train_constitution_max,
            _ if a == names[0] => p.train_main_max,
            _ => 0,
        };
        let full = most > 0 && c.attribute_basis[a] >= most;
        let lucky = a == AttributeType::Luck
            && p.train_luck_crit
            && c.attribute_basis[a] + c.attribute_additions[a] >= FULL_CRIT * u32::from(c.level);
        !dear && !full && !lucky
    };
    let con = AttributeType::Constitution;
    let weak = u64::from(c.attribute_basis[con]) * 100
        < u64::from(c.attribute_basis[names[0]]) * u64::from(p.train_constitution_min);
    let next = if weak && allowed(con) {
        Some(con)
    } else {
        wanted
            .filter(|w| allowed(w.0))
            .max_by(|a, b| gap(a).total_cmp(&gap(b)))
            .map(|w| w.0)
    };
    let Some(attribute) = next else {
        return nothing("every attribute is at its limit");
    };
    let price = cost(c.attribute_times_bought[attribute]);
    if c.silver < price + p.silver_reserve {
        return nothing(format!(
            "{attribute:?} costs about {}, have {}",
            gold(price),
            gold(c.silver)
        ));
    }
    let increase_to = c.attribute_basis[attribute] + 1;
    act(
        format!(
            "Train {attribute:?} to {increase_to} for about {}",
            gold(price)
        ),
        Command::IncreaseAttribute {
            attribute,
            increase_to,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cfg, state};
    use super::*;

    #[test]
    fn first_point_costs_25_and_prices_never_fall() {
        for (n, silver) in [(0, 25), (1, 30), (5, 50), (10, 75), (50, 380)] {
            assert_eq!(cost(n), silver, "n = {n}");
        }
        // Paid live.
        for (n, silver) in [
            (96, 1_310),
            (97, 1_340),
            (98, 1_370),
            (99, 1_400),
            (100, 1_430),
        ] {
            assert_eq!(cost(n), silver, "n = {n}");
        }
        assert_eq!(cost(1000), 2_905_790);
        for n in 0..3000 {
            assert!(cost(n + 1) >= cost(n), "n = {n}");
        }
    }

    #[test]
    fn trains_the_main_attribute_first_and_respects_the_reserve() {
        let gs = state();
        let Decision::Do(a) = decide(&gs, &cfg()) else {
            panic!()
        };
        assert_eq!(
            a.command,
            Command::IncreaseAttribute {
                attribute: AttributeType::Dexterity,
                increase_to: 16
            }
        );
        let mut saving = cfg();
        saving.play.silver_reserve = 90;
        assert!(matches!(decide(&gs, &saving), Decision::Nothing(_)));
    }

    #[test]
    fn follows_the_shares_of_the_character() {
        let mut cfg = cfg();
        cfg.play.train_main = 0;
        cfg.play.train_constitution = 100;
        cfg.play.train_luck = 0;
        let Decision::Do(a) = decide(&state(), &cfg) else {
            panic!()
        };
        assert!(matches!(
            a.command,
            Command::IncreaseAttribute {
                attribute: AttributeType::Constitution,
                ..
            }
        ));
    }

    #[test]
    fn limits_for_price_luck_and_constitution() {
        let gs = state();
        let trained = |change: fn(&mut Settings)| {
            let mut cfg = cfg();
            change(&mut cfg.play);
            match decide(&gs, &cfg) {
                Decision::Do(a) => match a.command {
                    Command::IncreaseAttribute { attribute, .. } => Some(attribute),
                    _ => None,
                },
                _ => None,
            }
        };
        use AttributeType::*;
        assert_eq!(trained(|_| ()), Some(Dexterity));
        assert_eq!(trained(|p| p.train_max_price = 24), None);
        assert_eq!(
            trained(|p| p.train_constitution_min = 300),
            Some(Constitution)
        );
        assert_eq!(
            trained(|p| (p.train_main, p.train_constitution, p.train_luck) = (0, 0, 100)),
            Some(Luck)
        );
        assert_eq!(
            trained(|p| {
                (p.train_main, p.train_constitution, p.train_luck) = (0, 0, 100);
                p.train_luck_max = 1;
            }),
            None
        );
        // A plague doctor fights with dexterity, so strength is the first other one.
        assert_eq!(
            trained(|p| (
                p.train_main,
                p.train_constitution,
                p.train_luck,
                p.train_side1
            ) = (0, 0, 0, 100)),
            Some(Strength)
        );
    }

    #[test]
    fn luck_stops_at_the_highest_critical_chance() {
        let (mut gs, mut cfg) = (state(), cfg());
        let p = &mut cfg.play;
        (p.train_main, p.train_constitution, p.train_luck) = (0, 0, 100);
        (p.silver_reserve, p.silver_reserve_pct) = (0, 0);
        let c = &mut gs.character;
        c.silver = 1_000_000_000;
        c.level = 100;
        c.attribute_basis[AttributeType::Luck] = 1500;
        c.attribute_additions[AttributeType::Luck] = 499;
        let trains = |gs: &GameState, cfg: &Config| matches!(decide(gs, cfg), Decision::Do(_));
        assert!(trains(&gs, &cfg));
        gs.character.attribute_additions[AttributeType::Luck] = 500;
        assert!(!trains(&gs, &cfg));
        cfg.play.train_luck_crit = false;
        assert!(trains(&gs, &cfg));
    }

    #[test]
    fn every_attribute_can_have_an_end() {
        let (mut gs, mut cfg) = (state(), cfg());
        gs.character.silver = 1_000_000_000;
        let main = profile_main(&gs);
        let p = &mut cfg.play;
        (p.train_main, p.train_constitution, p.train_luck) = (50, 50, 0);
        p.train_main_max = gs.character.attribute_basis[main];
        let next = |gs: &GameState, cfg: &Config| match decide(gs, cfg) {
            Decision::Do(a) => Some(a.command),
            _ => None,
        };
        assert!(matches!(
            next(&gs, &cfg),
            Some(Command::IncreaseAttribute {
                attribute: AttributeType::Constitution,
                ..
            })
        ));
        cfg.play.train_constitution_max = 1;
        assert_eq!(next(&gs, &cfg), None);
    }
    fn profile_main(gs: &GameState) -> AttributeType {
        Settings::attributes(gs.character.class)[0]
    }
}
