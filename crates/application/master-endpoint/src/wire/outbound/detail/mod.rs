//! Session detail, approvals and attention entries to wire DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::SessionIndexEntry;
use id_base::SessionId;
use master_runtime::{AttentionItem, AttentionKind, SessionReadout};
use protocol::{
    AllowRuleSpecW, AllowRuleW, ApprovalState, ApprovalSummaryW, AttentionEntryW, BlobRefW,
    DiffFileW, DiffSummaryW, FileChangeW, MAX_PATH, OpenEnum, ResolvedApprovalW, RuleMatcher,
    ToolEffect, WireDigest, WireEventHash,
};
use session::{AllowRule, ApprovalRecord, ApprovalResolution};
use work_queue::{AllowMatcher, Effect};

use super::{
    actor, context_usage, environment::environment_id, failure_class, millis, queue_actor,
    session_detail_base, truncate,
};

/// `GetSession`: the index row, the session database's head and policy, and the scratch folder.
pub(crate) fn session_detail(
    entry: &SessionIndexEntry,
    readout: &SessionReadout,
    scratch_root: Option<String>,
) -> protocol::SessionDetail {
    let mut detail = session_detail_base(entry);
    detail.head_hash = Some(WireEventHash::from_bytes(readout.head.hash().into_bytes()));
    detail.active_leaf = readout.active_leaf;
    detail.policy.allow_rules = readout
        .allow_rules
        .iter()
        .filter_map(|record| allow_rule(&record.rule))
        .collect();
    detail.policy.approval_timeout_s = readout
        .approval_timeout
        .map(|timeout| u32::try_from(timeout.as_millis() / 1_000).unwrap_or(u32::MAX));
    detail.context = readout.context.as_ref().map(context_usage);
    detail.scratch_root = scratch_root.filter(|root| root.len() <= MAX_PATH);
    detail
}

/// One live rule under its session-policy id; an unencodable one is left out.
fn allow_rule(rule: &AllowRule) -> Option<AllowRuleW> {
    let matcher = match &rule.matcher {
        AllowMatcher::Any => RuleMatcher::Any,
        AllowMatcher::ArgvPrefix(pattern) => RuleMatcher::ArgvPrefix(
            pattern
                .as_str()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        ),
        AllowMatcher::PathGlob(pattern) => RuleMatcher::PathGlob(pattern.as_str().to_owned()),
    };
    Some(AllowRuleW {
        rule_id: rule.id,
        tool: rule.tool.as_str().to_owned(),
        effect: tool_effect(rule.effect),
        matcher: matcher.to_open().ok()?,
        environment: rule.environment.map(environment_id),
    })
}

/// The wire code of a tool or rule effect.
pub(crate) const fn tool_effect(effect: Effect) -> ToolEffect {
    match effect {
        Effect::ReadWorkspace => ToolEffect::READ_WORKSPACE,
        Effect::WriteWorkspace => ToolEffect::WRITE_WORKSPACE,
        Effect::RunProcess => ToolEffect::RUN_PROCESS,
        Effect::Network => ToolEffect::NETWORK,
        Effect::External => ToolEffect::EXTERNAL,
        Effect::Delegates => ToolEffect::DELEGATES,
    }
}

/// One approval row of `ApprovalList`.
pub(crate) fn approval_summary(session_id: SessionId, record: &ApprovalRecord) -> ApprovalSummaryW {
    let effects = [
        event_records::Effect::ReadWorkspace,
        event_records::Effect::WriteWorkspace,
        event_records::Effect::RunProcess,
        event_records::Effect::Network,
        event_records::Effect::External,
    ]
    .into_iter()
    .filter(|effect| record.effects.contains(*effect))
    .map(|effect| ToolEffect::new(effect.code()))
    .collect();
    ApprovalSummaryW {
        session_id,
        approval_id: record.approval_id,
        turn_id: record.turn_id,
        tool_call_id: record.tool_call_id,
        tool: record.tool_name.as_str().to_owned(),
        effects,
        args_preview: record.args_preview.as_str().to_owned(),
        args: record.args.as_ref().map(blob_ref),
        args_digest: WireDigest::from_bytes(record.args_digest.into_bytes()),
        args_size: record.args_size,
        environment: record.environment.map(environment_id),
        remember_scopes: record
            .remember_scopes
            .iter()
            .filter_map(|scope| remember_scope(record, scope))
            .collect(),
        requested_seq: record.requested_seq.get(),
        requested_at_ms: millis(record.requested_at),
        state: match &record.resolution {
            None => ApprovalState::PENDING,
            Some(ApprovalResolution::Approved { .. }) => ApprovalState::APPROVED,
            Some(ApprovalResolution::Denied) => ApprovalState::DENIED,
            Some(ApprovalResolution::TimedOut) => ApprovalState::TIMED_OUT,
            Some(ApprovalResolution::CancelledByStop) => ApprovalState::CANCELLED_BY_STOP,
            Some(ApprovalResolution::Interrupted) => ApprovalState::INTERRUPTED,
        },
        by: record.resolved_by.map(queue_actor),
        proposed_diff: record.proposed_diff.as_ref().map(diff_summary),
    }
}

