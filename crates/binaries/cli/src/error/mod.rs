//! Error reporting and translations from the crates the CLI drives.
use crate::prelude::*;

use client_state::re_exports::DeviceId;
use client_state::view::{IntentFailure, MutationKind, PreconditionView, RpcFailureDetail};
use observe_base::tracing::debug;

/// Machine-readable name of an error kind, for `--json`.
pub(crate) const fn kind_name(kind: &ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Usage => "usage",
        ErrorKind::Config => "config",
        ErrorKind::LocalStore => "local_store",
        ErrorKind::Unreachable => "unreachable",
        ErrorKind::Pairing => "pairing",
        ErrorKind::Rejected => "rejected",
        ErrorKind::ApprovalResolved => "approval_resolved",
        ErrorKind::Conflict => "conflict",
        ErrorKind::Timeout => "timeout",
        ErrorKind::Interrupted => "interrupted",
        ErrorKind::Terminal => "terminal",
        ErrorKind::Runtime => "runtime",
    }
}

/// Prints the safe message of a failed command to stderr and picks the exit.
/// With `json`, stderr gets one JSON object instead.
pub(crate) fn report(error: &Error, json: bool) -> Exit {
    debug!(?error, "command failed");
    let exit = Exit::of(&error.kind());
    if json {
        let value = serde_json::json!({
            "error": {
                "kind": kind_name(&error.kind()),
                "message": error.message(),
                "exit_code": exit.code(),
            }
        });
        eprintln!("{value}");
    } else {
        eprintln!("hn-code: {}", error.message());
    }
    exit
}

impl Error {
    /// A runtime handle or task failure.
    pub(crate) fn runtime(error: client_runtime::Error) -> Self {
        match error.kind() {
            client_runtime::ErrorKind::LocalStore => {
                cli_err!(LocalStore, "local client store failed", error)
            }
            client_runtime::ErrorKind::Busy => {
                cli_err!(Rejected, "the client is busy; try again", error)
            }
            _ => cli_err!(Runtime, "client runtime failed", error),
        }
    }

    /// An intent that ended without success; `own` is this device on the
    /// intent's master, for saying who won an approval race, and `change` the
    /// kind of change it sent, for wording a stale-revision hint.
    pub(crate) fn intent(
        failure: &IntentFailure,
        own: Option<DeviceId>,
        change: Option<MutationKind>,
    ) -> Self {
        let message = intent_message(failure, None);
        match failure {
            IntentFailure::ApprovalResolved { state, by } => cli_err!(
                ApprovalResolved,
                crate::approval::resolved_message(*state, *by, own)
            ),
            IntentFailure::UnknownMaster
            | IntentFailure::NotConnected
            | IntentFailure::ConnectionLost
            | IntentFailure::MasterUnavailable => cli_err!(Unreachable, message),
            IntentFailure::Timeout | IntentFailure::Abandoned => cli_err!(Timeout, message),
            IntentFailure::PlanRefused(refusal) => cli_err!(
                Conflict,
                crate::approval::plan_refusal_text(*refusal, own, &[])
            ),
            IntentFailure::ChoiceClosed(_) => cli_err!(Conflict, message),
            IntentFailure::Conflict(failure) => {
                let hint = match failure.detail {
                    RpcFailureDetail::Precondition(PreconditionView::Revision(current)) => {
                        revision_hint(current, change)
                    }
                    RpcFailureDetail::Precondition(PreconditionView::LastDevice) => String::from(
                        " (it is the master's last active device; revoke it on the master itself)",
                    ),
                    RpcFailureDetail::Precondition(PreconditionView::InviteConsumed) => {
                        String::from(
                            " (the invite was used, expired or revoked; create a new one without this key)",
                        )
                    }
                    RpcFailureDetail::None
                    | RpcFailureDetail::Field(_)
                    | RpcFailureDetail::Folder(_)
                    | RpcFailureDetail::Scratch(_)
                    | RpcFailureDetail::NotFound(_)
                    | RpcFailureDetail::Precondition(
                        PreconditionView::SessionBusy(_)
                        | PreconditionView::Archived
                        | PreconditionView::ProjectArchived
                        | PreconditionView::AlreadyRegistered(_)
                        | PreconditionView::NameTaken
                        | PreconditionView::InUse(_)
                        | PreconditionView::ApprovalResolved { .. }
                        | PreconditionView::PlanRefused(_)
                        | PreconditionView::ChoiceClosed(_)
                        | PreconditionView::ItemState(_)
                        | PreconditionView::UploadOffset(_)
                        | PreconditionView::UploadIncomplete
                        | PreconditionView::LaneMismatch
                        | PreconditionView::ActiveSessions(_)
                        | PreconditionView::CaptureRunning
                        | PreconditionView::Environment(_)
                        | PreconditionView::Other,
                    ) => String::new(),
                };
                cli_err!(Conflict, format!("{message}, nothing changed{hint}"))
            }
            IntentFailure::IdempotencyConflict(_) => cli_err!(
                Conflict,
                "the idempotency key was already used for a different change; nothing changed"
            ),
            IntentFailure::Discarded => {
                cli_err!(Conflict, "the change conflicted and was discarded")
            }
            IntentFailure::UnexpectedResponse { .. }
            | IntentFailure::MalformedResponse
            | IntentFailure::EntropyUnavailable => cli_err!(Runtime, message),
            IntentFailure::Busy
            | IntentFailure::OutboxFull
            | IntentFailure::InvalidRequest { .. }
            | IntentFailure::TooLarge
            | IntentFailure::Rejected(_)
            | IntentFailure::UploadFailed => {
                cli_err!(Rejected, message)
            }
        }
    }

