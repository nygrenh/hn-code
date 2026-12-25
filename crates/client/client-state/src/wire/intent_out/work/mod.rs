//! Work-item and queue-edit request bodies.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use id_base::IdempotencyKey;
use protocol::{
    BlobRefW, CancelQueueItem, ClientBody, EditAndResendItem, EnqueueEditAndResend, EnqueueExecute,
    EnqueueGenerateTitle, EnqueueRegenerate, EnqueueRetry, EnqueueSelectContextRoot,
    EnqueueSetActiveBranch, EnqueueSetPolicy, EnqueueSummarise, EnqueueTurn, ExecuteItem,
    MoveQueueItem, MoveTo, ProfileChoice, RegenerateItem, ReplaceQueueItem, SelectContextRootItem,
    SetActiveBranchItem, SetPolicyItem, SetQueueItemOptions, Stop, SummariseItem, TimeoutChoice,
    TurnItem,
};

use super::{content, wire_delivery, wire_mode, wire_overrides, wire_rule};
use crate::view::{
    ApprovalTimeoutChange, IntentFailure, Mutation, ProfileChange, QueueMove, StopRequest,
};

/// The body of a session work or queue mutation; `None` for other mutations.
pub(super) fn work_body(
    mutation: &Mutation,
    key: IdempotencyKey,
    blob: Option<&BlobRefW>,
) -> Result<Option<ClientBody>, IntentFailure> {
    let body = match mutation {
        Mutation::SendTurn {
            session,
            markdown,
            overrides,
            delivery,
        } => ClientBody::EnqueueTurn(EnqueueTurn {
            session_id: *session.id(),
            idempotency_key: key,
            item: TurnItem {
                content: content(markdown, blob),
                attachments: Vec::new(),
                overrides: wire_overrides(*overrides),
                delivery: wire_delivery(*delivery),
            },
        }),
        Mutation::Regenerate {
            session,
            turn,
            overrides,
        } => ClientBody::EnqueueRegenerate(EnqueueRegenerate {
            session_id: *session.id(),
            idempotency_key: key,
            item: RegenerateItem {
                turn_id: *turn,
                overrides: wire_overrides(*overrides),
            },
        }),
        Mutation::EditAndResend {
            session,
            turn,
            markdown,
            overrides,
        } => ClientBody::EnqueueEditAndResend(EnqueueEditAndResend {
            session_id: *session.id(),
            idempotency_key: key,
            item: EditAndResendItem {
                turn_id: *turn,
                content: content(markdown, blob),
                attachments: Vec::new(),
                overrides: wire_overrides(*overrides),
            },
        }),
        Mutation::Retry {
            session,
            item,
            overrides,
        } => ClientBody::EnqueueRetry(EnqueueRetry {
            session_id: *session.id(),
            idempotency_key: key,
            item_id: *item,
            overrides: overrides.map(wire_overrides),
        }),
        Mutation::SetActiveBranch { session, leaf } => {
            ClientBody::EnqueueSetActiveBranch(EnqueueSetActiveBranch {
                session_id: *session.id(),
                idempotency_key: key,
                item: SetActiveBranchItem {
                    leaf_turn_id: *leaf,
                },
            })
        }
        Mutation::Summarise { session, focus } => ClientBody::EnqueueSummarise(EnqueueSummarise {
            session_id: *session.id(),
            idempotency_key: key,
            item: SummariseItem {
                focus: focus.clone(),
            },
        }),
        Mutation::SelectContextRoot {
            session,
            turn,
            root,
        } => ClientBody::EnqueueSelectContextRoot(EnqueueSelectContextRoot {
            session_id: *session.id(),
            idempotency_key: key,
            item: SelectContextRootItem {
                turn_id: *turn,
                context_root_id: *root,
            },
        }),
        Mutation::SetPolicy {
            session,
            mode,
            default_profile,
            add_rules,
            remove_rules,
            approval_timeout,
        } => ClientBody::EnqueueSetPolicy(EnqueueSetPolicy {
            session_id: *session.id(),
            idempotency_key: key,
            item: SetPolicyItem {
                mode: mode.map(wire_mode),
                default_profile: match default_profile {
                    ProfileChange::Keep => ProfileChoice::Keep,
                    ProfileChange::Set(profile) => ProfileChoice::Set(*profile),
                    ProfileChange::Clear => ProfileChoice::Clear,
                },
                add_rules: add_rules
                    .iter()
                    .map(|rule| wire_rule(rule, "add_rules"))
                    .collect::<Result<_, _>>()?,
                remove_rules: remove_rules.clone(),
                approval_timeout: match approval_timeout {
                    ApprovalTimeoutChange::Keep => TimeoutChoice::Keep,
                    ApprovalTimeoutChange::Seconds(seconds) => TimeoutChoice::Set(*seconds),
                    ApprovalTimeoutChange::Unlimited => TimeoutChoice::Unlimited,
                },
            },
        }),
        Mutation::GenerateTitle { session } => {
            ClientBody::EnqueueGenerateTitle(EnqueueGenerateTitle {
                session_id: *session.id(),
                idempotency_key: key,
            })
        }
        Mutation::MoveQueueItem {
            session,
            item,
            expected_revision,
            to,
        } => ClientBody::MoveQueueItem(MoveQueueItem {
            session_id: *session.id(),
            idempotency_key: key,
            item_id: *item,
            expected_revision: *expected_revision,
            to: match to {
                QueueMove::Head => MoveTo::Head,
                QueueMove::Tail => MoveTo::Tail,
                QueueMove::Before(anchor) => MoveTo::Before(*anchor),
                QueueMove::After(anchor) => MoveTo::After(*anchor),
            },
        }),
        Mutation::ReplaceQueueItem {
            session,
            item,
            expected_revision,
            markdown,
        } => ClientBody::ReplaceQueueItem(ReplaceQueueItem {
            session_id: *session.id(),
            idempotency_key: key,
            item_id: *item,
            expected_revision: *expected_revision,
            content: content(markdown, blob),
            attachments: Vec::new(),
        }),
        Mutation::SetQueueItemOptions {
            session,
            item,
            expected_revision,
            delivery,
            overrides,
        } => ClientBody::SetQueueItemOptions(SetQueueItemOptions {
            session_id: *session.id(),
            idempotency_key: key,
            item_id: *item,
            expected_revision: *expected_revision,
            delivery: delivery.map(wire_delivery),
            overrides: overrides.map(wire_overrides),
        }),
        Mutation::CancelQueueItem {
            session,
            item,
            expected_revision,
        } => ClientBody::CancelQueueItem(CancelQueueItem {
            session_id: *session.id(),
            idempotency_key: key,
            item_id: *item,
            expected_revision: *expected_revision,
        }),
        Mutation::Stop { session, request } => ClientBody::Stop(Stop {
            session_id: *session.id(),
            idempotency_key: key,
            scope: match request {
                StopRequest::RunningTurn => protocol::StopScope::RunningTurn,
                StopRequest::Item(item) => protocol::StopScope::Item(*item),
                StopRequest::Everything => protocol::StopScope::Everything,
            },
        }),
        Mutation::Execute {
            session,
            argv,
            cwd,
            timeout_s,
        } => ClientBody::EnqueueExecute(EnqueueExecute {
            session_id: *session.id(),
            idempotency_key: key,
            item: ExecuteItem {
                argv: argv.clone(),
                cwd: cwd.clone(),
                timeout_s: *timeout_s,
            },
        }),
        Mutation::RegisterProject { .. }
        | Mutation::UpdateProject { .. }
        | Mutation::ArchiveProject { .. }
        | Mutation::UnarchiveProject { .. }
        | Mutation::CreateSession { .. }
        | Mutation::RenameSession { .. }
        | Mutation::ArchiveSession { .. }
        | Mutation::UnarchiveSession { .. }
        | Mutation::DeleteSession { .. }
        | Mutation::AddProfile { .. }
        | Mutation::UpdateProfile { .. }
        | Mutation::SetProfileSecret { .. }
        | Mutation::RespondApproval { .. }
        | Mutation::RespondPlan { .. }
        | Mutation::RespondSummaryChoice { .. }
        | Mutation::CreateInvite { .. }
        | Mutation::RevokeInvite { .. }
        | Mutation::RenameDevice { .. }
        | Mutation::RevokeDevice { .. } => return Ok(None),
    };
    Ok(Some(body))
}
