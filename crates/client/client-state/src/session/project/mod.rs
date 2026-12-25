//! Projects one verified record into the view (S3-3 §5.1).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use event_log::EncodedRecord;
use event_records::{
    BlockAborted, BlockCompleted, BlockStarted, EventBody, ModelCallCompleted, SteerDelivered,
    TurnFinished, TurnStarted, UserMessage,
};
use id_base::TurnId;

use super::SessionModel;
use crate::view::{
    BlockAbortReason, BlockKind, BlockState, BlockView, Effects, FailureClass, IntegrityFailure,
    IntegrityFault, InterruptReason, MessageOrigin, Mode, OpenBlock, RoundView, SessionChange,
    StreamState, TitleSource, TranscriptEntry, TurnFinish, TurnOrigin, TurnOutcome, TurnState,
    TurnView, UserMessageView,
};
use crate::wire::events::{actor_view, attachment_view, content_view, diff_view, usage_view};

mod tools;
mod workspace;

impl SessionModel {
    pub(super) fn project(
        &mut self,
        record: &EncodedRecord,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        let body = header.decode_body().map_err(|_error| IntegrityFailure {
            seq,
            fault: IntegrityFault::InvalidBody,
        })?;
        match body {
            EventBody::SessionCreated(body) => {
                if body.master_id != self.master {
                    return Err(IntegrityFailure {
                        seq,
                        fault: IntegrityFault::MasterMismatch,
                    });
                }
                self.view.project = Some(body.project_id);
                self.view.mode = Mode::from_code(body.mode.code());
                self.view.default_profile = body.default_profile_id;
                changes.push(SessionChange::Metadata);
            }
            EventBody::TitleSet(body) => {
                self.view.title = body.title.into_string();
                self.view.title_source = TitleSource::from_code(body.source.code());
                changes.push(SessionChange::Metadata);
            }
            EventBody::PolicySet(body) => {
                self.view.mode = Mode::from_code(body.mode.code());
                self.view.default_profile = body.default_profile_id;
                changes.push(SessionChange::Metadata);
            }
            EventBody::ActiveBranchSet(body) => {
                self.require_turn(body.leaf_turn_id, seq)?;
                self.set_active_leaf(Some(body.leaf_turn_id));
                changes.push(SessionChange::ActiveBranch(Some(body.leaf_turn_id)));
            }
            EventBody::TurnStarted(body) => self.turn_started(record, *body, changes)?,
            EventBody::UserMessage(body) => self.user_message(record, *body, changes)?,
            EventBody::SteerDelivered(body) => self.steer_delivered(record, *body, changes)?,
            EventBody::TurnFinished(body) => self.turn_finished(record, *body, changes)?,
            EventBody::ModelCallCompleted(body) => self.model_call_completed(seq, &body)?,
            EventBody::RoundAdmissionClosed(body) => {
                let turn = self.turn_mut(body.turn_id, seq)?;
                let round = turn
                    .rounds
                    .last_mut()
                    .filter(|round| round.round == body.round)
                    .ok_or_else(|| Self::invalid(seq))?;
                if round.admission.is_some() || body.admission.admitted > round.intent_count {
                    return Err(Self::invalid(seq));
                }
                round.admission = Some(body.admission);
            }
            EventBody::BlockStarted(body) => self.block_started(seq, &body, changes)?,
            EventBody::BlockCompleted(body) => self.block_completed(seq, *body, changes)?,
            EventBody::BlockAborted(body) => self.block_aborted(seq, &body, changes)?,
            EventBody::ToolCallRequested(body) => self.tool_requested(record, *body, changes)?,
            EventBody::ToolCallStarted(body) => self.tool_started(record, &body, changes)?,
            EventBody::ToolCallCompleted(body) => self.tool_completed(record, *body, changes)?,
            EventBody::ApprovalRequested(body) => {
                self.approval_requested(record, *body, changes)?;
            }
            EventBody::ApprovalResolved(body) => self.approval_resolved(record, *body, changes)?,
            EventBody::WorkspaceActionStarted(body) => {
                self.workspace_action_started(record, *body, changes)?;
            }
            EventBody::WorkspaceActionFinished(body) => {
                self.workspace_action_finished(record, *body, changes)?;
            }
            EventBody::PlanProposed(body) => self.plan_proposed(record, *body, changes)?,
            EventBody::PlanDecided(body) => self.plan_decided(record, &body, changes)?,
            EventBody::ContextSummaryStarted(body) => {
                self.summary_started(record, *body, changes)?;
            }
            EventBody::ContextSummaryFailed(body) => self.summary_failed(record, *body, changes)?,
            EventBody::ContextRootCreated(body) => {
                self.context_root_created(record, *body, changes)?;
            }
            EventBody::ContextRootSelected(body) => {
                self.context_root_selected(seq, &body, changes)?;
            }
            EventBody::SummaryChoiceAsked(body) => self.choice_asked(record, *body, changes)?,
            EventBody::SummaryChoiceResolved(body) => {
                self.choice_resolved(record, &body, changes)?;
            }
            // Allow-rule, model-call start, stop and recovery records are audit only.
            _ => {}
        }
        Ok(())
    }

