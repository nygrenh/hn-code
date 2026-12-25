//! An in-memory model of the §3.2 tables, written only from deltas, as the adapter is.

use std::collections::BTreeMap;

use event_records::EncodedRecord;
use hn_code_session::{
    AllowRuleRecord, ApprovalRecord, AttemptChange, BlockRecord, ContextRootRecord, MessagePlace,
    MessageRecord, ModelCallRecord, OpenSummary, PlanDecisionRecord, PlanRecord,
    ProjectionChange as Change, ProjectionDelta, QueueMeta, RunningRows, Session, SessionCommit,
    SessionMeta, SessionSnapshot, SummaryChoiceRecord, SummaryEnd, SummaryRecord, TitleSource,
    ToolCallRecord, ToolCallState, TurnRecord, TurnState, WorkspaceActionRecord,
    re_exports::{
        ApprovalId, AttemptId, BlockId, ContextRootId, ExecutionAttempt, ItemId, MessageId, PlanId,
        RuleId, SummaryChoiceId, SummaryId, ToolCallId, TurnId,
    },
};
use work_queue::AttemptState;

pub struct Rows {
    pub meta: SessionMeta,
    pub rules: BTreeMap<RuleId, AllowRuleRecord>,
    pub turns: BTreeMap<TurnId, TurnRecord>,
    pub messages: BTreeMap<MessageId, MessageRecord>,
    pub blocks: BTreeMap<BlockId, BlockRecord>,
    pub model_calls: BTreeMap<(TurnId, u32), ModelCallRecord>,
    pub tool_calls: BTreeMap<ToolCallId, ToolCallRecord>,
    pub tool_progress: BTreeMap<TurnId, hn_code_session::RunningToolProgress>,
    pub approvals: BTreeMap<ApprovalId, ApprovalRecord>,
    pub actions: BTreeMap<ItemId, WorkspaceActionRecord>,
    pub attempts: BTreeMap<AttemptId, ExecutionAttempt>,
    pub title: Option<(String, TitleSource)>,
    pub active_leaf: Option<TurnId>,
    pub roots: BTreeMap<ContextRootId, ContextRootRecord>,
    pub summaries: BTreeMap<SummaryId, (SummaryRecord, Option<SummaryEnd>)>,
    pub choices: BTreeMap<SummaryChoiceId, SummaryChoiceRecord>,
    pub plans: BTreeMap<PlanId, PlanRecord>,
    /// By sequence, so the last one of a plan is its latest.
    pub decisions: Vec<PlanDecisionRecord>,
    pub policy_revision: u64,
}

impl Rows {
    pub fn new(meta: SessionMeta) -> Self {
        Self {
            meta,
            rules: BTreeMap::new(),
            turns: BTreeMap::new(),
            messages: BTreeMap::new(),
            blocks: BTreeMap::new(),
            model_calls: BTreeMap::new(),
            tool_calls: BTreeMap::new(),
            tool_progress: BTreeMap::new(),
            approvals: BTreeMap::new(),
            actions: BTreeMap::new(),
            attempts: BTreeMap::new(),
            title: None,
            active_leaf: None,
            roots: BTreeMap::new(),
            summaries: BTreeMap::new(),
            choices: BTreeMap::new(),
            plans: BTreeMap::new(),
            decisions: Vec::new(),
            policy_revision: 1,
        }
    }

    pub fn apply_commit(&mut self, commit: &SessionCommit) {
        self.apply(commit.projection());
        for change in commit.attempts() {
            match change {
                AttemptChange::Started { attempt, .. } => {
                    self.attempts.insert(attempt.id, *attempt);
                }
                AttemptChange::Finished { id, .. } => {
                    self.attempts.get_mut(id).unwrap().state = AttemptState::Finished;
                }
            }
        }
    }

    pub fn apply(&mut self, delta: &ProjectionDelta) {
        for change in delta.changes() {
            self.apply_change(change);
        }
    }

