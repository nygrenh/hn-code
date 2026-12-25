//! How much time switching costs, and how long somebody waits.
use crate::prelude::*;

use proptest::prelude::*;

use super::{
    world::{Load, Outcome, run},
    *,
};

const HOURS: Duration = Duration::from_secs(12 * 60 * 60);
const SEEDS: u64 = 40;

/// The load of the plan: three busy groups of three agents, a person about every 20 minutes.
fn planned(switch: u64, as_sessions: bool) -> Load {
    Load {
        slots: 1,
        groups: 3,
        agents: 3,
        switch,
        longest: 240,
        requests: 1,
        message_every: 1_200,
        titles: 0,
        as_sessions,
    }
}

/// Runs all seeds; adds the times up and keeps the longest waits.
fn all_seeds(load: Load) -> Outcome {
    let mut all = Outcome::default();
    for seed in 0..SEEDS {
        let one = run(load, seed, HOURS);
        all.lost += one.lost;
        all.worked += one.worked;
        all.group_wait = all.group_wait.max(one.group_wait);
        all.person_wait = all.person_wait.max(one.person_wait);
        all.turn = all.turn.max(one.turn);
        all.stretch = all.stretch.max(one.stretch);
    }
    all
}

fn percent_lost(outcome: &Outcome) -> f64 {
    100.0 * outcome.lost.as_secs_f64() / (outcome.lost + outcome.worked).as_secs_f64()
}

/// `cargo test -- --nocapture` shows the table.
#[test]
fn stretches_lose_less_time_than_a_change_after_every_turn() {
    println!("switch | every turn: lost, group, person | stretches: lost, group, person");
    for switch in [5, 30, 90] {
        let each = all_seeds(planned(switch, true));
        let shared = all_seeds(planned(switch, false));
        let show = |outcome: &Outcome| {
            format!(
                "{:.1}%, {:.1} min, {:.1} min",
                percent_lost(outcome),
                outcome.group_wait.as_secs_f64() / 60.0,
                outcome.person_wait.as_secs_f64() / 60.0
            )
        };
        println!("{switch} s | {} | {}", show(&each), show(&shared));
        // It starts with the five minutes of a server that was not measured.
        assert_eq!(
            shared.stretch,
            Duration::from_secs(switch * 10).max(5 * MINUTE)
        );
        assert!(percent_lost(&shared) < percent_lost(&each));
        assert!(shared.person_wait <= each.person_wait);
        assert!(shared.group_wait <= longest_wait(&planned(switch, false), &shared));
    }
}

/// How long a group can wait at most. Each group ahead has one stretch and what its last turns
/// add; persons get at most as much, and one stretch more.
fn longest_wait(load: &Load, outcome: &Outcome) -> Duration {
    let slots = u32::from(load.slots);
    let round = outcome.stretch + slots * outcome.turn;
    let ahead = u32::from(load.groups - 1) * round + u32::from(load.titles) * outcome.turn;
    (2 * ahead + round) / slots
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn no_group_waits_longer_than_the_bound(
        slots in 1..4_u16,
        groups in 1..6_u8,
        agents in 1..5_u8,
        switch in 0..120_u64,
        longest in 1..300_u64,
        requests in 1..6_u64,
        // From a flood that no server can answer to a message now and then.
        message_every in 30..2_000_u64,
        titles in 0..10_u8,
        seed in any::<u64>(),
    ) {
        let load = Load {
            slots, groups, agents, switch, longest, requests, message_every, titles,
            as_sessions: false,
        };
        let outcome = run(load, seed, HOURS / 3);
        prop_assert!(outcome.group_wait <= longest_wait(&load, &outcome), "{outcome:?}");
    }
}
