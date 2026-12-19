//! Free rewards: unlocks, calendars, the free wheel spin and task chests.
use super::{act, nothing, timer_done, Decision, Memory};
use crate::settings::Settings;
use chrono::{DateTime, Local};
use sf_api::{
    command::{Command, FortunePayment},
    gamestate::{rewards::RewardChest, social::ClaimableStatus, GameState},
};

fn worth_opening(chests: &[RewardChest; 3], pos: usize) -> bool {
    // Inactive event tasks have empty chests that need 0 points.
    chests[pos].required_points > 0 && !chests[pos].rewards.is_empty()
}

pub fn decide(gs: &GameState, play: &Settings, mem: &Memory, now: DateTime<Local>) -> Decision {
    if play.reward_unlocks {
        if let Some(unlockable) = gs.pending_unlocks.first().copied() {
            return act(
                format!("Unlock {unlockable:?}"),
                Command::UnlockFeature { unlockable },
            );
        }
    }
    let s = &gs.specials;
    if play.reward_calendar
        && !s.calendar.rewards.is_empty()
        && s.calendar.next_possible.is_some_and(|t| timer_done(t, now))
    {
        return act("Collect the calendar", Command::CollectCalendar);
    }
    if play.reward_calendar && s.advent_calendar.is_some() {
        return act(
            "Collect the advent calendar",
            Command::CollectAdventsCalendar,
        );
    }
    // Without a spin today there is no timer, but a locked wheel looks the same.
    // Seen live: at level 4 without coins the server refuses the spin, every
    // older character owns coins. This payment never costs anything.
    let spin = Command::SpinWheelOfFortune {
        payment: FortunePayment::FreeTurn,
    };
    let free = match s.wheel.next_free_spin {
        Some(t) => timer_done(t, now),
        None => s.wheel.spins_today == 0 && s.wheel.lucky_coins > 0,
    };
    if play.reward_wheel && free && !mem.refused(&spin) {
        return act("Free spin on the wheel", spin);
    }
    let daily = &s.tasks.daily;
    let event = &s.tasks.event;
    let event_on = play.reward_event
        && event.start.is_some_and(|t| t <= now)
        && event.end.is_some_and(|t| t > now);
    for pos in 0..3 {
        if play.reward_daily && daily.can_open_chest(pos) && worth_opening(&daily.rewards, pos) {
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
    // A delivery can hold items. Messages are never deleted or answered.
    if play.reward_mail && gs.character.inventory.free_slot().is_some() {
        let next = gs.mail.claimables.iter().find(|m| {
            m.status != ClaimableStatus::Claimed
                && m.claimable_until.is_none_or(|t| t > now)
                && !mem.claimed.contains(&m.msg_id)
                && !mem.refused(&Command::ClaimableClaim { msg_id: m.msg_id })
        });
        if let Some(m) = next {
            return act(
                format!("Claim the delivery \"{}\"", m.name),
                Command::ClaimableClaim { msg_id: m.msg_id },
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
        let mut gs = state();
        gs.specials.wheel.spins_today = 1;
        assert!(matches!(
            decide(&gs, &Settings::default(), &Memory::default(), Local::now()),
            Decision::Nothing(_)
        ));
    }

    #[test]
    fn the_wheel_is_spun_once_and_only_for_free() {
        let (mut gs, mut mem, now) = (state(), Memory::default(), Local::now());
        gs.specials.wheel.spins_today = 0;
        let play = Settings::default();
        let spin = Command::SpinWheelOfFortune {
            payment: FortunePayment::FreeTurn,
        };
        let step = |gs: &GameState, mem: &Memory| match decide(gs, &play, mem, now) {
            Decision::Do(a) => Some(a.command),
            _ => None,
        };
        assert_eq!(step(&gs, &mem), None);
        gs.specials.wheel.lucky_coins = 5;
        assert_eq!(step(&gs, &mem), Some(spin.clone()));
        mem.refused.push(spin.clone());
        assert_eq!(step(&gs, &mem), None);
        mem.refused.clear();
        gs.specials.wheel.spins_today = 1;
        assert_eq!(step(&gs, &mem), None);
        gs.specials.wheel.next_free_spin = Some(now + chrono::Duration::hours(1));
        assert_eq!(step(&gs, &mem), None);
        gs.specials.wheel.next_free_spin = Some(now - chrono::Duration::hours(1));
        assert_eq!(step(&gs, &mem), Some(spin));
    }

    #[test]
    fn each_kind_of_reward_has_its_own_switch() {
        let mut gs = state();
        let task = &mut gs.specials.tasks.daily.tasks[0];
        task.current = task.target;
        let now = Local::now();
        let off = Settings {
            reward_daily: false,
            ..Settings::default()
        };
        assert!(matches!(
            decide(&gs, &off, &Memory::default(), now),
            Decision::Nothing(_)
        ));
        gs.specials.calendar.next_possible = Some(now - chrono::Duration::hours(1));
        if !gs.specials.calendar.rewards.is_empty() {
            assert_eq!(
                decide(&gs, &off, &Memory::default(), now),
                act("Collect the calendar", Command::CollectCalendar)
            );
            let off = Settings {
                reward_calendar: false,
                ..off
            };
            assert!(matches!(
                decide(&gs, &off, &Memory::default(), now),
                Decision::Nothing(_)
            ));
        }
    }

    #[test]
    fn daily_chest_opens_with_enough_points() {
        let mut gs = state();
        let task = &mut gs.specials.tasks.daily.tasks[0];
        task.current = task.target;
        assert_eq!(
            decide(&gs, &Settings::default(), &Memory::default(), Local::now()),
            act(
                "Open daily chest 1",
                Command::CollectDailyQuestReward { pos: 0 }
            )
        );
    }

    #[test]
    fn deliveries_are_claimed_once() {
        use sf_api::gamestate::social::{ClaimableMail, ClaimableMailType};
        let (mut gs, mut mem, now) = (state(), Memory::default(), Local::now());
        let mail = |msg_id, status, hours| ClaimableMail {
            msg_id,
            typ: ClaimableMailType::Coupon,
            status,
            name: "Gift".into(),
            received: None,
            claimable_until: Some(now + chrono::Duration::hours(hours)),
        };
        gs.mail.claimables = vec![
            mail(1, ClaimableStatus::Claimed, 5),
            mail(2, ClaimableStatus::Unread, -5),
            mail(3, ClaimableStatus::Read, 5),
        ];
        let play = Settings::default();
        assert_eq!(
            decide(&gs, &play, &mem, now),
            act(
                "Claim the delivery \"Gift\"",
                Command::ClaimableClaim { msg_id: 3 }
            )
        );
        mem.claimed.insert(3);
        assert!(matches!(
            decide(&gs, &play, &mem, now),
            Decision::Nothing(_)
        ));
    }
}