fn diff_summary(diff: &event_records::DiffSummary) -> DiffSummaryW {
    DiffSummaryW {
        blob: blob_ref(&diff.blob),
        files: diff
            .files
            .iter()
            .map(|file| DiffFileW {
                path: file.path.as_str().to_owned(),
                change: FileChangeW::new(file.change.code()),
                insertions: file.insertions,
                deletions: file.deletions,
            })
            .collect(),
        files_total: diff.files_total,
        insertions: diff.insertions,
        deletions: diff.deletions,
    }
}

/// A rule choice the master offers; one this build cannot express is left out.
fn remember_scope(
    record: &ApprovalRecord,
    scope: &event_records::ApprovalScope,
) -> Option<AllowRuleSpecW> {
    let pattern = scope.pattern.as_str();
    let matcher = match scope.matcher {
        event_records::Matcher::Any => RuleMatcher::Any,
        event_records::Matcher::ArgvPrefix => {
            RuleMatcher::ArgvPrefix(pattern.split_whitespace().map(str::to_owned).collect())
        }
        event_records::Matcher::PathGlob => RuleMatcher::PathGlob(pattern.to_owned()),
        event_records::Matcher::Unknown(_) => return None,
    };
    Some(AllowRuleSpecW {
        tool: record.tool_name.as_str().to_owned(),
        effect: ToolEffect::new(scope.effect.code()),
        matcher: matcher.to_open().ok()?,
        // Only process rules are bound to an environment.
        environment: match scope.effect {
            event_records::Effect::RunProcess => record.environment.map(environment_id),
            _ => None,
        },
    })
}

/// The wire form of a stored blob reference.
pub(super) fn blob_ref(blob: &event_records::BlobRef) -> BlobRefW {
    BlobRefW {
        digest: WireDigest::from_bytes(blob.digest.into_bytes()),
        size: blob.size,
        media_type: blob.media_type.as_str().to_owned(),
    }
}

/// One attention entry; `None` when its state cannot be encoded.
pub(crate) fn attention_entry(item: &AttentionItem) -> Option<AttentionEntryW> {
    let state = match &item.kind {
        AttentionKind::None => protocol::AttentionState::None,
        AttentionKind::AwaitingApproval {
            approval_id,
            count,
            tool,
            args_preview,
        } => protocol::AttentionState::AwaitingApproval {
            approval_id: *approval_id,
            count: *count,
            tool: tool.clone(),
            args_preview: truncate(args_preview, 512),
        },
        AttentionKind::PlanReady {
            plan_id,
            turn_id,
            title,
        } => protocol::AttentionState::PlanReady {
            plan_id: *plan_id,
            turn_id: *turn_id,
            title: title.clone(),
        },
        AttentionKind::AwaitingChoice {
            choice_id,
            old_model,
            new_model,
        } => protocol::AttentionState::AwaitingChoice {
            choice_id: *choice_id,
            old_model: old_model.clone(),
            new_model: new_model.clone(),
        },
        AttentionKind::TurnFinished { turn_id } => {
            protocol::AttentionState::TurnFinished { turn_id: *turn_id }
        }
        AttentionKind::TurnFailed { turn_id, class } => protocol::AttentionState::TurnFailed {
            turn_id: *turn_id,
            class: failure_class(*class),
        },
        AttentionKind::Interrupted { item_id, effects } => protocol::AttentionState::Interrupted {
            item_id: *item_id,
            effects: match effects {
                work_queue::Effects::None => protocol::Effects::NONE,
                work_queue::Effects::Possible => protocol::Effects::POSSIBLE,
            },
        },
    };
    Some(AttentionEntryW {
        seq: item.seq.to_u64(),
        session_id: item.session_id,
        project_id: item.project_id,
        at_ms: millis(item.at),
        state: state.to_open().ok()?,
        resolved: item.resolved.map(|resolved| ResolvedApprovalW {
            approval_id: resolved.approval_id,
            outcome: match resolved.outcome {
                catalog::ApprovalOutcome::Approved => ApprovalState::APPROVED,
                catalog::ApprovalOutcome::Denied => ApprovalState::DENIED,
                catalog::ApprovalOutcome::TimedOut => ApprovalState::TIMED_OUT,
                catalog::ApprovalOutcome::CancelledByStop => ApprovalState::CANCELLED_BY_STOP,
                catalog::ApprovalOutcome::Interrupted => ApprovalState::INTERRUPTED,
            },
            by: Some(actor(resolved.by)),
        }),
    })
}
