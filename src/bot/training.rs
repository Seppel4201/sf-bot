//! Buys the attribute that is furthest below its target share.
use super::{act, nothing, Decision};
use crate::config::Config;
use sf_api::{
    command::{AttributeType, Command},
    gamestate::GameState,
};

/// Estimated silver price of the next point after `n` bought ones. Formula from
/// HafisCZ/sf-tools (goldAttributeCost). Live prices of the first 14 points matched.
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
    // From 10 gold up only whole gold is charged.
    let silver = if silver >= 1_000 {
        silver / 100 * 100
    } else {
        silver
    };
    silver.min(1_000_000_000)
}

pub fn decide(gs: &GameState, cfg: &Config) -> Decision {
    let c = &gs.character;
    let p = &cfg.play;
    let wanted = [
        (c.class.main_attribute(), p.train_main),
        (AttributeType::Constitution, p.train_constitution),
        (AttributeType::Luck, p.train_luck),
    ];
    let total: u32 = wanted.iter().map(|(a, _)| c.attribute_basis[*a]).sum();
    let gap = |(a, share): &(AttributeType, u8)| {
        f32::from(*share) / 100.0 - c.attribute_basis[*a] as f32 / total.max(1) as f32
    };
    let Some((attribute, _)) = wanted
        .into_iter()
        .filter(|w| w.1 > 0)
        .max_by(|a, b| gap(a).total_cmp(&gap(b)))
    else {
        return nothing("no attribute");
    };
    let price = cost(c.attribute_times_bought[attribute]);
    if c.silver < price + p.silver_reserve {
        return nothing(format!(
            "{attribute:?} costs about {price}, have {} silver",
            c.silver
        ));
    }
    let increase_to = c.attribute_basis[attribute] + 1;
    act(
        format!("Train {attribute:?} to {increase_to} for about {price} silver"),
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
        assert_eq!(cost(100), 1_400);
        assert_eq!(cost(1000), 2_905_700);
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
}
