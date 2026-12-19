//! What differs between classes. The ratios are starting values from general
//! game knowledge, they are not tuned by simulation yet.
use sf_api::{command::AttributeType, gamestate::character::Class};

pub const CLASSES: [Class; 13] = [
    Class::Warrior,
    Class::Mage,
    Class::Scout,
    Class::Assassin,
    Class::BattleMage,
    Class::Berserker,
    Class::DemonHunter,
    Class::Druid,
    Class::Bard,
    Class::Necromancer,
    Class::Paladin,
    Class::PlagueDoctor,
    Class::BloodWeaver,
];

#[derive(Debug, Clone)]
pub struct ClassProfile {
    pub main: AttributeType,
    /// Target shares in percent: (main, constitution, luck)
    pub ratio: (u8, u8, u8),
    /// Worth of armor on items, see `Settings::item_armor`.
    pub armor: u8,
}

pub fn profile(class: Class) -> ClassProfile {
    use AttributeType::*;
    use Class::*;
    let main = match class {
        Warrior | BattleMage | Berserker | Paladin | BloodWeaver => Strength,
        Scout | Assassin | DemonHunter | PlagueDoctor => Dexterity,
        Mage | Druid | Bard | Necromancer => Intelligence,
    };
    // Low life factor classes get more constitution.
    let ratio = match class {
        Mage | Bard => (55, 35, 10),
        Paladin => (65, 25, 10),
        _ => (60, 30, 10),
    };
    // Armor protects only up to a limit of the class. With a low one the items
    // reach it anyway, seen at a mage (590) and a berserker (350).
    let armor = if class.max_armor_reduction() >= 45 {
        15
    } else {
        5
    };
    ClassProfile { main, ratio, armor }
}
