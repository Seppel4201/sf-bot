//! Free rewards: unlocks, calendars, the free wheel spin and task chests.
use super::{act, nothing, timer_done, Decision};
use chrono::{DateTime, Local};
use sf_api::{
    command::{Command, FortunePayment},
    gamestate::{rewards::RewardChest, GameState},
};

fn worth_opening(chests: &[RewardChest; 3], pos: usize) -> bool {
    // Inactive event tasks have empty chests that need 0 points.
    chests[pos].required_points > 0 && !chests[pos].rewards.is_empty()
}

pub fn decide(gs: &GameState, now: DateTime<Local>) -> Decision {
    if let Some(unlockable) = gs.pending_unlocks.first().copied() {
        return act(
            format!("Unlock {unlockable:?}"),
            Command::UnlockFeature { unlockable },
        );
    }
    let s = &gs.specials;
    if !s.calendar.rewards.is_empty()
        && s.calendar.next_possible.is_some_and(|t| timer_done(t, now))
    {
        return act("Collect the calendar", Command::CollectCalendar);
    }
    if s.advent_calendar.is_some() {
        return act(
            "Collect the advent calendar",
            Command::CollectAdventsCalendar,
        );
    }
    // No timer means the wheel is locked or unknown, so leave it alone.
    if s.wheel.next_free_spin.is_some_and(|t| timer_done(t, now)) {
        return act(
            "Free spin on the wheel",
            Command::SpinWheelOfFortune {
                payment: FortunePayment::FreeTurn,
            },
        );
    }
    let daily = &s.tasks.daily;
    let event = &s.tasks.event;
    let event_on = event.start.is_some_and(|t| t <= now) && event.end.is_some_and(|t| t > now);
    for pos in 0..3 {
        if daily.can_open_chest(pos) && worth_opening(&daily.rewards, pos) {
            return act(
                format!("Open daily chest {}", pos + 1),
                Command::CollectDailyQuestReward { pos },
            );
        }
        if event_on && event.can_open_chest(pos) && worth_opening(&event.rewards, pos) {
            return act(
                format!("Open event chest {}", pos + 1),
                Command::CollectEventTaskReward { pos },
            );
        }
    }
    nothing("no reward ready")
}

#[cfg(test)]
mod tests {
    use super::super::tests::state;
    use super::*;

    #[test]
    fn empty_event_chests_are_not_opened() {
        assert!(matches!(
            decide(&state(), Local::now()),
            Decision::Nothing(_)
        ));
    }

    #[test]
    fn daily_chest_opens_with_enough_points() {
        let mut gs = state();
        let task = &mut gs.specials.tasks.daily.tasks[0];
        task.current = task.target;
        assert_eq!(
            decide(&gs, Local::now()),
            act(
                "Open daily chest 1",
                Command::CollectDailyQuestReward { pos: 0 }
            )
        );
    }
}
