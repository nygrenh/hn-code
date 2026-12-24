//! Tool calls and approval cards (S3-3 §4.4, kinds 0x0200-0x02FF).
use crate::prelude::*;

use event_log::EncodedRecord;
use event_records::{
    ApprovalRequested, ApprovalResolved, ToolCallCompleted, ToolCallRequested, ToolCallStarted,
};
use id_base::ToolCallId;

use super::super::SessionModel;
use crate::view::{
    ApprovalCardState, ApprovalOutcome, ApprovalResolution, ApprovalView, Effects,
    IntegrityFailure, LiveOutput, PolicyDecision, SessionChange, ToolCallState, ToolCallView,
    ToolEffect, ToolResultView, ToolStatus, TranscriptEntry, TurnState,
};
use crate::wire::events::{actor_view, args_view, blob_view, diff_view};

/// How much of the latest child's subject its parent keeps.
const LATEST_SUBJECT_CHARS: usize = 120;

impl SessionModel {
    /// The tool row of `call`; a call the chain never requested is invalid.
    fn tool_mut(
        &mut self,
        seq: u64,
        turn_id: id_base::TurnId,
        call: ToolCallId,
    ) -> Result<&mut ToolCallView, IntegrityFailure> {
        if let Some(turn_index) = self.child_index.get(&call).copied() {
            return self
                .view
                .turns
                .get_mut(turn_index)
                .filter(|turn| turn.id == turn_id)
                .and_then(|turn| std::sync::Arc::make_mut(turn).live_children.get_mut(&call))
                .ok_or_else(|| Self::invalid(seq));
        }
        let (turn_index, entry_index) = *self
            .tool_index
            .get(&call)
            .ok_or_else(|| Self::invalid(seq))?;
        let turn = self
            .view
            .turns
            .get_mut(turn_index)
            .filter(|turn| turn.id == turn_id)
            .ok_or_else(|| Self::invalid(seq))?;
        match std::sync::Arc::make_mut(turn).entries.get_mut(entry_index) {
            Some(TranscriptEntry::Tool(view)) => Ok(view),
            Some(TranscriptEntry::Block(_) | TranscriptEntry::User(_)) | None => {
                Err(Self::invalid(seq))
            }
        }
    }

