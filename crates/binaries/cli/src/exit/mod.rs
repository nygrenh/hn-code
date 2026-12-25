//! Process exit codes: distinct per failure class, stable for scripts.
//!
//! A mutating command rerun with the same `--idempotency-key` replays the
//! original answer, so it exits and prints as the first run did, except that
//! JSON output says `"replayed": true`.
//!
//! | code | meaning |
//! |---|---|
//! | 0 | success; with `--wait`, the turn or workspace action succeeded |
//! | 1 | internal failure (runtime, terminal, protocol) |
//! | 2 | usage error: bad arguments or no master/session to act on |
//! | 3 | local configuration or store failure (`client.db`, key store) |
//! | 4 | the master could not be reached, or refuses this device |
//! | 5 | the master rejected the request |
//! | 6 | pairing failed |
//! | 7 | the deadline passed; a change may or may not have been applied |
//! | 8 | `--wait`: the turn or workspace action failed; `projects env capture`: the capture failed |
//! | 9 | `--wait`: the turn or workspace action was stopped; `projects env capture`: it was cancelled |
//! | 10 | `--wait`: the turn or workspace action was interrupted; `projects env capture`: the master stopped |
//! | 11 | `approve`/`deny`: the approval was already resolved (the message says how and by whom) |
//! | 12 | conflict: a queue edit was made against a stale item revision, the master refused a precondition, a plan could not be answered now (the message says why), or `--idempotency-key` was already used for a different change; nothing changed. `--rebase` re-issues revision-checked edits against the current revision. Also `devices revoke` (or `masters rm --revoke`) of the master's last active device (`last_device`), and `invites create` rerun with the key of an invite that was used, expired or revoked (`invite_consumed`) |
//! | 13 | `--wait`: the turn's last reply was cut off, by an output limit or the provider's content filter |
//! | 14 | the command waits for a request that needs an answer first: which model writes a summary. The question was printed and the request stays queued |
//! | 130 | interrupted by Ctrl-C |
use crate::prelude::*;

use client_state::view::{TurnOutcome, WorkspaceOutcome};

/// How the process ends.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Exit {
    Success,
    Internal,
    Usage,
    Config,
    Unreachable,
    Rejected,
    Pairing,
    Timeout,
    ApprovalResolved,
    Conflict,
    TurnFailed,
    TurnStopped,
    TurnInterrupted,
    TurnCutOff,
    ChoiceNeeded,
    Interrupted,
}

impl Exit {
    /// Every exit, for the distinctness test.
    #[cfg(test)]
    pub(crate) const ALL: [Self; 16] = [
        Self::Success,
        Self::Internal,
        Self::Usage,
        Self::Config,
        Self::Unreachable,
        Self::Rejected,
        Self::Pairing,
        Self::Timeout,
        Self::ApprovalResolved,
        Self::Conflict,
        Self::TurnFailed,
        Self::TurnStopped,
        Self::TurnInterrupted,
        Self::TurnCutOff,
        Self::ChoiceNeeded,
        Self::Interrupted,
    ];

    /// The process exit code.
    pub(crate) const fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Internal => 1,
            Self::Usage => 2,
            Self::Config => 3,
            Self::Unreachable => 4,
            Self::Rejected => 5,
            Self::Pairing => 6,
            Self::Timeout => 7,
            Self::TurnFailed => 8,
            Self::TurnStopped => 9,
            Self::TurnInterrupted => 10,
            Self::ApprovalResolved => 11,
            Self::Conflict => 12,
            Self::TurnCutOff => 13,
            Self::ChoiceNeeded => 14,
            Self::Interrupted => 130,
        }
    }

    /// The exit of a failed command.
    pub(crate) const fn of(kind: &ErrorKind) -> Self {
        match kind {
            ErrorKind::Usage => Self::Usage,
            ErrorKind::Config | ErrorKind::LocalStore => Self::Config,
            ErrorKind::Unreachable => Self::Unreachable,
            ErrorKind::Pairing => Self::Pairing,
            ErrorKind::Rejected => Self::Rejected,
            ErrorKind::ApprovalResolved => Self::ApprovalResolved,
            ErrorKind::Conflict => Self::Conflict,
            ErrorKind::Timeout => Self::Timeout,
            ErrorKind::Interrupted => Self::Interrupted,
            ErrorKind::Terminal | ErrorKind::Runtime => Self::Internal,
        }
    }

    /// The exit of a turn `send --wait` watched to its end.
    pub(crate) const fn of_turn(outcome: TurnOutcome) -> Self {
        match outcome {
            TurnOutcome::Completed => Self::Success,
            TurnOutcome::Stopped => Self::TurnStopped,
            TurnOutcome::Interrupted => Self::TurnInterrupted,
            TurnOutcome::CutOff => Self::TurnCutOff,
            TurnOutcome::Failed | TurnOutcome::Unknown(_) => Self::TurnFailed,
        }
    }

    /// The exit of a workspace action `--wait` watched to its end.
    pub(crate) const fn of_action(outcome: WorkspaceOutcome) -> Self {
        match outcome {
            WorkspaceOutcome::Succeeded => Self::Success,
            WorkspaceOutcome::Stopped => Self::TurnStopped,
            WorkspaceOutcome::Interrupted => Self::TurnInterrupted,
            WorkspaceOutcome::Failed | WorkspaceOutcome::Unknown(_) => Self::TurnFailed,
        }
    }
}
