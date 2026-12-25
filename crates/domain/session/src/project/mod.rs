//! The pure projector (S3-3 §5.1).
use crate::prelude::*;

use event_log::ChainHead;
use event_records::{Criticality, EncodedRecord, EventRecord, EventSeq, KindClass, Usage};
use id_base::{BlockId, RuleId, SummaryChoiceId, SummaryId, TurnId};
use time_base::Timestamp;
use work_queue::{Actor, ApprovalTimeout, Effects, FailureClass, Mode, Title};

use crate::{
    AllowRuleRecord, ApprovalRecord, ApprovalResolved, BlockRecord, BlockState, ChoiceResolution,
    ContextRootRecord, ContextStart, MessageRecord, ModelCallCompleted, ModelCallRecord,
    PlanDecisionRecord, PlanRecord, SessionCreated, SessionKey, SessionState, SummaryChoiceRecord,
    SummaryEnd, SummaryRecord, TitleSource, ToolCallCompleted, ToolCallRecord, TurnEnd,
    TurnFinished, TurnRecord, TurnState, WorkspaceActionFinished, WorkspaceActionRecord,
    convert::actor_from_record, failure::violated, state::turn_end_state,
};

mod changes;
mod validate;

/// One row-level effect of an event on the projection tables.
///
/// Apply them in order: each names its table and the values to write.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectionChange {
    /// Inserts `session_state`. Queue-derived fields come from the commit's summary.
    SessionInitialized(Box<SessionCreated>),
    /// Sets `session_state.title` and `title_source`.
    TitleChanged {
        /// The title.
        title: Title,
        /// Who set it.
        source: TitleSource,
    },
    /// Sets the policy scalars in `session_state`.
    PolicyChanged {
        /// The mode.
        mode: Mode,
        /// The default profile.
        default_profile_id: Option<id_base::ProfileId>,
        /// The approval timeout.
        approval_timeout: Option<ApprovalTimeout>,
        /// The new `policy_revision`.
        policy_revision: u64,
    },
    /// Inserts `allow_rules`.
    RuleAdded(Box<AllowRuleRecord>),
    /// Sets `allow_rules.removed_seq`.
    RuleRemoved {
        /// The rule.
        rule_id: RuleId,
        /// The event.
        removed_seq: EventSeq,
    },
    /// Sets `session_state.active_leaf_turn_id`.
    ActiveLeafChanged {
        /// The leaf.
        leaf: TurnId,
    },
    /// Inserts `turns`.
    TurnInserted(Box<TurnRecord>),
    /// Sets `turns.rounds` and the `usage_*` columns to these totals.
    TurnUsage {
        /// The turn.
        turn_id: TurnId,
        /// Completed rounds.
        rounds: u32,
        /// Whether one of them got its request through; follows from `model_calls`.
        answered: bool,
        /// Accumulated usage.
        usage: Usage,
    },
    /// Sets the entry and exit start of `turns`.
    TurnStartsChanged {
        /// The turn.
        turn_id: TurnId,
        /// What regenerating it starts from.
        entry: ContextStart,
        /// What its next request or a follow-up starts from.
        exit: ContextStart,
    },
    /// Inserts `context_summaries` as running.
    SummaryInserted(Box<SummaryRecord>),
    /// Ends the running `context_summaries` row.
    SummaryEnded {
        /// The run.
        summary_id: SummaryId,
        /// How it ended.
        end: Box<SummaryEnd>,
        /// The event.
        ended_seq: EventSeq,
    },
    /// Inserts `summary_choices` as pending.
    SummaryChoiceInserted(Box<SummaryChoiceRecord>),
    /// Ends the pending `summary_choices` row.
    SummaryChoiceEnded {
        /// The question.
        choice_id: SummaryChoiceId,
        /// How it ended.
        resolution: ChoiceResolution,
    },
    /// Inserts `context_roots` and `context_root_messages`.
    ContextRootInserted(Box<ContextRootRecord>),
    /// Inserts `plans`.
    PlanInserted(Box<PlanRecord>),
    /// Inserts `plan_decisions`.
    PlanDecisionInserted(PlanDecisionRecord),
    /// Finishes `turns`.
    TurnEnded(Box<TurnEnded>),
    /// Inserts `messages` and `message_attachments`.
    MessageInserted(Box<MessageRecord>),
    /// Inserts `blocks`.
    BlockInserted(Box<BlockRecord>),
    /// Completes or aborts `blocks`.
    BlockEnded {
        /// The block.
        block_id: BlockId,
        /// `completed` or `aborted`.
        state: BlockState,
        /// Whether a Stop cut it short.
        partial: bool,
        /// The content when completed.
        content: Option<event_records::Content>,
        /// The event.
        ended_seq: EventSeq,
    },
    /// Inserts `model_calls`.
    ModelCallInserted(Box<ModelCallRecord>),
    /// Completes `model_calls`.
    ModelCallEnded {
        /// The event's values.
        event: Box<ModelCallCompleted>,
        /// The event.
        completed_seq: EventSeq,
    },
    /// Closes round admission.
    ModelAdmissionClosed {
        event: Box<crate::RoundAdmissionClosed>,
        closed_seq: EventSeq,
    },
    /// Inserts `tool_calls`.
    ToolCallInserted(Box<ToolCallRecord>),
    /// Sets `tool_calls.state` to `awaiting_approval`.
    ToolCallAwaitingApproval {
        /// The call.
        tool_call_id: id_base::ToolCallId,
    },
    /// Sets `tool_calls.state` back to `requested` once its approval ended.
    ToolCallAnswered {
        /// The call.
        tool_call_id: id_base::ToolCallId,
    },
    /// Sets `tool_calls.state` to `running`.
    ToolCallRunning {
        /// The call.
        tool_call_id: id_base::ToolCallId,
        /// The attempt.
        attempt_id: id_base::AttemptId,
        deadline_class: event_records::ToolDeadline,
        deadline_ms: u64,
        /// The event.
        started_seq: EventSeq,
    },
    /// Completes `tool_calls`.
    ToolCallEnded {
        /// The event's values.
        event: Box<ToolCallCompleted>,
        /// The event.
        completed_seq: EventSeq,
    },
    /// Updates the durable folded tool progress.
    ToolProgressChanged {
        turn_id: TurnId,
        progress: Box<crate::RunningToolProgress>,
    },
    /// Inserts `approvals` as pending.
    ApprovalInserted(Box<ApprovalRecord>),
    /// Resolves `approvals`.
    ApprovalEnded {
        /// The event's values.
        event: Box<ApprovalResolved>,
        /// The event.
        resolved_seq: EventSeq,
        /// When.
        resolved_at: Timestamp,
        /// Who.
        resolved_by: Actor,
    },
    /// Inserts `workspace_actions`.
    WorkspaceActionInserted(Box<WorkspaceActionRecord>),
    /// Finishes `workspace_actions`.
    WorkspaceActionEnded {
        /// The event's values.
        event: Box<WorkspaceActionFinished>,
        /// The event.
        finished_seq: EventSeq,
    },
}

