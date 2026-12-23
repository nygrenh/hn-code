//! The note that tells a new turn how its failed or interrupted parent ended.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::{
    BranchTurn, TurnState,
    re_exports::{Effects, FailureClass, TurnId},
};

/// How the parent of the current turn ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParentEnd {
    /// The parent turn; also the handle its scripts are listed by.
    pub turn: TurnId,
    /// Its state.
    pub state: TurnState,
    /// The failure class when it failed.
    pub failure_class: Option<FailureClass>,
    /// The effect evidence when it did not complete.
    pub effects: Option<Effects>,
    /// Generated tool calls that were never admitted.
    pub omitted_calls: u32,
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
            turn: turn.turn.turn_id,
            state: turn.turn.state,
            failure_class: turn.turn.failure_class,
            effects: turn.turn.ending_effects,
            omitted_calls,
        }
    }

    /// The note for the model; `None` unless the turn failed or was interrupted.
    ///
    /// `scripts` adds how to look its scripts up.
    pub(super) fn note(&self, scripts: bool) -> Option<String> {
        let how = match self.state {
            TurnState::Failed => format!(
                "failed: {}",
                self.failure_class.map_or("unknown cause", reason)
            ),
            TurnState::Interrupted => "was interrupted".to_owned(),
            _ => return None,
        };
        let turn = self.turn;
        let effects = match self.effects {
            Some(Effects::None) => "It changed nothing.",
            _ => "It may have changed files or run commands; those effects are not undone.",
        };
        let mut note = format!("[Note from the system: the previous turn {turn} {how}. {effects}");
        if self.omitted_calls > 0 {
            note.push_str(&format!(
                " {} generated tool calls were omitted and never ran.",
                self.omitted_calls
            ));
        }
        if scripts {
            note.push_str(&format!(
                " To see what ran, list its scripts from a script with \
                 read_output(\"{turn}\", kind=\"scripts\"), then one script's calls with \
                 kind=\"calls\"."
            ));
        }
        note.push_str(" Check the current state before repeating work.]");
        Some(note)
    }
}

/// Whether later requests must leave this turn and everything older out.
pub(super) fn is_cutoff(turn: &BranchTurn) -> bool {
    turn.turn.failure_class == Some(FailureClass::ContextTooLarge)
}

const fn reason(class: FailureClass) -> &'static str {
    match class {
        FailureClass::ContextTooLarge => {
            "its context was too large, so it and older turns are left out here"
        }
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
