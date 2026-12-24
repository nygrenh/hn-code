//! Tool and approval kinds.
use crate::prelude::*;

use std::fmt;

use event_records::{
    self as records, ArgsContent, BlobRef, BoundedText, DiffSummary, EffectSet, ToolStatus,
};
use event_records::{
    ApprovalScope, BoundedVec, ToolCapture, ToolDeadline, ToolResult, ToolSubject,
};
use id_base::{ApprovalId, AttemptId, RuleId, ToolCallId, TurnId};
use integrity_base::{BlobDigest, EnvironmentIdentity};
use time_base::Timestamp;

use work_queue::Effects;

use crate::{
    ToolDecision,
    convert::{effects_from_record, effects_to_record},
    event::empty_ext,
};

/// The model proposed a tool call.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolCallRequested {
    /// The turn.
    pub turn_id: TurnId,
    /// The call.
    pub tool_call_id: ToolCallId,
    /// The round.
    pub round: u32,
    /// Model or script origin.
    pub origin: event_records::ToolOrigin,
    /// The tool.
    pub tool_name: BoundedText<64>,
    /// The tool's declared effects.
    pub effects: EffectSet,
    /// The arguments.
    pub args: ArgsContent,
    pub subject: ToolSubject,
    pub args_digest: BlobDigest,
    pub args_size: u64,
    pub environment: Option<EnvironmentIdentity>,
    /// The policy decision.
    pub decision: ToolDecision,
}

debug_fields!(ToolCallRequested: turn_id, tool_call_id, round, origin, tool_name, effects, decision);

impl TryFrom<records::ToolCallRequested> for ToolCallRequested {
    type Error = Error;

    fn try_from(body: records::ToolCallRequested) -> Result<Self, Error> {
        let decision = ToolDecision::from_parts(body.decision, body.matched_rule)?;
        Ok(Self {
            turn_id: body.turn_id,
            tool_call_id: body.tool_call_id,
            round: body.round,
            origin: body.origin,
            tool_name: body.tool_name,
            effects: body.effects,
            args: body.args,
            subject: body.subject,
            args_digest: body.args_digest,
            args_size: body.args_size,
            environment: body.environment,
            decision,
        })
    }
}

impl TryFrom<ToolCallRequested> for records::ToolCallRequested {
    type Error = Error;

    fn try_from(event: ToolCallRequested) -> Result<Self, Error> {
        Ok(Self {
            turn_id: event.turn_id,
            tool_call_id: event.tool_call_id,
            round: event.round,
            origin: event.origin,
            tool_name: event.tool_name,
            effects: event.effects,
            args: event.args,
            subject: event.subject,
            args_digest: event.args_digest,
            args_size: event.args_size,
            environment: event.environment,
            decision: event.decision.code(),
            matched_rule: event.decision.matched_rule(),
            ext: empty_ext(),
        })
    }
}

mirror_event!(
    /// A tool call is about to run: the pre-effect record.
    ToolCallStarted {
        /// The turn.
        turn_id: TurnId,
        /// The call.
        tool_call_id: ToolCallId,
        /// Its attempt row, inserted in the same commit.
        attempt_id: AttemptId,
        /// The tool's deadline.
        deadline_ms: u64,
        deadline_class: ToolDeadline,
        /// The command environment of its request.
        environment: Option<EnvironmentIdentity>,
    }
);
debug_fields!(ToolCallStarted: turn_id, tool_call_id, attempt_id, deadline_ms);

/// A tool call ended.
#[derive(Clone, Eq, PartialEq)]
pub struct ToolCallCompleted {
    /// The turn.
    pub turn_id: TurnId,
    /// The call.
    pub tool_call_id: ToolCallId,
    /// The status.
    pub status: ToolStatus,
    /// The exit code.
    pub exit_code: Option<i32>,
    /// The summary given to the model.
    pub summary: BoundedText<4096>,
    /// The output blob.
    pub output: Option<BlobRef>,
    /// The output preview.
    pub output_preview: BoundedText<4096>,
    /// Whether the output was truncated.
    pub output_truncated: bool,
    /// The diff.
    pub diff: Option<DiffSummary>,
    /// The duration.
    pub duration_ms: Option<u64>,
    /// `Possible` when an effectful call ended early, so some effects may have landed.
    pub partial_effects: Effects,
    pub child_digest: Option<event_records::ChildDigest>,
    pub capture: Option<ToolCapture>,
    /// What the tool returned to its script, apart from its text.
    pub result: Option<ToolResult>,
    pub store_manifest: Option<BlobRef>,
    /// What the call did to the files its branch has seen.
    pub seen_files: event_records::SeenFilesUpdate,
    /// The command environment of its request.
    pub environment: Option<EnvironmentIdentity>,
}
debug_fields!(ToolCallCompleted: turn_id, tool_call_id, status, exit_code, duration_ms, partial_effects);

impl TryFrom<records::ToolCallCompleted> for ToolCallCompleted {
    type Error = Error;

    fn try_from(body: records::ToolCallCompleted) -> Result<Self, Error> {
        Ok(Self {
            turn_id: body.turn_id,
            tool_call_id: body.tool_call_id,
            status: body.status,
            exit_code: body.exit_code,
            summary: body.summary,
            output: body.output,
            output_preview: body.output_preview,
            output_truncated: body.output_truncated,
            diff: body.diff,
            duration_ms: body.duration_ms,
            partial_effects: effects_from_record(body.partial_effects)?,
            child_digest: body.child_digest,
            capture: body.capture,
            result: body.result,
            store_manifest: body.store_manifest,
            seen_files: body.seen_files,
            environment: body.environment,
        })
    }
}

