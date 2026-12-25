//! Rebuilds [`SessionState`] from projection rows on actor open (S3-3 §8.5 step 5).
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use id_base::ToolCallId;
use work_queue::{AttemptAction, AttemptState, ItemState, WorkItem};

use crate::{
    ApprovalEntry, ApprovalResolution, ApprovalState, BlockState, Policy, RunningRows,
    SessionSnapshot, SummaryChoices, ToolCallState, TurnState, TurnTree,
};

use super::{OpenAction, RunningTurn, SessionState, ToolPhase, ToolRun};

impl SessionState {
    /// Restores the state from a store snapshot.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Corrupt`] when the rows contradict each other: a broken tree, a
    /// running turn without its rows or the reverse.
    pub fn restore(snapshot: &SessionSnapshot) -> Result<Self, Error> {
        let summary = &snapshot.summary;
        let mut policy = Policy::new(summary.mode, summary.default_profile_id);
        policy.set_scalars(
            summary.mode,
            summary.default_profile_id,
            summary.approval_timeout,
            summary.policy_revision,
        );
        for record in &snapshot.rules {
            policy.add_rule(record.rule.clone());
            if record.removed_seq.is_some() {
                policy.retire_rule(record.rule.id);
            }
        }
        let mut tree = TurnTree::default();
        for turn in &snapshot.turns {
            tree.insert(turn.clone());
        }
        for root in &snapshot.roots {
            tree.insert_root(*root);
        }
        for message in &snapshot.messages {
            tree.insert_message(*message);
        }
        for plan in &snapshot.plans {
            tree.insert_plan(plan.clone());
        }
        for decision in &snapshot.plan_decisions {
            tree.insert_decision(*decision);
        }
        tree.set_active_leaf(summary.active_leaf);
        tree.check_links()?;
        let running = restore_running(snapshot, &tree)?;
        check_summary(snapshot, running.as_ref())?;
        let choices = restore_choices(snapshot)?;
        let approvals = snapshot
            .approvals
            .iter()
            .map(|approval| {
                let state = match approval.resolution {
                    None => ApprovalState::Pending,
                    Some(resolution) => ApprovalState::Resolved(resolution),
                };
                let entry = ApprovalEntry {
                    approval_id: approval.approval_id,
                    item_id: approval.item_id,
                    turn_id: approval.turn_id,
                    tool_call_id: approval.tool_call_id,
                    state,
                };
                (approval.approval_id, entry)
            })
            .collect();
        Ok(Self {
            key: snapshot.meta.key(),
            project: Some(snapshot.meta.project_id),
            head: Some(summary.head.seq()),
            title: summary.title.clone(),
            title_origin: summary.title_origin,
            policy,
            tree,
            running,
            approvals,
            seen_approvals: {
                let mut set = super::identity_set::IdentitySet::default();
                for id in &snapshot.seen_approvals {
                    set.insert(id.as_bytes());
                }
                set
            },
            seen_tool_ids: {
                let mut set = super::identity_set::IdentitySet::default();
                for id in &snapshot.seen_tool_ids {
                    set.insert(id.as_bytes());
                }
                set
            },
            open_actions: snapshot
                .open_actions
                .iter()
                .map(|action| {
                    let open = OpenAction {
                        attempt: action.attempt_id,
                    };
                    (action.item_id, open)
                })
                .collect::<BTreeMap<_, _>>(),
            open_summary: snapshot.open_summary,
            choices,
            follow_ups: VecDeque::new(),
        })
    }
}

/// An open question belongs to a queued item and to the idle active leaf.
fn restore_choices(snapshot: &SessionSnapshot) -> Result<SummaryChoices, Error> {
    let mut choices = SummaryChoices::default();
    for record in &snapshot.choices {
        choices.insert(record.clone());
    }
    let open = choices.pending();
    let placed = open.is_none_or(|open| {
        let waits =
            |item: &&WorkItem| item.id() == open.item_id && item.state() == &ItemState::Queued;
        snapshot.running.is_none()
            && snapshot.summary.active_leaf == Some(open.question.leaf)
            && snapshot.items.iter().find(waits).is_some()
    });
    if placed && open.map(|open| open.choice_id) == snapshot.summary.pending_choice {
        Ok(choices)
    } else {
        Err(session_err!(
            Corrupt {
                entity: SessionEntity::SummaryChoice,
                detail: "pending"
            },
            "stored open question is inconsistent"
        ))
    }
}

