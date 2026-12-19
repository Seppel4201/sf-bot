//! Features that unlock later. The bot only reports whether they are there.
use sf_api::gamestate::GameState;

/// TODO: each of these needs its own module once it is unlocked.
pub fn locked_features(gs: &GameState) -> [(&'static str, bool); 7] {
    [
        ("fortress", gs.fortress.is_some()),
        ("underworld", gs.underworld.is_some()),
        ("pets", gs.pets.is_some()),
        ("guild", gs.guild.is_some()),
        ("witch", gs.witch.is_some()),
        ("hellevator", gs.hellevator.start.is_some()),
        ("world_boss", gs.world_boss.is_some()),
    ]
}