impl TryFrom<ToolCallCompleted> for records::ToolCallCompleted {
    type Error = Error;

    fn try_from(event: ToolCallCompleted) -> Result<Self, Error> {
        Ok(Self {
            turn_id: event.turn_id,
            tool_call_id: event.tool_call_id,
            status: event.status,
            exit_code: event.exit_code,
            summary: event.summary,
            output: event.output,
            output_preview: event.output_preview,
            output_truncated: event.output_truncated,
            diff: event.diff,
            duration_ms: event.duration_ms,
            partial_effects: effects_to_record(event.partial_effects),
            child_digest: event.child_digest,
            capture: event.capture,
            result: event.result,
            store_manifest: event.store_manifest,
            seen_files: event.seen_files,
            environment: event.environment,
            ext: records::ExtList::empty(),
        })
    }
}

mirror_event!(
    /// A tool call awaits approval.
    ApprovalRequested {
        /// The approval.
        approval_id: ApprovalId,
        /// The turn.
        turn_id: TurnId,
        /// The call.
        tool_call_id: ToolCallId,
        /// The tool.
        tool_name: BoundedText<64>,
        /// The effects.
        effects: EffectSet,
        /// A preview of the arguments.
        args_preview: BoundedText<2048>,
        /// The full arguments.
        args: Option<BlobRef>,
        args_digest: BlobDigest,
        args_size: u64,
        environment: Option<EnvironmentIdentity>,
        remember_scopes: BoundedVec<ApprovalScope, 3>,
        /// When the optional per-session timeout ends the wait.
        timeout_at: Option<Timestamp>,
        /// What the call would change, when that is known and not too large.
        proposed_diff: Option<DiffSummary>,
    }
);
debug_fields!(ApprovalRequested: approval_id, turn_id, tool_call_id, tool_name, effects, timeout_at);

/// How an approval was resolved.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum ApprovalResolution {
    /// Approved.
    Approved {
        /// The rule remembered with it.
        remember_rule_id: Option<RuleId>,
    },
    /// Denied.
    Denied,
    /// The per-session timeout expired.
    TimedOut,
    /// A Stop ended the wait.
    CancelledByStop,
    /// A crash or shutdown ended the wait.
    Interrupted,
}

impl ApprovalResolution {
    /// Returns the stored outcome code.
    pub const fn outcome(self) -> records::ApprovalOutcome {
        match self {
            Self::Approved { .. } => records::ApprovalOutcome::Approved,
            Self::Denied => records::ApprovalOutcome::Denied,
            Self::TimedOut => records::ApprovalOutcome::TimedOut,
            Self::CancelledByStop => records::ApprovalOutcome::CancelledByStop,
            Self::Interrupted => records::ApprovalOutcome::Interrupted,
        }
    }
}

impl fmt::Debug for ApprovalResolution {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.outcome(), formatter)
    }
}

/// An approval was resolved. First writer wins.
#[derive(Clone, Eq, PartialEq)]
pub struct ApprovalResolved {
    /// The approval.
    pub approval_id: ApprovalId,
    /// The turn.
    pub turn_id: TurnId,
    /// The call.
    pub tool_call_id: ToolCallId,
    /// How it resolved.
    pub resolution: ApprovalResolution,
    /// The responder's reason for a denial.
    pub reason: Option<BoundedText<512>>,
}

debug_fields!(ApprovalResolved: approval_id, turn_id, tool_call_id, resolution);

impl TryFrom<records::ApprovalResolved> for ApprovalResolved {
    type Error = Error;

    fn try_from(body: records::ApprovalResolved) -> Result<Self, Error> {
        use records::ApprovalOutcome as Outcome;
        let invalid = |field, message| session_err!(InvalidEvent { field }, message);
        if body.remember_rule_id.is_some() && body.outcome != Outcome::Approved {
            return Err(invalid("remember_rule_id", "only an approval remembers"));
        }
        if body.reason.is_some() && body.outcome != Outcome::Denied {
            return Err(invalid("reason", "only a denial has a reason"));
        }
        let resolution = match body.outcome {
            Outcome::Approved => ApprovalResolution::Approved {
                remember_rule_id: body.remember_rule_id,
            },
            Outcome::Denied => ApprovalResolution::Denied,
            Outcome::TimedOut => ApprovalResolution::TimedOut,
            Outcome::CancelledByStop => ApprovalResolution::CancelledByStop,
            Outcome::Interrupted => ApprovalResolution::Interrupted,
            Outcome::Unknown(_) => return Err(invalid("outcome", "unknown approval outcome")),
        };
        Ok(Self {
            approval_id: body.approval_id,
            turn_id: body.turn_id,
            tool_call_id: body.tool_call_id,
            resolution,
            reason: body.reason,
        })
    }
}

impl TryFrom<ApprovalResolved> for records::ApprovalResolved {
    type Error = Error;

    fn try_from(event: ApprovalResolved) -> Result<Self, Error> {
        let remember_rule_id = match event.resolution {
            ApprovalResolution::Approved { remember_rule_id } => remember_rule_id,
            _ => None,
        };
        Ok(Self {
            approval_id: event.approval_id,
            turn_id: event.turn_id,
            tool_call_id: event.tool_call_id,
            outcome: event.resolution.outcome(),
            reason: event.reason,
            remember_rule_id,
            ext: empty_ext(),
        })
    }
}
