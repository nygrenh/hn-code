//! Stored request bodies back to changes: the inverse of `intent_out` for every
//! kind the outbox stores.
use crate::prelude::*;

use id_base::{IdempotencyKey, MasterId};
use protocol::{AllowRuleSpecW, ClientBody, Decision, MessageContent, MoveTo, ProfileChoice};

use crate::view::{
    AllowRule, ApprovalDecision, ApprovalTimeoutChange, Delivery, Mode, Mutation, PlanAnswer,
    PlanStart, ProfileChange, QueueMove, RuleMatcher, SessionPolicyChoice, StopRequest,
    SummaryWriter, ToolEffect, TurnOverrides,
};

fn mode(mode: protocol::Mode) -> Mode {
    Mode::from_code(mode.get())
}

fn overrides(overrides: protocol::TurnOverrides) -> TurnOverrides {
    TurnOverrides {
        profile: overrides.profile,
        mode: overrides.mode.map(mode),
    }
}

const fn delivery(delivery: protocol::Delivery) -> Delivery {
    match delivery {
        protocol::Delivery::NextTurn => Delivery::NextTurn,
        protocol::Delivery::Steer => Delivery::Steer,
    }
}

/// Only inline text is stored; an uploaded message is never written.
fn markdown(content: MessageContent) -> Option<String> {
    match content {
        MessageContent::Inline { markdown } => Some(markdown),
        MessageContent::Blob { .. } => None,
    }
}

pub(crate) fn rule(rule: AllowRuleSpecW) -> Option<AllowRule> {
    let matcher = match protocol::RuleMatcher::from_open(&rule.matcher).ok()?? {
        protocol::RuleMatcher::Any => RuleMatcher::Any,
        protocol::RuleMatcher::ArgvPrefix(argv) => RuleMatcher::ArgvPrefix(argv),
        protocol::RuleMatcher::PathGlob(glob) => RuleMatcher::PathGlob(glob),
    };
    Some(AllowRule {
        tool: rule.tool,
        effect: ToolEffect::from_code(rule.effect.get()),
        matcher,
        environment: rule.environment.map(super::environment::identity),
    })
}

/// The change and key a stored body of `master` holds; `None` for a kind the
/// outbox never stores or a value this build cannot read back.
pub(crate) fn stored_mutation(
    master: MasterId,
    body: ClientBody,
) -> Option<(Mutation, IdempotencyKey)> {
    let session = |id| Q::new(master, id);
    Some(match body {
        ClientBody::RegisterProject(body) => (
            Mutation::RegisterProject {
                master,
                name: body.name,
                repo_path: body.repo_path,
            },
            body.idempotency_key,
        ),
        ClientBody::UpdateProject(body) => (
            Mutation::UpdateProject {
                project: Q::new(master, body.project_id),
                expected_revision: body.expected_revision,
                name: body.name,
            },
            body.idempotency_key,
        ),
        ClientBody::ArchiveProject(body) => (
            Mutation::ArchiveProject {
                project: Q::new(master, body.project_id),
            },
            body.idempotency_key,
        ),
        ClientBody::UnarchiveProject(body) => (
            Mutation::UnarchiveProject {
                project: Q::new(master, body.project_id),
                expected_revision: body.expected_revision,
            },
            body.idempotency_key,
        ),
        ClientBody::CreateSession(body) => (
            Mutation::CreateSession {
                project: Q::new(master, body.project_id),
                title: body.title,
                policy: body.policy.map(|policy| SessionPolicyChoice {
                    mode: policy.mode.map(mode),
                    default_profile: policy.default_profile,
                }),
            },
            body.idempotency_key,
        ),
        ClientBody::RenameSession(body) => (
            Mutation::RenameSession {
                session: session(body.session_id),
                title: body.title,
            },
            body.idempotency_key,
        ),
        ClientBody::ArchiveSession(body) => (
            Mutation::ArchiveSession {
                session: session(body.session_id),
            },
            body.idempotency_key,
        ),
        ClientBody::UnarchiveSession(body) => (
            Mutation::UnarchiveSession {
                session: session(body.session_id),
            },
            body.idempotency_key,
        ),
        ClientBody::DeleteSession(body) => (
            Mutation::DeleteSession {
                session: session(body.session_id),
            },
            body.idempotency_key,
        ),
        ClientBody::RespondApproval(body) => (
            Mutation::RespondApproval {
                session: session(body.session_id),
                approval: body.approval_id,
                decision: match body.decision {
                    Decision::Approve => ApprovalDecision::Approve,
                    Decision::Deny { reason } => ApprovalDecision::Deny { reason },
                },
                remember: match body.remember {
                    Some(remember) => Some(rule(remember)?),
                    None => None,
                },
            },
            body.idempotency_key,
        ),
        ClientBody::RespondPlan(body) => (
            Mutation::RespondPlan {
                session: session(body.session_id),
                plan: body.plan_id,
                expected_leaf: body.expected_leaf,
                answer: match body.answer {
                    protocol::PlanAnswerW::Accept { start, note } => PlanAnswer::Accept {
                        start: PlanStart::from_code(start.get()),
                        note,
                    },
                    protocol::PlanAnswerW::Reject => PlanAnswer::Reject,
                },
            },
            body.idempotency_key,
        ),
        ClientBody::RespondSummaryChoice(body) => (
            Mutation::RespondSummaryChoice {
                session: session(body.session_id),
                choice: body.choice_id,
                writer: SummaryWriter::from_code(body.writer.get()),
            },
            body.idempotency_key,
        ),
        ClientBody::RevokeInvite(body) => (
            Mutation::RevokeInvite {
                master,
                invite: body.invite_id,
            },
            body.idempotency_key,
        ),
        ClientBody::RenameDevice(body) => (
            Mutation::RenameDevice {
                master,
                device: body.device_id,
                name: body.name,
            },
            body.idempotency_key,
        ),
        ClientBody::RevokeDevice(body) => (
            Mutation::RevokeDevice {
                master,
                device: body.device_id,
            },
            body.idempotency_key,
        ),
        body => return stored_work(master, body),
    })
}