    pub(super) fn invalid(seq: u64) -> IntegrityFailure {
        IntegrityFailure {
            seq,
            fault: IntegrityFault::InvalidProjection,
        }
    }

    pub(super) fn require_turn(&self, turn: TurnId, seq: u64) -> Result<usize, IntegrityFailure> {
        self.turn_index
            .get(&turn)
            .copied()
            .ok_or_else(|| Self::invalid(seq))
    }

    pub(super) fn turn_mut(
        &mut self,
        turn: TurnId,
        seq: u64,
    ) -> Result<&mut TurnView, IntegrityFailure> {
        let index = self.require_turn(turn, seq)?;
        self.view
            .turns
            .get_mut(index)
            .map(Arc::make_mut)
            .ok_or_else(|| Self::invalid(seq))
    }

    /// Sets the leaf and derives the path. Parents always precede children, so
    /// the walk ends within `turns.len()` steps.
    fn set_active_leaf(&mut self, leaf: Option<TurnId>) {
        self.view.active_leaf = leaf;
        let mut path = Vec::new();
        let mut current = leaf;
        while let Some(id) = current {
            path.push(id);
            current = self
                .turn_index
                .get(&id)
                .and_then(|index| self.view.turns.get(*index))
                .and_then(|turn| turn.parent);
        }
        path.reverse();
        self.view.active_path = path;
    }

    fn turn_started(
        &mut self,
        record: &EncodedRecord,
        body: TurnStarted,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        let known = |turn: Option<TurnId>| turn.is_none_or(|id| self.turn_index.contains_key(&id));
        if self.turn_index.contains_key(&body.turn_id)
            || !known(body.parent_turn_id)
            || !known(body.supersedes_turn_id)
        {
            return Err(Self::invalid(seq));
        }
        let extends_leaf = body.parent_turn_id == self.view.active_leaf;
        self.turn_index.insert(body.turn_id, self.view.turns.len());
        self.view.turns.push(Arc::new(TurnView {
            id: body.turn_id,
            item_id: body.item_id,
            parent: body.parent_turn_id,
            supersedes: body.supersedes_turn_id,
            origin: TurnOrigin::from_code(body.origin.code()),
            profile: body.profile_id,
            provider_kind: body.provider_kind.into_string(),
            model: body.model.into_string(),
            mode: Mode::from_code(body.mode.code()),
            plan: body.plan_id,
            context_root: body.context_root_id,
            began_with: body.context_root_id,
            submitted_by: actor_view(header.actor()),
            started_at: header.occurred_at(),
            state: TurnState::Running {
                ahead: None,
                phase: None,
                round: 0,
                since: header.occurred_at(),
            },
            usage: crate::view::UsageView::default(),
            rounds: Vec::new(),
            entries: Vec::new(),
            live_children: Default::default(),
        }));
        if let Some(plan) = body.plan_id {
            self.plan_carried(plan, body.turn_id, seq)?;
        }
        changes.push(SessionChange::TurnStarted(body.turn_id));
        // A branch start names its leaf in a following `ActiveBranchSet`.
        if extends_leaf {
            self.set_active_leaf(Some(body.turn_id));
            changes.push(SessionChange::ActiveBranch(Some(body.turn_id)));
        }
        Ok(())
    }

    fn user_message(
        &mut self,
        record: &EncodedRecord,
        body: UserMessage,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let entry = TranscriptEntry::User(UserMessageView {
            message_id: body.message_id,
            origin: MessageOrigin::TurnStart,
            content: content_view(body.content),
            attachments: body.attachments.into_iter().map(attachment_view).collect(),
            sent_by: actor_view(header.actor()),
            at: header.occurred_at(),
        });
        self.turn_mut(body.turn_id, header.seq().get())?
            .entries
            .push(entry);
        changes.push(SessionChange::UserMessage(body.turn_id));
        Ok(())
    }

    fn steer_delivered(
        &mut self,
        record: &EncodedRecord,
        body: SteerDelivered,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let entry = TranscriptEntry::User(UserMessageView {
            message_id: body.message_id,
            origin: MessageOrigin::Steer {
                item_id: body.item_id,
                before_round: body.before_round,
            },
            content: content_view(body.content),
            attachments: body.attachments.into_iter().map(attachment_view).collect(),
            sent_by: actor_view(header.actor()),
            at: header.occurred_at(),
        });
        self.turn_mut(body.turn_id, header.seq().get())?
            .entries
            .push(entry);
        changes.push(SessionChange::UserMessage(body.turn_id));
        Ok(())
    }