    pub(super) fn tool_requested(
        &mut self,
        record: &EncodedRecord,
        body: ToolCallRequested,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        if self.tool_ids.contains(&body.tool_call_id) {
            return Err(Self::invalid(seq));
        }
        let matches_args = match &body.args {
            event_records::ArgsContent::Inline(text) => {
                body.args_size == text.len() as u64
                    && body.args_digest
                        == event_records::re_exports::BlobDigest::of(text.as_str().as_bytes())
            }
            event_records::ArgsContent::Blob { blob, .. } => {
                body.args_size == blob.size && body.args_digest == blob.digest
            }
        };
        let delegates = body.effects.bits() == 1 << 5
            && body.origin.parent().is_none()
            && body.tool_name.as_str() == "run_script"
            && matches!(body.subject, event_records::ToolSubject::Delegated { .. });
        if !matches_args
            || (body.decision == event_records::PolicyDecision::Delegated) != delegates
            || (body.effects.bits() & (1 << 5) != 0 && !delegates)
        {
            return Err(Self::invalid(seq));
        }
        let turn_index = self.require_turn(body.turn_id, seq)?;
        let parent = body.origin.parent();
        let view = ToolCallView {
            id: body.tool_call_id,
            round: body.round,
            ordinal: body.origin.ordinal(),
            origin: body.origin,
            subject: body.subject,
            args_digest: body.args_digest,
            args_size: body.args_size,
            environment: body.environment,
            requested_seq: seq,
            child_summary: Default::default(),
            tool: body.tool_name.into_string(),
            effects: ToolEffect::from_bits(body.effects.bits()),
            args: args_view(body.args),
            decision: PolicyDecision::from_code(body.decision.code()),
            matched_rule: body.matched_rule,
            requested_at: header.occurred_at(),
            approval: None,
            state: ToolCallState::Requested,
        };
        let parent_entry = parent.and_then(|id| self.tool_index.get(&id).copied());
        let turn = self.turn_mut(body.turn_id, seq)?;
        if !matches!(turn.state, TurnState::Running { .. }) {
            return Err(Self::invalid(seq));
        }
        if parent.is_some() {
            let Some(TranscriptEntry::Tool(parent)) = parent_entry
                .filter(|(index, _)| *index == turn_index)
                .and_then(|(_, index)| turn.entries.get_mut(index))
            else {
                return Err(Self::invalid(seq));
            };
            if view.ordinal != parent.child_summary.admitted
                || view.round != parent.round
                || view.decision == PolicyDecision::Delegated
                || parent.decision != PolicyDecision::Delegated
                || !matches!(parent.state, ToolCallState::Running { .. })
            {
                return Err(Self::invalid(seq));
            }
            parent.child_summary.admitted = parent.child_summary.admitted.saturating_add(1);
            parent.child_summary.latest = Some(view.id);
            parent.child_summary.latest_tool = Some(view.tool.clone());
            parent.child_summary.latest_subject = crate::view::subject_text(&view.subject)
                .map(|text| text.chars().take(LATEST_SUBJECT_CHARS).collect());
            parent.child_summary.latest_status = None;
            let group = event_records::ChildGroup::from_name(&view.tool).index();
            if let Some(counts) = parent.child_summary.groups.get_mut(group) {
                counts.admitted += 1;
            }
            turn.live_children.insert(view.id, view);
            self.child_index.insert(body.tool_call_id, turn_index);
        } else {
            let entry_index = turn.entries.len();
            turn.entries.push(TranscriptEntry::Tool(Box::new(view)));
            self.tool_index
                .insert(body.tool_call_id, (turn_index, entry_index));
        }
        self.tool_ids.insert(body.tool_call_id);
        self.args_seq.remove(&body.tool_call_id);
        changes.push(SessionChange::ToolRequested {
            turn: body.turn_id,
            call: body.tool_call_id,
        });
        Ok(())
    }

    pub(super) fn tool_started(
        &mut self,
        record: &EncodedRecord,
        body: &ToolCallStarted,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        let call = self.tool_mut(seq, body.turn_id, body.tool_call_id)?;
        // A known refusal never runs; an unknown outcome code does not block.
        let approved = call
            .approval
            .as_ref()
            .is_none_or(|approval| match &approval.state {
                ApprovalCardState::Pending => false,
                ApprovalCardState::Resolved(resolution) => matches!(
                    resolution.outcome,
                    ApprovalOutcome::Approved | ApprovalOutcome::Unknown(_)
                ),
            });
        let deadline = if call.decision == PolicyDecision::Delegated {
            event_records::ToolDeadline::TurnBudget
        } else {
            event_records::ToolDeadline::Native
        };
        if !matches!(call.state, ToolCallState::Requested)
            || !approved
            || call.decision == PolicyDecision::NotPermitted
            || (call.decision == PolicyDecision::NeedsApproval && call.approval.is_none())
            || body.deadline_class != deadline
            || body.deadline_ms == 0
        {
            return Err(Self::invalid(seq));
        }
        call.state = ToolCallState::Running {
            attempt: body.attempt_id,
            deadline_ms: body.deadline_ms,
            deadline_class: body.deadline_class,
            started_at: header.occurred_at(),
            output: LiveOutput::default(),
        };
        let parent = call.origin.parent();
        let group = event_records::ChildGroup::from_name(&call.tool).index();
        if let Some(parent) = parent {
            let summary = &mut self.tool_mut(seq, body.turn_id, parent)?.child_summary;
            summary.started += 1;
            if let Some(counts) = summary.groups.get_mut(group) {
                counts.started += 1;
            }
        }
        self.running_tools.insert(body.tool_call_id);
        changes.push(SessionChange::ToolStarted {
            turn: body.turn_id,
            call: body.tool_call_id,
        });
        Ok(())
    }

