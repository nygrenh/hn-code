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

impl SessionModel {
    /// The tool row of `call`; a call the chain never requested is invalid.
    fn tool_mut(
        &mut self,
        seq: u64,
        call: ToolCallId,
    ) -> Result<&mut ToolCallView, IntegrityFailure> {
        let (turn_index, entry_index) = *self
            .tool_index
            .get(&call)
            .ok_or_else(|| Self::invalid(seq))?;
        let turn = self
            .view
            .turns
            .get_mut(turn_index)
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
        if self.tool_index.contains_key(&body.tool_call_id) {
            return Err(Self::invalid(seq));
        }
        let turn_index = self.require_turn(body.turn_id, seq)?;
        let turn = self.turn_mut(body.turn_id, seq)?;
        if !matches!(turn.state, TurnState::Running { .. }) {
            return Err(Self::invalid(seq));
        }
        let entry_index = turn.entries.len();
        turn.entries
            .push(TranscriptEntry::Tool(Box::new(ToolCallView {
                id: body.tool_call_id,
                round: body.round,
                ordinal: body.ordinal,
                tool: body.tool_name.into_string(),
                effects: ToolEffect::from_bits(body.effects.bits()),
                args: args_view(body.args),
                decision: PolicyDecision::from_code(body.decision.code()),
                matched_rule: body.matched_rule,
                requested_at: header.occurred_at(),
                approval: None,
                state: ToolCallState::Requested,
            })));
        self.tool_index
            .insert(body.tool_call_id, (turn_index, entry_index));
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
        let call = self.tool_mut(seq, body.tool_call_id)?;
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
        if !matches!(call.state, ToolCallState::Requested) || !approved {
            return Err(Self::invalid(seq));
        }
        call.state = ToolCallState::Running {
            attempt: body.attempt_id,
            deadline_ms: body.deadline_ms,
            started_at: header.occurred_at(),
            output: LiveOutput::default(),
        };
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
        let call = self.tool_mut(seq, body.tool_call_id)?;
        if matches!(call.state, ToolCallState::Completed(_)) {
            return Err(Self::invalid(seq));
        }
        // The durable result supersedes the live output (S3-2 §5.3).
        call.state = ToolCallState::Completed(ToolResultView {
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
        });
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
        if self.approval_index.contains_key(&body.approval_id) {
            return Err(Self::invalid(seq));
        }
        let call = self.tool_mut(seq, body.tool_call_id)?;
        if call.approval.is_some() || !matches!(call.state, ToolCallState::Requested) {
            return Err(Self::invalid(seq));
        }
        call.approval = Some(ApprovalView {
            id: body.approval_id,
            tool: body.tool_name.into_string(),
            effects: ToolEffect::from_bits(body.effects.bits()),
            args_preview: body.args_preview.into_string(),
            args: body.args.map(blob_view),
            timeout_at: body.timeout_at,
            requested_at: header.occurred_at(),
            state: ApprovalCardState::Pending,
        });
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
        let call = self.tool_mut(seq, body.tool_call_id)?;
        let Some(approval) = call
            .approval
            .as_mut()
            .filter(|approval| approval.is_pending())
        else {
            return Err(Self::invalid(seq));
        };
        approval.state = ApprovalCardState::Resolved(ApprovalResolution {
            outcome,
            by: actor_view(header.actor()),
            reason: body.reason.map(event_records::BoundedText::into_string),
            remember_rule: body.remember_rule_id,
            at: header.occurred_at(),
        });
        changes.push(SessionChange::ApprovalResolved {
            turn: body.turn_id,
            call: body.tool_call_id,
            approval: body.approval_id,
            outcome,
        });
        Ok(())
    }
}
