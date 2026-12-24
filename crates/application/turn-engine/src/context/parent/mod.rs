//! The note that tells a turn how its failed, stopped or interrupted parent ended.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::KeptCall;
use session::{
    BranchTurn, TurnState,
    re_exports::{ContextRootId, Effects, FailureClass},
};

/// How the parent of a turn ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParentEnd {
    /// Its state.
    pub state: TurnState,
    /// The failure class when it failed.
    pub failure_class: Option<FailureClass>,
    /// The effect evidence when it did not complete.
    pub effects: Option<Effects>,
    /// Generated tool calls that were never admitted.
    pub omitted_calls: u32,
    /// What its last script did, if that was cut off.
    pub cut_off: CutOff,
}

/// The calls of a script that ended before it could tell the model about them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CutOff {
    /// Finished calls to name, those that are costly to repeat first.
    pub finished: Vec<KeptCall>,
    /// Finished calls beyond those.
    pub more: usize,
    /// Calls that started, may have changed something, and did not finish.
    pub unfinished: Vec<KeptCall>,
}

impl ParentEnd {
    /// Reads the end from a branch turn.
    pub fn of(turn: &BranchTurn) -> Self {
        let omitted_calls = turn
            .rounds
            .iter()
            .filter_map(|round| {
                let admission = round.admission?;
                Some(round.intent_count.saturating_sub(admission.admitted))
            })
            .fold(0, u32::saturating_add);
        Self {
            state: turn.turn.state,
            failure_class: turn.turn.failure_class,
            effects: turn.turn.ending_effects,
            omitted_calls,
            cut_off: CutOff::default(),
        }
    }

    /// The note for the model; `None` when the turn ended as the model already knows.
    pub(super) fn note(&self) -> Option<String> {
        let CutOff {
            finished,
            more,
            unfinished,
        } = &self.cut_off;
        let how = match self.state {
            TurnState::Failed => format!(
                "failed: {}",
                self.failure_class.map_or("unknown cause", reason)
            ),
            TurnState::Interrupted => "was interrupted".to_owned(),
            TurnState::Stopped if !finished.is_empty() || !unfinished.is_empty() => {
                "was stopped by the user".to_owned()
            }
            _ => return None,
        };
        let effects = match self.effects {
            Some(Effects::None) => "It changed nothing.",
            _ => "It may have changed files or run commands; those effects are not undone.",
        };
        let mut note = format!("[Note from the system: the previous turn {how}. {effects}");
        if self.omitted_calls > 0 {
            note.push_str(&format!(
                " {} generated tool calls were omitted and never ran.",
                self.omitted_calls
            ));
        }
        if !finished.is_empty() {
            note.push_str(&format!(
                " Finished before its script ended, with the result kept: {}",
                joined(finished)
            ));
            if *more > 0 {
                note.push_str(&format!("; {more} more, which recent_calls() lists"));
            }
            note.push('.');
        }
        if !unfinished.is_empty() {
            note.push_str(&format!(
                " Started but not finished, so it may have done part of its work: {}.",
                joined(unfinished)
            ));
        }
        note.push_str(" Check the current state before repeating work.]");
        Some(note)
    }
}

fn joined(calls: &[KeptCall]) -> String {
    calls
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether requests from `root` must leave this turn and everything older out: it failed for its
/// size, and no root was made since.
pub(super) fn is_cutoff(turn: &BranchTurn, root: Option<ContextRootId>) -> bool {
    let sent = turn.rounds.last().map(|round| round.measured.root);
    turn.turn.failure_class == Some(FailureClass::ContextTooLarge)
        && sent.unwrap_or(turn.turn.entry.root) == root
}

const fn reason(class: FailureClass) -> &'static str {
    match class {
        FailureClass::ContextTooLarge => "its context was too large",
        FailureClass::TurnBudgetExceeded => "its time budget was spent",
        FailureClass::ProviderTimeout => "the model provider timed out",
        FailureClass::ProviderInvalidRequest => "the model provider rejected the request",
        FailureClass::ProviderInvalidResponse => "the model provider sent an invalid response",
        FailureClass::WorkspaceBusy => "the workspace stayed busy",
        FailureClass::ResourceBusy => "a shared resource stayed busy",
        FailureClass::WorkspaceError => "the workspace could not be used",
        FailureClass::Internal => "an internal error",
        _ => "a provider or system error",
    }
}
