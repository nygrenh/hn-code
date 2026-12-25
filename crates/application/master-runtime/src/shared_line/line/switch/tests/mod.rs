use crate::prelude::*;

use id_base::SessionId;

use super::*;

fn asker(n: u8, origin: WorkOrigin) -> Asker {
    Asker::of_session(SessionId::from_bytes([n; 16]), origin)
}

fn person(n: u8) -> Asker {
    asker(n, WorkOrigin::Person)
}

const fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

fn measured(same: &[u64], switched: &[u64]) -> SwitchCost {
    let mut cost = SwitchCost::default();
    for time in same {
        cost.add(Reading::Same, secs(*time));
    }
    for time in switched {
        cost.add(Reading::Switched, secs(*time));
    }
    cost
}

#[test]
fn with_one_slot_every_other_conversation_in_between_is_a_switch() {
    let mut cost = SwitchCost::default();
    assert_eq!(cost.reads(&person(1), 1), None, "never read before");
    assert_eq!(cost.reads(&person(1), 1), Some(Reading::Same));
    assert_eq!(cost.reads(&person(2), 1), None);
    assert_eq!(cost.reads(&person(1), 1), Some(Reading::Switched));
    assert_eq!(cost.reads(&person(2), 1), Some(Reading::Switched));
    let title = asker(2, WorkOrigin::Nobody);
    assert_eq!(cost.reads(&title, 1), None);
    let after = cost.reads(&person(2), 1);
    assert_eq!(after, Some(Reading::Switched), "the title replaced it");
}

#[test]
fn with_several_slots_the_unclear_cases_say_nothing() {
    let mut cost = SwitchCost::default();
    for n in 1..=3 {
        assert_eq!(cost.reads(&person(n), 2), None);
    }
    assert_eq!(cost.reads(&person(3), 2), Some(Reading::Same));
    assert_eq!(cost.reads(&person(2), 2), None, "maybe still in memory");
    assert_eq!(cost.reads(&person(1), 2), Some(Reading::Switched));
}

#[test]
fn the_stretch_is_ten_switches_within_its_floor() {
    assert_eq!(SwitchCost::default().stretch(), UNMEASURED_STRETCH);
    let few = measured(&[2, 2, 2], &[60, 60]);
    assert_eq!(few.stretch(), UNMEASURED_STRETCH, "too few to say");
    assert_eq!(measured(&[2, 2, 2], &[32, 32, 32]).stretch(), secs(300));
    assert_eq!(measured(&[2, 2, 2], &[92, 92, 92]).stretch(), secs(900));
    assert_eq!(measured(&[2, 2, 2], &[5, 5, 5]).stretch(), SHORTEST_STRETCH);
    let faster = measured(&[9, 9, 9], &[5, 5, 5]);
    assert_eq!(faster.cost(), Some(Duration::ZERO));
}

#[test]
fn outliers_change_nothing_and_a_changed_server_is_measured_anew() {
    let mut cost = measured(&[1, 2, 2, 2, 700], &[0, 32, 32, 32, 1_800]);
    assert_eq!(cost.cost(), Some(secs(30)));
    // The server is faster from now on.
    for _sample in 0..SAMPLES {
        cost.add(Reading::Switched, secs(14));
    }
    assert_eq!(cost.cost(), Some(secs(12)));
}
