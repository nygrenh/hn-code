//! Exit codes are distinct and follow the error kind or turn outcome.
use crate::prelude::*;

use std::collections::HashSet;

use client_state::view::TurnOutcome;

#[test]
fn every_exit_has_a_distinct_code() {
    let codes: HashSet<u8> = Exit::ALL.iter().map(|exit| exit.code()).collect();
    assert_eq!(codes.len(), Exit::ALL.len());
    assert_eq!(Exit::Success.code(), 0);
    assert_eq!(Exit::Usage.code(), 2);
}

#[test]
fn error_kinds_map_to_their_exit() {
    let table = [
        (ErrorKind::Usage, Exit::Usage),
        (ErrorKind::Config, Exit::Config),
        (ErrorKind::LocalStore, Exit::Config),
        (ErrorKind::Unreachable, Exit::Unreachable),
        (ErrorKind::Pairing, Exit::Pairing),
        (ErrorKind::Rejected, Exit::Rejected),
        (ErrorKind::Timeout, Exit::Timeout),
        (ErrorKind::Interrupted, Exit::Interrupted),
        (ErrorKind::Terminal, Exit::Internal),
        (ErrorKind::Runtime, Exit::Internal),
    ];
    for (kind, exit) in table {
        assert_eq!(Exit::of(&kind), exit, "{kind:?}");
    }
}

#[test]
fn turn_outcomes_map_to_their_exit() {
    assert_eq!(Exit::of_turn(TurnOutcome::Completed), Exit::Success);
    assert_eq!(Exit::of_turn(TurnOutcome::Failed), Exit::TurnFailed);
    assert_eq!(Exit::of_turn(TurnOutcome::CutOff), Exit::TurnCutOff);
    assert_eq!(Exit::TurnCutOff.code(), 13);
    assert_eq!(Exit::of_turn(TurnOutcome::Stopped), Exit::TurnStopped);
    assert_eq!(
        Exit::of_turn(TurnOutcome::Interrupted),
        Exit::TurnInterrupted
    );
    assert_eq!(Exit::of_turn(TurnOutcome::Unknown(99)), Exit::TurnFailed);
}