    pub(super) fn tool_completed(
        &mut self,
        record: &EncodedRecord,
        body: ToolCallCompleted,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        let status = ToolStatus::from_code(body.status.code());
        let call = self.tool_mut(seq, body.turn_id, body.tool_call_id)?;
        if matches!(call.state, ToolCallState::Completed(_))
            || call
                .approval
                .as_ref()
                .is_some_and(|approval| approval.state == ApprovalCardState::Pending)
            || call.child_summary.admitted != call.child_summary.completed
            || body
                .child_digest
                .as_ref()
                .is_some_and(|digest| digest.total != call.child_summary.completed)
        {
            return Err(Self::invalid(seq));
        }
        // The durable result supersedes the live output (S3-2 §5.3).
        call.state = ToolCallState::Completed(Box::new(ToolResultView {
            status,
            exit_code: body.exit_code,
            summary: body.summary.into_string(),
            output: body.output.map(blob_view),
            output_preview: body.output_preview.into_string(),
            truncated: body.output_truncated,
            diff: body.diff.map(diff_view),
            duration_ms: body.duration_ms,
            partial_effects: Effects::from_code(body.partial_effects.code()),
            at: header.occurred_at(),
            child_digest: body.child_digest,
            capture: body.capture,
            store_manifest: body.store_manifest.map(blob_view),
        }));
        let parent = call.origin.parent();
        let group = event_records::ChildGroup::from_name(&call.tool).index();
        let approval = call.approval.as_ref().map(|approval| approval.id);
        if let Some(parent) = parent {
            if let Some(approval) = approval {
                self.approval_index.remove(&approval);
            }
            self.child_index.remove(&body.tool_call_id);
            self.turn_mut(body.turn_id, seq)?
                .live_children
                .remove(&body.tool_call_id);
            let summary = &mut self.tool_mut(seq, body.turn_id, parent)?.child_summary;
            summary.completed += 1;
            if summary.latest == Some(body.tool_call_id) {
                summary.latest_status = Some(status);
            }
            if let Some(count) = status
                .code()
                .checked_sub(1)
                .and_then(|code| summary.statuses.get_mut(usize::from(code)))
            {
                *count += 1;
            }
            if let Some(counts) = summary.groups.get_mut(group) {
                if let Some(count) = status
                    .code()
                    .checked_sub(1)
                    .and_then(|code| counts.statuses.get_mut(usize::from(code)))
                {
                    *count += 1;
                }
                if body.exit_code.is_some_and(|code| code != 0) {
                    counts.nonzero_exit += 1;
                }
            }
        }
        self.running_tools.remove(&body.tool_call_id);
        changes.push(SessionChange::ToolCompleted {
            turn: body.turn_id,
            call: body.tool_call_id,
            status,
        });
        Ok(())
    }