/// An open summary belongs to an executing item, and to the running turn if it is in one.
fn check_summary(snapshot: &SessionSnapshot, running: Option<&RunningTurn>) -> Result<(), Error> {
    let Some(open) = snapshot.open_summary else {
        return Ok(());
    };
    let executing = snapshot
        .items
        .iter()
        .any(|item| item.id() == open.item_id && item.state().is_executing());
    let turn = running.map(|running| (running.turn_id(), running.item_id()));
    let placed = if open.is_command() {
        turn.is_none() && snapshot.summary.active_leaf == Some(open.place.turn())
    } else {
        turn == Some((open.place.turn(), open.item_id))
    };
    if executing && placed {
        Ok(())
    } else {
        Err(session_err!(
            Corrupt {
                entity: SessionEntity::ContextSummary,
                detail: "running"
            },
            "stored summary run is inconsistent"
        ))
    }
}

fn restore_running(
    snapshot: &SessionSnapshot,
    tree: &TurnTree,
) -> Result<Option<RunningTurn>, Error> {
    let corrupt = |detail| {
        session_err!(
            Corrupt {
                entity: SessionEntity::Projection,
                detail
            },
            "stored running turn is inconsistent"
        )
    };
    let turn = tree.turns().find(|turn| turn.state == TurnState::Running);
    let (turn, rows) = match (turn, &snapshot.running) {
        (None, None) if snapshot.approvals.is_empty() => return Ok(None),
        (Some(turn), Some(rows)) => (turn, rows),
        _ => return Err(corrupt("running_rows")),
    };
    let mut running = RunningTurn::started(turn);
    running.rounds = turn.rounds;
    restore_progress(&mut running, rows);
    running.tools = restore_tools(snapshot, rows, turn)?;
    running.apply_progress(&rows.tool_progress);
    if running.next_model_ordinal > running.intent_count
        || rows.model_calls.iter().any(|call| {
            let tool_use = call.finish_reason == Some(event_records::FinishReason::ToolUse);
            if call.status.is_none() {
                return call.intent_count.is_some()
                    || call.admission.is_some()
                    || call.admission_closed_seq.is_some();
            }
            let Some(intents) = call.intent_count else {
                return true;
            };
            (tool_use != (intents > 0))
                || call.admission.is_some() != call.admission_closed_seq.is_some()
                || (!tool_use && call.admission.is_some())
                || (tool_use && call.round < running.rounds && call.admission.is_none())
                || call.admission.is_some_and(|admission| {
                    admission.admitted > intents
                        || (admission.cutoff.is_some() != (admission.admitted < intents))
                        || (call.round == running.rounds
                            && (admission.admitted != running.next_model_ordinal
                                || (admission.admitted < intents
                                    && (admission.cutoff
                                        == Some(event_records::RoundCutoff::PermissionDenied))
                                        != running.permission_cutoff)))
                })
        })
    {
        return Err(corrupt("round_admission"));
    }

    if running.tools.len() != rows.tool_calls.len()
        || !running
            .tools
            .keys()
            .all(|id| snapshot.seen_tool_ids.contains(id))
    {
        return Err(corrupt("tool_ids"));
    }
    match &rows.tool_progress.active_parent {
        None if !running.tools.is_empty() => return Err(corrupt("active_parent")),
        Some(parent) => {
            let tool = running
                .tools
                .get(&parent.parent)
                .ok_or_else(|| corrupt("active_parent"))?;
            if tool.parent.is_some()
                || parent.open_children as usize + 1 != running.tools.len()
                || !parent.digest.counts_consistent(parent.open_children)
                || parent.digest.world_changing_started
                    && !rows.tool_progress.world_changing_started
                || (parent.open_children != 0
                    && (tool.decision != crate::ToolDecision::Delegated
                        || tool.phase != ToolPhase::Running))
                || tool.round != running.rounds
                || tool.ordinal.checked_add(1) != Some(running.next_model_ordinal)
                || running.tools.values().any(|tool| {
                    tool.parent.is_some_and(|id| {
                        id != parent.parent
                            || tool.round != running.rounds
                            || tool.ordinal >= parent.digest.total
                    })
                })
            {
                return Err(corrupt("active_parent"));
            }
        }
        _ => {}
    }
    running.pending_approvals = snapshot
        .approvals
        .iter()
        .filter(|approval| approval.turn_id == turn.turn_id && approval.resolution.is_none())
        .map(|approval| (approval.requested_seq, approval.approval_id))
        .collect();
    if running.pending_approval() != snapshot.summary.pending_approval
        || u32::try_from(running.pending_approval_count()).ok()
            != Some(snapshot.summary.pending_approval_count)
    {
        return Err(corrupt("pending_approvals"));
    }
    running.approval_requests = running
        .pending_approvals
        .iter()
        .map(|(seq, id)| (*id, *seq))
        .collect();
    Ok(Some(running))
}

