//! Maps one validated event to its row changes (S3-3 §5.1).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_records::{EventSeq, Usage, re_exports::PicoUsd};
use time_base::Timestamp;
use work_queue::Actor;

use crate::{
    AllowRule, AllowRuleRecord, ApprovalRecord, AutoHold, BlockRecord, BlockState,
    ChoiceResolution, ContextRootRecord, ContextStart, MessageOrigin, MessageRecord,
    ModelCallRecord, PlanDecisionRecord, PlanRecord, ProjectionChange as Change, RootSeed,
    SessionEvent as Event, SessionState, SummaryChoiceRecord, SummaryEnd, SummaryRecord,
    ToolCallRecord, ToolCallState, TurnLineage, TurnOrigin, TurnRecord, TurnState,
    WorkspaceActionRecord,
};

use super::TurnEnded;

/// The record header values rows keep.
#[derive(Clone, Copy)]
pub(super) struct Context {
    pub(super) seq: EventSeq,
    pub(super) at: Timestamp,
    pub(super) actor: Actor,
}

pub(super) fn changes(state: &SessionState, event: Event, context: Context) -> Vec<Change> {
    let Context { seq, at, actor } = context;
    match event {
        Event::SessionCreated(event) => vec![Change::SessionInitialized(event)],
        Event::TitleSet(event) => vec![Change::TitleChanged {
            title: event.title,
            source: event.source,
        }],
        Event::PolicySet(event) => {
            let mut changes = vec![Change::PolicyChanged {
                mode: event.mode,
                default_profile_id: event.default_profile_id,
                approval_timeout: event.approval_timeout,
                policy_revision: state.policy().revision().saturating_add(1),
            }];
            changes.extend(
                event
                    .rules_added
                    .into_iter()
                    .map(|rule| rule_added(rule, seq, actor)),
            );
            changes.extend(
                event
                    .rules_removed
                    .into_iter()
                    .map(|rule_id| Change::RuleRemoved {
                        rule_id,
                        removed_seq: seq,
                    }),
            );
            changes
        }
        Event::AllowRuleAdded(event) => {
            let policy = state.policy();
            vec![
                Change::PolicyChanged {
                    mode: policy.mode(),
                    default_profile_id: policy.default_profile(),
                    approval_timeout: policy.approval_timeout(),
                    policy_revision: policy.revision().saturating_add(1),
                },
                rule_added(event.rule, seq, actor),
            ]
        }
        Event::ActiveBranchSet(event) => vec![Change::ActiveLeafChanged {
            leaf: event.leaf_turn_id,
        }],
        Event::TurnStarted(event) => {
            let parent = event.parent_turn_id;
            let depth = parent
                .and_then(|parent| state.tree().turn(parent))
                .map_or(0, |parent| parent.depth.saturating_add(1));
            let implicit_leaf = parent == state.tree().active_leaf();
            let turn_id = event.turn_id;
            let turn = TurnRecord {
                turn_id,
                item_id: event.item_id,
                parent_turn_id: parent,
                supersedes_turn_id: event.lineage.supersedes(),
                origin: match event.lineage {
                    TurnLineage::New => TurnOrigin::New,
                    TurnLineage::Regenerate { .. } => TurnOrigin::Regenerate,
                    TurnLineage::Edit { .. } => TurnOrigin::Edit,
                    TurnLineage::Retry { .. } => TurnOrigin::Retry,
                },
                depth,
                state: TurnState::Running,
                profile_id: event.profile_id,
                provider_kind: event.provider_kind,
                model: event.model,
                mode: event.mode,
                entry: event.start,
                exit: event.start,
                plan_id: event.plan_id,
                failure_class: None,
                ending_effects: None,
                rounds: 0,
                answered: false,
                store_manifest: parent
                    .and_then(|id| state.tree().turn(id))
                    .and_then(|turn| turn.store_manifest.clone()),
                seen_files: parent
                    .and_then(|id| state.tree().turn(id))
                    .map(|turn| turn.seen_files.clone())
                    .unwrap_or_default(),
                usage: Usage::default(),
                active_ms: None,
                started_seq: seq,
                finished_seq: None,
                started_at: at,
                finished_at: None,
            };
            let mut changes = vec![Change::TurnInserted(Box::new(turn))];
            if implicit_leaf {
                changes.push(Change::ActiveLeafChanged { leaf: turn_id });
            }
            changes
        }
        Event::UserMessage(event) => {
            let item_id = state.running().map(|running| running.item_id());
            item_id.map_or_else(Vec::new, |item_id| {
                vec![Change::MessageInserted(Box::new(MessageRecord {
                    message_id: event.message_id,
                    turn_id: event.turn_id,
                    item_id,
                    origin: MessageOrigin::User,
                    before_round: 0,
                    content: event.content,
                    attachments: event.attachments.into_vec(),
                    seq,
                }))]
            })
        }
        Event::SteerDelivered(event) => vec![Change::MessageInserted(Box::new(MessageRecord {
            message_id: event.message_id,
            turn_id: event.turn_id,
            item_id: event.item_id,
            origin: MessageOrigin::Steer,
            before_round: event.before_round,
            content: event.content,
            attachments: event.attachments.into_vec(),
            seq,
        }))],
        Event::TurnFinished(event) => vec![Change::TurnEnded(Box::new(TurnEnded {
            event: *event,
            finished_seq: seq,
            finished_at: at,
        }))],
        Event::ModelCallStarted(event) => {
            vec![Change::ModelCallInserted(Box::new(ModelCallRecord {
                turn_id: event.turn_id,
                round: event.round,
                profile_id: event.profile_id,
                model: event.model,
                context_root_id: event.context_root_id,
                status: None,
                finish_reason: None,
                intent_count: None,
                admission: None,
                admission_closed_seq: None,
                error_class: None,
                usage: None,
                latency_ms: None,
                first_event_ms: None,
                served_model: None,
                served_provider: None,
                replay: None,
                context_bytes: event.context_bytes,
                started_seq: seq,
                completed_seq: None,
            }))]
        }
        Event::ModelCallCompleted(event) => {
            let turn = state.tree().turn(event.turn_id);
            let total = turn.map_or(Usage::default(), |turn| {
                turn.usage.saturating_add(event.usage)
            });
            let answered = event.status == event_records::ModelCallStatus::Ok
                || turn.is_some_and(|turn| turn.answered);
            vec![
                Change::TurnUsage {
                    turn_id: event.turn_id,
                    rounds: event.round,
                    answered,
                    usage: total,
                },
                Change::ModelCallEnded {
                    event,
                    completed_seq: seq,
                },
            ]
        }
        Event::BlockStarted(event) => vec![Change::BlockInserted(Box::new(BlockRecord {
            block_id: event.block_id,
            turn_id: event.turn_id,
            round: event.round,
            ordinal: event.ordinal,
            kind: event.kind,
            state: BlockState::Open,
            partial: false,
            content: None,
            started_seq: seq,
            ended_seq: None,
        }))],
        Event::BlockCompleted(event) => vec![Change::BlockEnded {
            block_id: event.block_id,
            state: BlockState::Completed,
            partial: event.partial,
            content: Some(event.content),
            ended_seq: seq,
        }],
        Event::BlockAborted(event) => vec![Change::BlockEnded {
            block_id: event.block_id,
            state: BlockState::Aborted,
            partial: false,
            content: None,
            ended_seq: seq,
        }],
        Event::RoundAdmissionClosed(event) => vec![Change::ModelAdmissionClosed {
            event,
            closed_seq: seq,
        }],
        Event::ToolCallRequested(event) => {
            vec![Change::ToolCallInserted(Box::new(ToolCallRecord {
                tool_call_id: event.tool_call_id,
                turn_id: event.turn_id,
                round: event.round,
                origin: event.origin,
                tool_name: event.tool_name,
                effects: event.effects,
                args: event.args,
                subject: event.subject,
                args_digest: event.args_digest,
                args_size: event.args_size,
                environment: event.environment,
                deadline_class: None,
                deadline_ms: None,
                decision: event.decision,
                state: ToolCallState::Requested,
                status: None,
                exit_code: None,
                summary: None,
                output: None,
                output_preview: None,
                output_truncated: false,
                diff: None,
                duration_ms: None,
                partial_effects: work_queue::Effects::None,
                child_digest: None,
                capture: None,
                result: None,
                store_manifest: None,
                requested_seq: seq,
                started_seq: None,
                completed_seq: None,
            }))]
        }
        Event::ToolCallStarted(event) => vec![Change::ToolCallRunning {
            tool_call_id: event.tool_call_id,
            attempt_id: event.attempt_id,
            deadline_class: event.deadline_class,
            deadline_ms: event.deadline_ms,
            started_seq: seq,
        }],
        Event::ToolCallCompleted(event) => vec![Change::ToolCallEnded {
            event,
            completed_seq: seq,
        }],
        Event::ApprovalRequested(event) => {
            let item_id = state.running().map(|running| running.item_id());
            item_id.map_or_else(Vec::new, |item_id| {
                vec![
                    Change::ToolCallAwaitingApproval {
                        tool_call_id: event.tool_call_id,
                    },
                    Change::ApprovalInserted(Box::new(ApprovalRecord {
                        approval_id: event.approval_id,
                        item_id,
                        turn_id: event.turn_id,
                        tool_call_id: event.tool_call_id,
                        tool_name: event.tool_name,
                        effects: event.effects,
                        args_preview: event.args_preview,
                        args: event.args,
                        args_digest: event.args_digest,
                        args_size: event.args_size,
                        environment: event.environment,
                        remember_scopes: event.remember_scopes,
                        resolution: None,
                        requested_at: at,
                        timeout_at: event.timeout_at,
                        proposed_diff: event.proposed_diff,
                        requested_seq: seq,
                        resolved_seq: None,
                        resolved_at: None,
                        resolved_by: None,
                        deny_reason: None,
                    })),
                ]
            })
        }
        Event::ApprovalResolved(event) => vec![
            Change::ToolCallAnswered {
                tool_call_id: event.tool_call_id,
            },
            Change::ApprovalEnded {
                event,
                resolved_seq: seq,
                resolved_at: at,
                resolved_by: actor,
            },
        ],
        Event::WorkspaceActionStarted(event) => {
            vec![Change::WorkspaceActionInserted(Box::new(
                WorkspaceActionRecord {
                    item_id: event.item_id,
                    attempt_id: event.attempt_id,
                    end: None,
                    exit_code: None,
                    output: None,
                    output_preview: None,
                    duration_ms: None,
                    started_seq: seq,
                    finished_seq: None,
                },
            ))]
        }
        Event::WorkspaceActionFinished(event) => vec![Change::WorkspaceActionEnded {
            event,
            finished_seq: seq,
        }],
        Event::ContextSummaryStarted(event) => {
            vec![Change::SummaryInserted(Box::new(SummaryRecord {
                event: *event,
                started_seq: seq,
            }))]
        }
        Event::ContextSummaryFailed(event) => vec![Change::SummaryEnded {
            summary_id: event.summary_id,
            end: Box::new(SummaryEnd::Failed(*event)),
            ended_seq: seq,
        }],
        Event::ContextRootCreated(event) => {
            let head = event.root.head;
            let turn_id = head.place.turn();
            let exit = ContextStart {
                root: Some(head.id),
                hold: AutoHold::None,
            };
            let mut changes = Vec::new();
            if let (RootSeed::Summary { summary, .. }, Some(run)) = (&event.root.seed, event.run) {
                changes.push(Change::SummaryEnded {
                    summary_id: *summary,
                    end: Box::new(SummaryEnd::Completed(run)),
                    ended_seq: seq,
                });
            }
            changes.push(Change::ContextRootInserted(Box::new(ContextRootRecord {
                root: event.root,
                created_seq: seq,
                created_at: at,
            })));
            changes.extend(state.tree().turn(turn_id).map(|turn| {
                let opens = head.place.opens(turn_id);
                Change::TurnStartsChanged {
                    turn_id,
                    entry: if opens { exit } else { turn.entry },
                    exit,
                }
            }));
            changes
        }
        Event::ContextRootSelected(event) => {
            let tree = state.tree();
            tree.turn(event.turn_id)
                .and_then(|turn| tree.selected_start(turn, event.start.root).ok())
                .map(|starts| Change::TurnStartsChanged {
                    turn_id: event.turn_id,
                    entry: starts.entry,
                    exit: starts.exit,
                })
                .into_iter()
                .collect()
        }
        Event::SummaryChoiceAsked(event) => {
            let event = *event;
            vec![Change::SummaryChoiceInserted(Box::new(
                SummaryChoiceRecord {
                    choice_id: event.choice_id,
                    item_id: event.item_id,
                    question: event.question,
                    size: event.size,
                    asked_seq: seq,
                    resolution: None,
                    spent: false,
                },
            ))]
        }
        Event::SummaryChoiceResolved(event) => vec![Change::SummaryChoiceEnded {
            choice_id: event.choice_id,
            resolution: ChoiceResolution {
                end: event.end,
                by: actor,
                seq,
            },
        }],
        Event::PlanProposed(event) => {
            let event = *event;
            vec![Change::PlanInserted(Box::new(PlanRecord {
                plan_id: event.plan_id,
                turn_id: event.turn_id,
                revises: event.revises,
                tool_call_id: event.tool_call_id,
                draft: event.draft,
                proposed_seq: seq,
            }))]
        }
        Event::PlanDecided(event) => vec![Change::PlanDecisionInserted(PlanDecisionRecord {
            plan_id: event.plan_id,
            leaf: event.leaf_turn_id,
            decision: event.decision,
            decided_by: actor,
            decided_seq: seq,
        })],
        Event::StopRequested(_) | Event::StopApplied(_) | Event::Recovered(_) => Vec::new(),
    }
}

fn rule_added(rule: AllowRule, seq: EventSeq, actor: Actor) -> Change {
    Change::RuleAdded(Box::new(AllowRuleRecord {
        rule,
        added_seq: seq,
        removed_seq: None,
        added_by: actor,
    }))
}