    pub(super) fn approval_requested(
        &mut self,
        record: &EncodedRecord,
        body: ApprovalRequested,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        if self.approval_ids.contains(&body.approval_id) {
            return Err(Self::invalid(seq));
        }
        let answered = self.ahead.answered(body.approval_id, seq);
        let call = self.tool_mut(seq, body.turn_id, body.tool_call_id)?;
        if call.approval.is_some()
            || !matches!(call.state, ToolCallState::Requested)
            || !matches!(
                call.decision,
                PolicyDecision::NeedsApproval | PolicyDecision::Unknown(_)
            )
            || call.args_digest != body.args_digest
            || call.args_size != body.args_size
            || call.tool != body.tool_name.as_str()
            || call.environment != body.environment
            || body
                .args
                .as_ref()
                .is_some_and(|blob| blob.digest != call.args_digest || blob.size != call.args_size)
        {
            return Err(Self::invalid(seq));
        }
        call.approval = Some(ApprovalView {
            id: body.approval_id,
            tool: body.tool_name.into_string(),
            effects: ToolEffect::from_bits(body.effects.bits()),
            args_preview: body.args_preview.into_string(),
            args: body.args.map(blob_view),
            proposed_diff: body.proposed_diff.map(diff_view),
            timeout_at: body.timeout_at,
            args_digest: body.args_digest,
            args_size: body.args_size,
            environment: body.environment,
            remember_scopes: body
                .remember_scopes
                .into_vec()
                .into_iter()
                .filter_map(|scope| {
                    use crate::view::{AllowRule, RuleMatcher};
                    if matches!(
                        scope.effect,
                        event_records::Effect::Unknown(_)
                            | event_records::Effect::Delegates
                            | event_records::Effect::ReadWorkspace
                    ) {
                        return None;
                    }
                    let pattern = scope.pattern.into_string();
                    let matcher = match scope.matcher {
                        event_records::Matcher::Any => RuleMatcher::Any,
                        event_records::Matcher::ArgvPrefix => RuleMatcher::ArgvPrefix(
                            pattern.split_whitespace().map(str::to_owned).collect(),
                        ),
                        event_records::Matcher::PathGlob => RuleMatcher::PathGlob(pattern),
                        event_records::Matcher::Unknown(_) => return None,
                    };
                    Some(AllowRule {
                        tool: call.tool.clone(),
                        effect: ToolEffect::from_code(scope.effect.code()),
                        matcher,
                        // Only process rules are bound to an environment.
                        environment: match scope.effect {
                            event_records::Effect::RunProcess => body.environment,
                            _ => None,
                        },
                    })
                })
                .collect(),
            requested_seq: seq,
            requested_at: header.occurred_at(),
            state: ApprovalCardState::Pending,
            answered_ahead: answered,
        });
        if let Some(parent) = call.origin.parent().filter(|_| !answered) {
            let summary = &mut self.tool_mut(seq, body.turn_id, parent)?.child_summary;
            summary.pending = summary.pending.saturating_add(1);
        }
        let turn_index = self.require_turn(body.turn_id, seq)?;
        if !answered {
            self.view
                .pending_approval_index
                .insert(seq, (turn_index, body.tool_call_id));
        }
        self.approval_ids.insert(body.approval_id);
        self.approval_index
            .insert(body.approval_id, body.tool_call_id);
        changes.push(SessionChange::ApprovalRequested {
            turn: body.turn_id,
            call: body.tool_call_id,
            approval: body.approval_id,
        });
        Ok(())
    }

    /// First writer wins: a second resolution of one approval is invalid.
    pub(super) fn approval_resolved(
        &mut self,
        record: &EncodedRecord,
        body: ApprovalResolved,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        if self.approval_index.get(&body.approval_id) != Some(&body.tool_call_id) {
            return Err(Self::invalid(seq));
        }
        let outcome = ApprovalOutcome::from_code(body.outcome.code());
        let call = self.tool_mut(seq, body.turn_id, body.tool_call_id)?;
        let Some(approval) = call
            .approval
            .as_mut()
            .filter(|approval| approval.state == ApprovalCardState::Pending)
        else {
            return Err(Self::invalid(seq));
        };
        let requested_seq = approval.requested_seq;
        let counted = !std::mem::take(&mut approval.answered_ahead);
        approval.state = ApprovalCardState::Resolved(ApprovalResolution {
            outcome,
            by: actor_view(header.actor()),
            reason: body.reason.map(event_records::BoundedText::into_string),
            remember_rule: body.remember_rule_id,
            at: header.occurred_at(),
        });
        if let Some(parent) = call.origin.parent().filter(|_| counted) {
            let summary = &mut self.tool_mut(seq, body.turn_id, parent)?.child_summary;
            summary.pending = summary.pending.saturating_sub(1);
        }
        self.view.pending_approval_index.remove(&requested_seq);
        self.ahead.resolved(body.approval_id);
        changes.push(SessionChange::ApprovalResolved {
            turn: body.turn_id,
            call: body.tool_call_id,
            approval: body.approval_id,
            outcome,
        });
        Ok(())
    }
}