/// The final values of a finished `turns` row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TurnEnded {
    /// The event's values.
    pub event: TurnFinished,
    /// The event.
    pub finished_seq: EventSeq,
    /// When.
    pub finished_at: Timestamp,
}

impl TurnEnded {
    pub(crate) fn write_to(&self, turn: &mut TurnRecord) {
        turn.state = turn_end_state(&self.event.end);
        turn.failure_class = self.failure_class();
        turn.ending_effects = self.ending_effects();
        turn.rounds = self.event.rounds;
        turn.usage = self.event.usage;
        turn.active_ms = Some(self.event.active_ms);
        turn.finished_seq = Some(self.finished_seq);
        turn.finished_at = Some(self.finished_at);
    }

    /// Returns `turns.failure_class`.
    pub fn failure_class(&self) -> Option<FailureClass> {
        match &self.event.end {
            TurnEnd::Failed { class, .. } => Some(*class),
            _ => None,
        }
    }

    /// Returns `turns.ending_effects`.
    pub fn ending_effects(&self) -> Option<Effects> {
        self.event.end.ending_effects()
    }

    /// Returns `turns.state`.
    pub fn state(&self) -> TurnState {
        turn_end_state(&self.event.end)
    }
}

/// What one event, or one commit's events merged, change in the projections.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProjectionDelta {
    head: Option<EventSeq>,
    changes: Vec<ProjectionChange>,
}

