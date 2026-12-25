//! The stretch follows what the line measures.
use crate::prelude::*;

use super::*;

/// Runs one turn whose answer begins after `first`.
fn answer(desk: &mut Desk, turn: Turn, first: Duration) -> Option<Duration> {
    let ticket = desk.join(turn, PERSON);
    assert!(desk.starts(ticket));
    // What happens before the request is sent does not count.
    desk.pass(MINUTE);
    desk.line.sent(turn.place, desk.now);
    desk.pass(first);
    let measured = desk.line.answered(turn.place, desk.now);
    assert_eq!(desk.line.answered(turn.place, desk.now), None, "only once");
    desk.end(turn);
    measured.map(|measured| measured.time)
}

fn measure(desk: &mut Desk) {
    for _round in 0..4 {
        for n in 1..=2 {
            let turn = desk.alone(n);
            answer(desk, turn, 32 * SECOND);
            let turn = desk.alone(n);
            answer(desk, turn, 2 * SECOND);
        }
    }
}

#[test]
fn a_line_measures_its_switches_from_sent_to_answered() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    assert_eq!(desk.line.switch.stretch(), 5 * MINUTE);
    let first = desk.alone(1);
    assert_eq!(answer(&mut desk, first, 40 * SECOND), None);
    let again = desk.alone(1);
    let time = answer(&mut desk, again, 2 * SECOND);
    assert_eq!(time, Some(2 * SECOND));
    measure(&mut desk);
    assert_eq!(desk.line.switch.cost(), Some(30 * SECOND));
    assert_eq!(desk.line.switch.stretch(), 5 * MINUTE);
}

#[test]
fn a_summary_before_the_round_is_what_reads_the_conversation() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    measure(&mut desk);
    let turn = desk.alone(1);
    let ticket = desk.join(turn, PERSON);
    assert!(desk.starts(ticket));
    desk.line.sent(turn.place, desk.now);
    desk.pass(MINUTE);
    // The round uses the same slot, and the server knows the conversation again.
    desk.line.sent(turn.place, desk.now);
    desk.pass(SECOND);
    let measured = desk.line.answered(turn.place, desk.now);
    let measured = measured.map(|measured| (measured.reading, measured.time));
    assert_eq!(measured, Some((Reading::Same, SECOND)));
}

#[test]
fn a_new_limit_measures_anew_and_a_new_order_does_not() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    measure(&mut desk);
    let now = desk.now;
    let mut set = |limit, order, revision| {
        desk.line
            .configure(&server(Some(limit), order, revision), now);
        desk.line.switch.cost().is_some()
    };
    assert!(set(1, QueueOrder::TakeTurns, 2));
    assert!(!set(2, QueueOrder::TakeTurns, 3));
}

#[test]
fn a_server_without_a_limit_measures_nothing() {
    let mut desk = Desk::new(None, QueueOrder::ToEnd);
    measure(&mut desk);
    assert_eq!(desk.line.switch.cost(), None);
}

#[test]
fn a_request_without_an_answer_measures_nothing() {
    let mut desk = Desk::new(Some(1), QueueOrder::ToEnd);
    let turn = desk.alone(1);
    for _request in 0..2 {
        let ticket = desk.join(turn, PERSON);
        assert!(desk.starts(ticket));
        assert_eq!(desk.line.answered(turn.place, desk.now), None, "not sent");
        desk.line.sent(turn.place, desk.now);
        desk.pass(MINUTE);
        desk.release(turn);
        assert_eq!(desk.line.answered(turn.place, desk.now), None, "too late");
    }
}