    fn apply_change(&mut self, change: &Change) {
        match change {
            Change::SessionInitialized(_) => {}
            Change::TitleChanged { title, source } => {
                self.title = Some((title.as_str().to_owned(), *source));
            }
            Change::PolicyChanged {
                policy_revision, ..
            } => self.policy_revision = *policy_revision,
            Change::RuleAdded(record) => {
                self.rules.insert(record.rule.id, (**record).clone());
            }
            Change::RuleRemoved {
                rule_id,
                removed_seq,
            } => self.rules.get_mut(rule_id).unwrap().removed_seq = Some(*removed_seq),
            Change::ActiveLeafChanged { leaf } => self.active_leaf = Some(*leaf),
            Change::TurnInserted(turn) => {
                self.turns.insert(turn.turn_id, (**turn).clone());
            }
            Change::TurnUsage {
                turn_id,
                rounds,
                answered,
                usage,
            } => {
                let turn = self.turns.get_mut(turn_id).unwrap();
                turn.rounds = *rounds;
                turn.answered = *answered;
                turn.usage = *usage;
            }
            Change::TurnStartsChanged {
                turn_id,
                entry,
                exit,
            } => {
                let turn = self.turns.get_mut(turn_id).unwrap();
                turn.entry = *entry;
                turn.exit = *exit;
            }
            Change::SummaryChoiceInserted(record) => {
                self.choices.insert(record.choice_id, (**record).clone());
            }
            Change::SummaryChoiceEnded {
                choice_id,
                resolution,
            } => {
                let row = self.choices.get_mut(choice_id).unwrap();
                assert_eq!(row.resolution.replace(*resolution), None);
            }
            Change::SummaryInserted(record) => {
                assert!(self.open_summary().is_none(), "one run at a time");
                self.summaries
                    .insert(record.event.summary_id, ((**record).clone(), None));
            }
            Change::SummaryEnded {
                summary_id, end, ..
            } => {
                let row = self.summaries.get_mut(summary_id).unwrap();
                assert!(row.1.replace((**end).clone()).is_none(), "a run ends once");
            }
            Change::ContextRootInserted(record) => {
                self.roots.insert(record.root.head.id, (**record).clone());
            }
            Change::PlanInserted(plan) => {
                self.plans.insert(plan.plan_id, (**plan).clone());
            }
            Change::PlanDecisionInserted(record) => self.decisions.push(*record),
            Change::TurnEnded(ended) => {
                let turn = self.turns.get_mut(&ended.event.turn_id).unwrap();
                turn.state = ended.state();
                turn.failure_class = ended.failure_class();
                turn.ending_effects = ended.ending_effects();
                turn.rounds = ended.event.rounds;
                turn.usage = ended.event.usage;
                turn.active_ms = Some(ended.event.active_ms);
                turn.finished_seq = Some(ended.finished_seq);
                turn.finished_at = Some(ended.finished_at);
            }
            Change::MessageInserted(message) => {
                self.messages
                    .insert(message.message_id, (**message).clone());
            }
            Change::BlockInserted(block) => {
                self.blocks.insert(block.block_id, (**block).clone());
            }
            Change::BlockEnded {
                block_id,
                state,
                partial,
                content,
                ended_seq,
            } => {
                let block = self.blocks.get_mut(block_id).unwrap();
                block.state = *state;
                block.partial = *partial;
                block.content.clone_from(content);
                block.ended_seq = Some(*ended_seq);
            }
            Change::ModelCallInserted(call) => {
                self.model_calls
                    .insert((call.turn_id, call.round), (**call).clone());
            }
            Change::ModelCallEnded {
                event,
                completed_seq,
            } => {
                let call = self
                    .model_calls
                    .get_mut(&(event.turn_id, event.round))
                    .unwrap();
                call.status = Some(event.status);
                call.finish_reason = event.finish_reason;
                call.intent_count = Some(event.intent_count);
                call.error_class = event.error_class;
                call.usage = Some(event.usage);
                call.latency_ms = Some(event.latency_ms);
                call.first_event_ms = event.first_event_ms;
                call.served_model.clone_from(&event.served_model);
                call.served_provider.clone_from(&event.served_provider);
                call.replay.clone_from(&event.replay);
                call.completed_seq = Some(*completed_seq);
            }
            Change::ModelAdmissionClosed { event, closed_seq } => {
                let call = self
                    .model_calls
                    .get_mut(&(event.turn_id, event.round))
                    .unwrap();
                call.admission = Some(event.admission);
                call.admission_closed_seq = Some(*closed_seq);
            }
            Change::ToolCallInserted(call) => {
                self.tool_calls.insert(call.tool_call_id, (**call).clone());
            }
            Change::ToolCallAwaitingApproval { tool_call_id } => {
                self.tool_calls.get_mut(tool_call_id).unwrap().state =
                    ToolCallState::AwaitingApproval;
            }
            Change::ToolCallAnswered { tool_call_id } => {
                self.tool_calls.get_mut(tool_call_id).unwrap().state = ToolCallState::Requested;
            }
            Change::ToolCallRunning {
                tool_call_id,
                started_seq,
                deadline_class,
                deadline_ms,
                ..
            } => {
                let call = self.tool_calls.get_mut(tool_call_id).unwrap();
                call.state = ToolCallState::Running;
                call.started_seq = Some(*started_seq);
                call.deadline_class = Some(*deadline_class);
                call.deadline_ms = Some(*deadline_ms);
            }
            Change::ToolCallEnded {
                event,
                completed_seq,
            } => {
                let call = self.tool_calls.get_mut(&event.tool_call_id).unwrap();
                call.state = ToolCallState::Completed;
                call.status = Some(event.status);
                call.partial_effects = event.partial_effects;
                call.child_digest = event.child_digest.clone();
                call.capture = event.capture.clone();
                call.store_manifest = event.store_manifest.clone();
                if let Some(manifest) = &event.store_manifest {
                    self.turns.get_mut(&event.turn_id).unwrap().store_manifest =
                        Some(manifest.clone());
                }
                let turn = self.turns.get_mut(&event.turn_id).unwrap();
                turn.seen_files.update(&event.seen_files);
                call.completed_seq = Some(*completed_seq);
            }
            Change::ToolProgressChanged { turn_id, progress } => {
                self.tool_progress.insert(*turn_id, (**progress).clone());
            }
            Change::ApprovalInserted(approval) => {
                self.approvals
                    .insert(approval.approval_id, (**approval).clone());
            }
            Change::ApprovalEnded {
                event,
                resolved_seq,
                resolved_at,
                resolved_by,
            } => {
                let approval = self.approvals.get_mut(&event.approval_id).unwrap();
                approval.resolution = Some(event.resolution);
                approval.resolved_seq = Some(*resolved_seq);
                approval.resolved_at = Some(*resolved_at);
                approval.resolved_by = Some(*resolved_by);
                approval.deny_reason.clone_from(&event.reason);
            }
            Change::WorkspaceActionInserted(action) => {
                self.actions.insert(action.item_id, (**action).clone());
            }
            Change::WorkspaceActionEnded {
                event,
                finished_seq,
            } => {
                let action = self.actions.get_mut(&event.item_id).unwrap();
                action.end = Some(event.end);
                action.finished_seq = Some(*finished_seq);
            }
        }
    }