/// Work and queue edits.
fn stored_work(master: MasterId, body: ClientBody) -> Option<(Mutation, IdempotencyKey)> {
    let session = |id| Q::new(master, id);
    Some(match body {
        ClientBody::EnqueueTurn(body) => (
            Mutation::SendTurn {
                session: session(body.session_id),
                markdown: markdown(body.item.content)?,
                overrides: overrides(body.item.overrides),
                delivery: delivery(body.item.delivery),
            },
            body.idempotency_key,
        ),
        ClientBody::EnqueueRegenerate(body) => (
            Mutation::Regenerate {
                session: session(body.session_id),
                turn: body.item.turn_id,
                overrides: overrides(body.item.overrides),
            },
            body.idempotency_key,
        ),
        ClientBody::EnqueueEditAndResend(body) => (
            Mutation::EditAndResend {
                session: session(body.session_id),
                turn: body.item.turn_id,
                markdown: markdown(body.item.content)?,
                overrides: overrides(body.item.overrides),
            },
            body.idempotency_key,
        ),
        ClientBody::EnqueueRetry(body) => (
            Mutation::Retry {
                session: session(body.session_id),
                item: body.item_id,
                overrides: body.overrides.map(overrides),
            },
            body.idempotency_key,
        ),
        ClientBody::EnqueueSetActiveBranch(body) => (
            Mutation::SetActiveBranch {
                session: session(body.session_id),
                leaf: body.item.leaf_turn_id,
            },
            body.idempotency_key,
        ),
        ClientBody::EnqueueSummarise(body) => (
            Mutation::Summarise {
                session: session(body.session_id),
                focus: body.item.focus,
            },
            body.idempotency_key,
        ),
        ClientBody::EnqueueSelectContextRoot(body) => (
            Mutation::SelectContextRoot {
                session: session(body.session_id),
                turn: body.item.turn_id,
                root: body.item.context_root_id,
            },
            body.idempotency_key,
        ),
        ClientBody::EnqueueSetPolicy(body) => (
            Mutation::SetPolicy {
                session: session(body.session_id),
                mode: body.item.mode.map(mode),
                default_profile: match body.item.default_profile {
                    ProfileChoice::Keep => ProfileChange::Keep,
                    ProfileChoice::Set(profile) => ProfileChange::Set(profile),
                    ProfileChoice::Clear => ProfileChange::Clear,
                },
                add_rules: body
                    .item
                    .add_rules
                    .into_iter()
                    .map(rule)
                    .collect::<Option<_>>()?,
                remove_rules: body.item.remove_rules,
                approval_timeout: match body.item.approval_timeout {
                    protocol::TimeoutChoice::Keep => ApprovalTimeoutChange::Keep,
                    protocol::TimeoutChoice::Set(seconds) => {
                        ApprovalTimeoutChange::Seconds(seconds)
                    }
                    protocol::TimeoutChoice::Unlimited => ApprovalTimeoutChange::Unlimited,
                },
            },
            body.idempotency_key,
        ),
        ClientBody::EnqueueGenerateTitle(body) => (
            Mutation::GenerateTitle {
                session: session(body.session_id),
            },
            body.idempotency_key,
        ),
        ClientBody::MoveQueueItem(body) => (
            Mutation::MoveQueueItem {
                session: session(body.session_id),
                item: body.item_id,
                expected_revision: body.expected_revision,
                to: match body.to {
                    MoveTo::Head => QueueMove::Head,
                    MoveTo::Tail => QueueMove::Tail,
                    MoveTo::Before(anchor) => QueueMove::Before(anchor),
                    MoveTo::After(anchor) => QueueMove::After(anchor),
                },
            },
            body.idempotency_key,
        ),
        ClientBody::ReplaceQueueItem(body) => (
            Mutation::ReplaceQueueItem {
                session: session(body.session_id),
                item: body.item_id,
                expected_revision: body.expected_revision,
                markdown: markdown(body.content)?,
            },
            body.idempotency_key,
        ),
        ClientBody::SetQueueItemOptions(body) => (
            Mutation::SetQueueItemOptions {
                session: session(body.session_id),
                item: body.item_id,
                expected_revision: body.expected_revision,
                delivery: body.delivery.map(delivery),
                overrides: body.overrides.map(overrides),
            },
            body.idempotency_key,
        ),
        ClientBody::CancelQueueItem(body) => (
            Mutation::CancelQueueItem {
                session: session(body.session_id),
                item: body.item_id,
                expected_revision: body.expected_revision,
            },
            body.idempotency_key,
        ),
        ClientBody::Stop(body) => (
            Mutation::Stop {
                session: session(body.session_id),
                request: match body.scope {
                    protocol::StopScope::RunningTurn => StopRequest::RunningTurn,
                    protocol::StopScope::Item(item) => StopRequest::Item(item),
                    protocol::StopScope::Everything => StopRequest::Everything,
                },
            },
            body.idempotency_key,
        ),
        ClientBody::EnqueueExecute(body) => (
            Mutation::Execute {
                session: session(body.session_id),
                argv: body.item.argv,
                cwd: body.item.cwd,
                timeout_s: body.item.timeout_s,
            },
            body.idempotency_key,
        ),
        _ => return None,
    })
}