    /// A read of a scratch folder or file that got no answer.
    pub(crate) fn scratch(failure: &IntentFailure, folder: bool) -> Self {
        match failure {
            IntentFailure::Rejected(_) => {
                let wording = client_present::scratch_failure(failure, folder, None);
                cli_err!(Rejected, message(&wording))
            }
            _ => Self::intent(failure, None, None),
        }
    }

    /// The terminal could not be driven.
    pub(crate) fn terminal(message: &'static str, error: tui_inline::Error) -> Self {
        cli_err!(Terminal, message, error)
    }
}

pub(crate) fn intent_message(
    failure: &IntentFailure,
    master: Option<client_state::re_exports::MasterId>,
) -> String {
    message(&client_present::failure(failure, master))
}

/// `wording` as sentences of their own.
pub(crate) fn sentences(wording: &client_present::Wording) -> String {
    match &wording.detail {
        Some(detail) => format!("{}. {}.", wording.headline, detail.trim_end_matches('.')),
        None => format!("{}.", wording.headline),
    }
}

fn message(wording: &client_present::Wording) -> String {
    let headline = wording.headline(client_present::Case::Lower);
    match &wording.detail {
        Some(detail) => format!("{headline}: {detail}"),
        None => headline,
    }
}

/// What to do about a stale revision: projects are reread on a rerun, queue
/// items can also be rebased.
fn revision_hint(current: u32, change: Option<MutationKind>) -> String {
    match change {
        Some(MutationKind::UpdateProject | MutationKind::UnarchiveProject) => {
            format!(" (the project changed and is at revision {current}; rerun)")
        }
        None
        | Some(
            MutationKind::RegisterProject
            | MutationKind::ArchiveProject
            | MutationKind::CreateSession
            | MutationKind::RenameSession
            | MutationKind::ArchiveSession
            | MutationKind::UnarchiveSession
            | MutationKind::DeleteSession
            | MutationKind::SendTurn
            | MutationKind::Regenerate
            | MutationKind::EditAndResend
            | MutationKind::Retry
            | MutationKind::SetActiveBranch
            | MutationKind::Summarise
            | MutationKind::SelectContextRoot
            | MutationKind::SetPolicy
            | MutationKind::GenerateTitle
            | MutationKind::MoveQueueItem
            | MutationKind::ReplaceQueueItem
            | MutationKind::SetQueueItemOptions
            | MutationKind::CancelQueueItem
            | MutationKind::Stop
            | MutationKind::AddProfile
            | MutationKind::UpdateProfile
            | MutationKind::SetProfileSecret
            | MutationKind::RespondApproval
            | MutationKind::RespondPlan
            | MutationKind::RespondSummaryChoice
            | MutationKind::Execute
            | MutationKind::CreateInvite
            | MutationKind::RevokeInvite
            | MutationKind::RenameDevice
            | MutationKind::RevokeDevice,
        ) => {
            format!(" (the item is at revision {current}; rerun or pass --rebase)")
        }
    }
}