    fn open_summary(&self) -> Option<OpenSummary> {
        let mut open = self.summaries.values().filter(|(_, end)| end.is_none());
        open.next().map(|(record, _)| OpenSummary {
            summary_id: record.event.summary_id,
            item_id: record.event.item_id,
            place: record.event.place,
            choice: record.event.choice_id,
        })
    }

    /// Every question; a run that came to its own end has used its answer up.
    fn choice_rows(&self) -> Vec<SummaryChoiceRecord> {
        let used = |choice| {
            let mut runs = self.summaries.values();
            runs.any(|(run, end)| {
                run.event.choice_id == Some(choice)
                    && end.as_ref().is_some_and(SummaryEnd::is_final)
            })
        };
        let rows = self.choices.values().cloned();
        rows.map(|row| SummaryChoiceRecord {
            spent: used(row.choice_id),
            ..row
        })
        .collect()
    }

    /// What `SessionDb::load` returns, with the live summary and queue from `session`.
    pub fn snapshot(&self, session: &Session) -> SessionSnapshot {
        let turn_running = self
            .turns
            .values()
            .find(|turn| turn.state == TurnState::Running)
            .map(|turn| turn.turn_id);
        let running = turn_running.map(|turn| RunningRows {
            blocks: self
                .blocks
                .values()
                .filter(|block| block.turn_id == turn)
                .cloned()
                .collect(),
            model_calls: self
                .model_calls
                .values()
                .filter(|call| call.turn_id == turn)
                .cloned()
                .collect(),
            tool_calls: self
                .tool_calls
                .values()
                .filter(|call| call.turn_id == turn && call.state != ToolCallState::Completed)
                .cloned()
                .collect(),
            tool_progress: self.tool_progress.get(&turn).cloned().unwrap_or_default(),
        });
        SessionSnapshot {
            meta: self.meta,
            summary: session.summary().unwrap().clone(),
            rules: self.rules.values().cloned().collect(),
            turns: self.turns.values().cloned().collect(),
            roots: self.roots.values().map(|row| row.root.head).collect(),
            messages: self
                .messages
                .values()
                .map(|row| MessagePlace {
                    message_id: row.message_id,
                    turn_id: row.turn_id,
                    before_round: row.before_round,
                    seq: row.seq,
                })
                .collect(),
            open_summary: self.open_summary(),
            choices: self.choice_rows(),
            plans: self.plans.values().map(PlanRecord::head).collect(),
            plan_decisions: self
                .plans
                .keys()
                .filter_map(|plan| {
                    let mut rows = self.decisions.iter().rev();
                    rows.find(|row| row.plan_id == *plan).copied()
                })
                .collect(),
            running,
            approvals: self
                .approvals
                .values()
                .filter(|approval| {
                    self.tool_calls
                        .get(&approval.tool_call_id)
                        .is_some_and(|call| call.state != ToolCallState::Completed)
                })
                .cloned()
                .collect(),
            seen_approvals: self.approvals.keys().copied().collect(),
            seen_tool_ids: self.tool_calls.keys().copied().collect(),
            open_actions: self
                .actions
                .values()
                .filter(|action| action.end.is_none())
                .cloned()
                .collect(),
            items: session.queue().items().cloned().collect(),
            attempts: self
                .attempts
                .values()
                .filter(|attempt| attempt.state == AttemptState::Started)
                .copied()
                .collect(),
            queue: QueueMeta {
                revision: 0,
                next_change_seq: 1,
                change_floor: 0,
            },
        }
    }
}

/// Decodes the kinds of a commit's events.
pub fn kinds(commit: &SessionCommit) -> Vec<event_records::EventKind> {
    commit
        .events()
        .iter()
        .map(|event| event.record.record().kind())
        .collect()
}

/// Returns an encoded record's typed event.
pub fn typed(record: &EncodedRecord) -> hn_code_session::SessionEvent {
    hn_code_session::SessionEvent::try_from(record.record().decode_body().unwrap()).unwrap()
}