    fn turn_finished(
        &mut self,
        record: &EncodedRecord,
        body: TurnFinished,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        let outcome = TurnOutcome::from_code(body.outcome.code());
        let turn = self.turn_mut(body.turn_id, seq)?;
        if !matches!(turn.state, TurnState::Running { .. }) || !turn.live_children.is_empty() {
            return Err(Self::invalid(seq));
        }
        turn.usage = usage_view(body.usage);
        turn.state = TurnState::Finished(TurnFinish {
            outcome,
            cut: body.cut,
            failure_class: body
                .failure_class
                .map(|class| FailureClass::from_code(class.code())),
            message: body.message.map(event_records::BoundedText::into_string),
            provider_detail: body
                .provider_detail
                .map(event_records::BoundedText::into_string),
            stop_item: body.stop_item_id,
            effects: body
                .effects
                .map(|effects| Effects::from_code(effects.code())),
            interrupt_reason: body
                .interrupt_reason
                .map(|reason| InterruptReason::from_code(reason.code())),
            cleanup_incomplete: body.cleanup_incomplete,
            rounds: body.rounds,
            active_ms: body.active_ms,
            wall_ms: body.wall_ms,
            changes: body.changes.map(|diff| Box::new(diff_view(diff))),
            at: header.occurred_at(),
        });
        changes.push(SessionChange::TurnFinished {
            turn: body.turn_id,
            outcome,
        });
        Ok(())
    }

    fn model_call_completed(
        &mut self,
        seq: u64,
        body: &ModelCallCompleted,
    ) -> Result<(), IntegrityFailure> {
        let usage = usage_view(body.usage);
        let turn = self.turn_mut(body.turn_id, seq)?;
        turn.usage = turn.usage.saturating_add(usage);
        turn.rounds.push(RoundView {
            round: body.round,
            usage,
            intent_count: body.intent_count,
            admission: None,
            served_model: body
                .served_model
                .as_ref()
                .map(|text| text.as_str().to_owned()),
            served_provider: body
                .served_provider
                .as_ref()
                .map(|text| text.as_str().to_owned()),
        });
        Ok(())
    }

    fn block_started(
        &mut self,
        seq: u64,
        body: &BlockStarted,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        if self.block_index.contains_key(&body.block_id) {
            return Err(Self::invalid(seq));
        }
        let kind = BlockKind::from_code(body.kind.code());
        let turn_index = self.require_turn(body.turn_id, seq)?;
        let turn = self.turn_mut(body.turn_id, seq)?;
        let entry_index = turn.entries.len();
        turn.entries.push(TranscriptEntry::Block(BlockView {
            id: body.block_id,
            kind,
            round: body.round,
            ordinal: body.ordinal,
            state: BlockState::Open(OpenBlock {
                text: String::new(),
                omitted_prefix_bytes: 0,
                last_delta_seq: 0,
                stream: StreamState::Live,
            }),
        }));
        self.block_index
            .insert(body.block_id, (turn_index, entry_index));
        changes.push(SessionChange::BlockStarted {
            turn: body.turn_id,
            block: body.block_id,
            kind,
        });
        Ok(())
    }

    /// The open block of a durable end event; ending anything else is invalid.
    fn ending_block(
        &mut self,
        seq: u64,
        turn: TurnId,
        block: id_base::BlockId,
    ) -> Result<&mut BlockView, IntegrityFailure> {
        let (turn_index, entry_index) = *self
            .block_index
            .get(&block)
            .ok_or_else(|| Self::invalid(seq))?;
        if self.require_turn(turn, seq)? != turn_index {
            return Err(Self::invalid(seq));
        }
        let entry = self.turn_mut(turn, seq)?.entries.get_mut(entry_index);
        match entry {
            Some(TranscriptEntry::Block(
                view @ BlockView {
                    state: BlockState::Open(_),
                    ..
                },
            )) => Ok(view),
            Some(
                TranscriptEntry::Block(BlockView {
                    state: BlockState::Completed { .. } | BlockState::Aborted { .. },
                    ..
                })
                | TranscriptEntry::Tool(_)
                | TranscriptEntry::User(_),
            )
            | None => Err(Self::invalid(seq)),
        }
    }

    fn block_completed(
        &mut self,
        seq: u64,
        body: BlockCompleted,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let view = self.ending_block(seq, body.turn_id, body.block_id)?;
        view.state = BlockState::Completed {
            content: content_view(body.content),
            partial: body.partial,
        };
        changes.push(SessionChange::BlockCompleted {
            turn: body.turn_id,
            block: body.block_id,
        });
        Ok(())
    }

    fn block_aborted(
        &mut self,
        seq: u64,
        body: &BlockAborted,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let view = self.ending_block(seq, body.turn_id, body.block_id)?;
        view.state = BlockState::Aborted {
            reason: BlockAbortReason::from_code(body.reason.code()),
        };
        changes.push(SessionChange::BlockAborted {
            turn: body.turn_id,
            block: body.block_id,
        });
        Ok(())
    }
}
