//! Rebuilds [`SessionState`] from projection rows on actor open (S3-3 §8.5 step 5).
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use id_base::ToolCallId;
use work_queue::{AttemptAction, AttemptState};

use crate::{
    ApprovalEntry, ApprovalResolution, ApprovalState, BlockState, Policy, RunningRows,
    SessionSnapshot, ToolCallState, TurnState, TurnTree,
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
        tree.set_active_leaf(summary.active_leaf);
        tree.check_links()?;
        let running = restore_running(snapshot, &tree)?;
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
            workspace: snapshot.workspace.clone(),
            open_actions: snapshot
                .open_actions
                .iter()
                .map(|action| {
                    let open = OpenAction {
                        action: action.action,
                        attempt: action.attempt_id,
                    };
                    (action.item_id, open)
                })
                .collect::<BTreeMap<_, _>>(),
            follow_ups: VecDeque::new(),
        })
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
        (None, None) => return Ok(None),
        (Some(turn), Some(rows)) => (turn, rows),
        _ => return Err(corrupt("running_rows")),
    };
    let mut running = RunningTurn::started(turn);
    running.rounds = turn.rounds;
    restore_progress(&mut running, rows);
    running.tools = restore_tools(snapshot, rows);
    running.pending_approval = snapshot
        .approvals
        .iter()
        .find(|approval| approval.turn_id == turn.turn_id && approval.resolution.is_none())
        .map(|approval| approval.approval_id);
    Ok(Some(running))
}

fn restore_progress(running: &mut RunningTurn, rows: &RunningRows) {
    for call in &rows.model_calls {
        if call.status.is_none() {
            running.open_round = Some(call.round);
        } else if call.round == running.rounds {
            running.last_finish = call.finish_reason;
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

fn restore_tools(snapshot: &SessionSnapshot, rows: &RunningRows) -> BTreeMap<ToolCallId, ToolRun> {
    let attempt_of = |call: ToolCallId| {
        snapshot
            .attempts
            .iter()
            .find(|attempt| {
                attempt.state == AttemptState::Started
                    && attempt.action == AttemptAction::Tool(call)
            })
            .map(|attempt| attempt.id)
    };
    rows.tool_calls
        .iter()
        .map(|call| {
            let answered = snapshot
                .approvals
                .iter()
                .find(|approval| approval.tool_call_id == call.tool_call_id)
                .and_then(|approval| approval.resolution);
            let phase = match (call.state, answered) {
                (ToolCallState::AwaitingApproval, _) => ToolPhase::AwaitingApproval,
                (ToolCallState::Running, _) => ToolPhase::Running,
                (ToolCallState::Completed, _) => ToolPhase::Completed,
                (ToolCallState::Requested, None) => ToolPhase::Requested,
                (ToolCallState::Requested, Some(ApprovalResolution::Approved { .. })) => {
                    ToolPhase::Approved
                }
                (ToolCallState::Requested, Some(_)) => ToolPhase::Refused,
            };
            let run = ToolRun {
                round: call.round,
                ordinal: call.ordinal,
                effects: call.effects,
                decision: call.decision,
                phase,
                attempt: if phase == ToolPhase::Running {
                    attempt_of(call.tool_call_id)
                } else {
                    None
                },
            };
            (call.tool_call_id, run)
        })
        .collect()
}