impl ProjectionDelta {
    /// Returns the last event covered.
    pub const fn head(&self) -> Option<EventSeq> {
        self.head
    }

    /// Returns the row changes in application order.
    pub fn changes(&self) -> &[ProjectionChange] {
        &self.changes
    }

    /// Returns `true` when no event is covered.
    pub const fn is_empty(&self) -> bool {
        self.head.is_none()
    }

    /// Appends a later delta.
    pub fn merge(&mut self, later: Self) {
        self.head = later.head.or(self.head);
        self.changes.extend(later.changes);
    }
}

/// Validates one record against `state` and returns its effect.
///
/// Drives the commit path, rebuild from `events`, and the check of a stored chain on
/// open. A non-critical unknown kind advances the head and changes nothing else.
///
/// # Errors
///
/// [`ErrorKind::Validation`] for a broken §4.4 row, [`ErrorKind::Conflict`] for a
/// second approval response, [`ErrorKind::InvalidEvent`] or [`ErrorKind::Record`] for
/// a body that does not convert, and [`ErrorKind::UnknownCriticalKind`] for a critical
/// kind this build does not know. `state` is unchanged. A store reading its own chain
/// reports any of these as `Corrupt`.
pub fn project(state: &SessionState, record: &EventRecord) -> Result<ProjectionDelta, Error> {
    if record.session_id() != state.key().session_id {
        return Err(violated(ValidationRule::ForeignSession));
    }
    let expected = match state.head_seq() {
        None => EventSeq::FIRST,
        Some(head) => head.next().map_err(crate::convert::record_error)?,
    };
    if record.seq() != expected {
        return Err(violated(ValidationRule::SequenceGap));
    }
    let body = match record.kind_class() {
        KindClass::Unknown {
            criticality: Criticality::Critical,
        } => {
            let kind = record.kind().code();
            return Err(session_err!(
                UnknownCriticalKind { kind },
                format!("unknown critical event kind {kind}")
            ));
        }
        KindClass::Unknown {
            criticality: Criticality::NonCritical,
        } => {
            return Ok(ProjectionDelta {
                head: Some(record.seq()),
                changes: Vec::new(),
            });
        }
        KindClass::Known(_) => record.decode_body().map_err(crate::convert::record_error)?,
    };
    let event = SessionEvent::try_from(body)?;
    validate::validate(state, &event)?;
    let context = changes::Context {
        seq: record.seq(),
        at: record.occurred_at(),
        actor: actor_from_record(record.actor()),
    };
    let progress = state.running().and_then(|running| {
        running
            .progress_after(&event)
            .map(|progress| ProjectionChange::ToolProgressChanged {
                turn_id: running.turn_id(),
                progress: Box::new(progress),
            })
    });
    let mut changes = changes::changes(state, event, context);
    changes.extend(progress);
    Ok(ProjectionDelta {
        head: Some(record.seq()),
        changes,
    })
}

/// Folds a whole chain into a state and its head.
///
/// The caller verifies the hash chain first (`hn-code-event-log`). A store rebuilding its
/// projection tables instead drives [`project`] and writes each delta, so that one code
/// path writes them.
///
/// # Errors
///
/// Every [`project`] error, and [`ErrorKind::Validation`] when the chain ends with a
/// required follow-up missing.
pub fn rebuild<'a>(
    key: SessionKey,
    records: impl IntoIterator<Item = &'a EncodedRecord>,
) -> Result<(SessionState, Option<ChainHead>), Error> {
    let mut state = SessionState::empty(key)?;
    let mut head = None;
    for encoded in records {
        let record = encoded.record();
        state.apply(&project(&state, record)?);
        head = Some(ChainHead::from_trusted(
            key.session_id,
            record.seq(),
            encoded.hash(),
        ));
    }
    state.ensure_settled()?;
    Ok((state, head))
}