fn restore_progress(running: &mut RunningTurn, rows: &RunningRows) {
    for call in &rows.model_calls {
        if call.status.is_none() {
            running.open_round = Some(call.round);
        } else if call.round == running.rounds {
            running.last_finish = call.finish_reason;
            running.intent_count = call.intent_count.unwrap_or_default();
            running.admission_closed = call.finish_reason
                != Some(event_records::FinishReason::ToolUse)
                || call.admission.is_some();
        }
    }
    running.seen_blocks = rows.blocks.iter().map(|block| block.block_id).collect();
    running.open_blocks = rows
        .blocks
        .iter()
        .filter(|block| block.state == BlockState::Open)
        .map(|block| block.block_id)
        .collect::<BTreeSet<_>>();
    running.next_ordinal = rows
        .blocks
        .iter()
        .map(|block| block.ordinal.saturating_add(1))
        .max()
        .unwrap_or(0);
}

fn restore_tools(
    snapshot: &SessionSnapshot,
    rows: &RunningRows,
    turn: &crate::TurnRecord,
) -> Result<BTreeMap<ToolCallId, ToolRun>, Error> {
    let corrupt = |detail| {
        session_err!(
            Corrupt {
                entity: SessionEntity::Projection,
                detail
            },
            "stored active tool is inconsistent"
        )
    };
    let mut approvals = BTreeMap::new();
    for approval in &snapshot.approvals {
        if approval.item_id != turn.item_id
            || approval.turn_id != turn.turn_id
            || !snapshot.seen_approvals.contains(&approval.approval_id)
            || approvals.insert(approval.tool_call_id, approval).is_some()
        {
            return Err(corrupt("approval_identity"));
        }
    }
    let mut attempts = BTreeMap::new();
    for attempt in &snapshot.attempts {
        if let AttemptAction::Tool(call) = attempt.action
            && (attempt.item != turn.item_id
                || attempt.state != AttemptState::Started
                || attempts.insert(call, attempt.id).is_some())
        {
            return Err(corrupt("attempt_identity"));
        }
    }
    let mut tools = BTreeMap::new();
    let mut child_ordinals = BTreeSet::new();
    for call in &rows.tool_calls {
        let approval = approvals.remove(&call.tool_call_id);
        let answered = approval.and_then(|approval| approval.resolution);
        let phase = match (call.state, answered) {
            (ToolCallState::AwaitingApproval, None) if approval.is_some() => {
                ToolPhase::AwaitingApproval
            }
            (ToolCallState::Running, _) => ToolPhase::Running,
            (ToolCallState::Requested, None) if approval.is_none() => ToolPhase::Requested,
            (ToolCallState::Requested, Some(ApprovalResolution::Approved { .. })) => {
                ToolPhase::Approved
            }
            (ToolCallState::Requested, Some(_)) => ToolPhase::Refused,
            _ => return Err(corrupt("tool_phase")),
        };
        let attempt = attempts.remove(&call.tool_call_id);
        let started = phase == ToolPhase::Running;
        let delegated = call.decision == crate::ToolDecision::Delegated;
        let deadline = if delegated {
            event_records::ToolDeadline::TurnBudget
        } else {
            event_records::ToolDeadline::Native
        };
        if call.turn_id != turn.turn_id
            || call.round != turn.rounds
            || call.completed_seq.is_some()
            || call.status.is_some()
            || call.child_digest.is_some()
            || call.capture.is_some()
            || call.result.is_some()
            || call.store_manifest.is_some()
            || call.output.is_some()
            || call.partial_effects != work_queue::Effects::None
            || !crate::policy::environment_fits(call.environment, call.effects)
            || started != attempt.is_some()
            || started != call.started_seq.is_some()
            || (started
                && (call.deadline_class != Some(deadline)
                    || call.deadline_ms.is_none_or(|ms| ms == 0)))
            || (!started && (call.deadline_class.is_some() || call.deadline_ms.is_some()))
            || super::running::args_identity(&call.args) != (call.args_digest, call.args_size)
            || (approval.is_some() && call.decision != crate::ToolDecision::NeedsApproval)
            || (started
                && !matches!(
                    call.decision,
                    crate::ToolDecision::Delegated
                        | crate::ToolDecision::AutoAllowed
                        | crate::ToolDecision::RuleAllowed(_)
                )
                && !matches!(answered, Some(ApprovalResolution::Approved { .. })))
        {
            return Err(corrupt("active_tool"));
        }
        if call.origin.parent().is_some() {
            if !child_ordinals.insert(call.origin.ordinal())
                || delegated
                || call.effects.contains(event_records::Effect::Delegates)
            {
                return Err(corrupt("child_origin"));
            }
        } else if delegated {
            if call.tool_name.as_str() != "run_script"
                || !matches!(call.subject, event_records::ToolSubject::Delegated { .. })
                || call.effects
                    != event_records::EffectSet::default().with(event_records::Effect::Delegates)
            {
                return Err(corrupt("parent_origin"));
            }
        } else if call.decision != crate::ToolDecision::NotPermitted || call.effects.bits() != 0 {
            return Err(corrupt("parent_origin"));
        }
        if let Some(approval) = approval
            && (approval.tool_name != call.tool_name
                || approval.effects != call.effects
                || approval.args_digest != call.args_digest
                || approval.args_size != call.args_size
                || approval.environment != call.environment
                || approval
                    .remember_scopes
                    .iter()
                    .any(|scope| !crate::policy::scope_matches(scope, &call.subject, call.effects)))
        {
            return Err(corrupt("approval_request"));
        }
        let run = ToolRun {
            round: call.round,
            ordinal: call.origin.ordinal(),
            parent: call.origin.parent(),
            digest: event_records::ChildDigest::default(),
            open_children: 0,
            name_digest: integrity_base::BlobDigest::of(call.tool_name.as_str().as_bytes()),
            args_digest: call.args_digest,
            args_size: call.args_size,
            aborted: false,
            resolution: answered,
            approval_id: approval.map(|approval| approval.approval_id),
            subject: call.subject.clone(),
            group: event_records::ChildGroup::from_name(call.tool_name.as_str()),
            environment: call.environment,
            remember_scopes: approval.map_or_else(event_records::BoundedVec::default, |approval| {
                approval.remember_scopes.clone()
            }),
            effects: call.effects,
            decision: call.decision,
            phase,
            attempt,
        };
        if tools.insert(call.tool_call_id, run).is_some() {
            return Err(corrupt("tool_ids"));
        }
    }
    if !approvals.is_empty() || !attempts.is_empty() {
        return Err(corrupt("orphan_tool_rows"));
    }
    Ok(tools)
}
