//! The validation table (S3-3 §4.4) for what one event can check against the state.
//!
//! Rows about work items and commit composition are in `commit::check`.
use crate::prelude::*;

use event_records::{BranchCause, ItemState as StoredState, ToolStatus};
use id_base::TurnId;
use work_queue::{Effect, FailureClass};

use crate::{
    ApprovalResolution, ApprovalState, Policy, SessionEvent as Event, SessionState, ToolDecision,
    ToolPhase, TurnEnd, TurnLineage, TurnStarted,
    convert::effect_to_record,
    failure::violated,
    state::{FollowUp, RunningTurn},
};

/// Most blocks open at once in one turn.
const MAX_OPEN_BLOCKS: usize = 4;

pub(super) fn validate(state: &SessionState, event: &Event) -> Result<(), Error> {
    check_genesis(state, event)?;
    check_follow_up(state, event)?;
    match event {
        Event::SessionCreated(event) => {
            if event.master_id != state.key().master_id {
                return Err(violated(ValidationRule::ForeignMaster));
            }
            Ok(())
        }
        Event::TitleSet(_)
        | Event::StopApplied(_)
        | Event::Recovered(_)
        | Event::UserMessage(_) => Ok(()),
        Event::PolicySet(event) => state.policy().check_set(event),
        Event::AllowRuleAdded(event) => {
            let remembered = event
                .approval_id
                .and_then(|id| state.approval(id))
                .is_some_and(|approval| {
                    approval.state
                        == ApprovalState::Resolved(ApprovalResolution::Approved {
                            remember_rule_id: Some(event.rule.id),
                        })
                });
            if !remembered {
                return Err(violated(ValidationRule::UnrememberedRule));
            }
            state.policy().check_add(&event.rule)
        }
        Event::ActiveBranchSet(event) => {
            if state.tree().turn(event.leaf_turn_id).is_none() {
                return Err(violated(ValidationRule::UnknownLeaf));
            }
            Ok(())
        }
        Event::TurnStarted(event) => check_turn_started(state, event),
        Event::SteerDelivered(event) => {
            let running = running(state, event.turn_id)?;
            if running.open_round.is_some()
                || Some(event.before_round) != running.rounds.checked_add(1)
            {
                return Err(violated(ValidationRule::InvalidSteerRound));
            }
            Ok(())
        }
        Event::TurnFinished(event) => {
            let running = running(state, event.turn_id)?;
            if !running.open_blocks.is_empty() {
                return Err(violated(ValidationRule::OpenBlockLeft));
            }
            if running.pending_approval.is_some() {
                return Err(violated(ValidationRule::PendingApprovalLeft));
            }
            if running
                .tools
                .values()
                .any(|tool| tool.phase != ToolPhase::Completed)
            {
                return Err(violated(ValidationRule::ToolCallLeft));
            }
            if running.open_round.is_some() {
                return Err(violated(ValidationRule::ModelCallLeft));
            }
            if running.rounds != event.rounds {
                return Err(violated(ValidationRule::RoundsMismatch));
            }
            Ok(())
        }
        Event::ModelCallStarted(event) => {
            let running = running(state, event.turn_id)?;
            if running.open_round.is_some() || Some(event.round) != running.rounds.checked_add(1) {
                return Err(violated(ValidationRule::InvalidRound));
            }
            Ok(())
        }
        Event::ModelCallCompleted(event) => {
            if running(state, event.turn_id)?.open_round != Some(event.round) {
                return Err(violated(ValidationRule::NoOpenModelCall));
            }
            Ok(())
        }
        Event::BlockStarted(event) => {
            let running = running(state, event.turn_id)?;
            if running.open_blocks.len() >= MAX_OPEN_BLOCKS {
                return Err(violated(ValidationRule::TooManyOpenBlocks));
            }
            if running.seen_blocks.contains(&event.block_id) {
                return Err(violated(ValidationRule::DuplicateBlock));
            }
            if running.open_round != Some(event.round) || running.next_ordinal != event.ordinal {
                return Err(violated(ValidationRule::InvalidBlockOrder));
            }
            Ok(())
        }
        Event::BlockCompleted(event) => check_block_open(state, event.turn_id, event.block_id),
        Event::BlockAborted(event) => check_block_open(state, event.turn_id, event.block_id),
        Event::ToolCallRequested(event) => {
            let running = running(state, event.turn_id)?;
            if running.tools.contains_key(&event.tool_call_id) {
                return Err(violated(ValidationRule::DuplicateToolCall));
            }
            let in_round = running.open_round == Some(event.round)
                || (running.rounds == event.round
                    && running.open_round.is_none()
                    && running.last_finish == Some(event_records::FinishReason::ToolUse));
            let used = running
                .tools
                .values()
                .any(|tool| tool.round == event.round && tool.ordinal == event.ordinal);
            if !in_round || used {
                return Err(violated(ValidationRule::InvalidToolCallOrder));
            }
            check_decision(state.policy(), running, event.effects, event.decision)
        }
        Event::ToolCallStarted(event) => {
            let tool = tool(running(state, event.turn_id)?, event.tool_call_id)?;
            let allowed = match tool.phase {
                ToolPhase::Approved => true,
                ToolPhase::Requested => matches!(
                    tool.decision,
                    ToolDecision::AutoAllowed | ToolDecision::RuleAllowed(_)
                ),
                _ => false,
            };
            if !allowed {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            Ok(())
        }
        Event::ToolCallCompleted(event) => {
            let tool = tool(running(state, event.turn_id)?, event.tool_call_id)?;
            let allowed = match tool.phase {
                ToolPhase::Running => true,
                ToolPhase::Requested | ToolPhase::Approved | ToolPhase::Refused => matches!(
                    event.status,
                    ToolStatus::NotPermitted
                        | ToolStatus::Denied
                        | ToolStatus::ApprovalTimedOut
                        | ToolStatus::Cancelled
                        | ToolStatus::Interrupted
                        | ToolStatus::WorkspaceBusy
                        | ToolStatus::ResourceBusy
                ),
                ToolPhase::AwaitingApproval | ToolPhase::Completed => false,
            };
            if !allowed {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            Ok(())
        }
        Event::ApprovalRequested(event) => {
            let running = running(state, event.turn_id)?;
            if state.approval(event.approval_id).is_some() {
                return Err(violated(ValidationRule::DuplicateApproval));
            }
            let tool = tool(running, event.tool_call_id)?;
            if running.pending_approval.is_some()
                || tool.phase != ToolPhase::Requested
                || tool.decision != ToolDecision::NeedsApproval
                || tool.effects != event.effects
            {
                return Err(violated(ValidationRule::InvalidApprovalRequest));
            }
            Ok(())
        }
        Event::ApprovalResolved(event) => {
            let approval = state
                .approval(event.approval_id)
                .ok_or_else(|| violated(ValidationRule::ApprovalMismatch))?;
            approval.ensure_pending()?;
            if approval.turn_id != event.turn_id || approval.tool_call_id != event.tool_call_id {
                return Err(violated(ValidationRule::ApprovalMismatch));
            }
            Ok(())
        }
        Event::WorkspacePrepared(event) => {
            if state.workspace().is_some() {
                return Err(violated(ValidationRule::WorkspaceAlreadyPrepared));
            }
            if state.project() != Some(event.project_id) {
                return Err(violated(ValidationRule::ForeignProject));
            }
            Ok(())
        }
        Event::WorkspaceActionStarted(event) => {
            if state.open_action(event.item_id).is_some() {
                return Err(violated(ValidationRule::DuplicateWorkspaceAction));
            }
            Ok(())
        }
        Event::WorkspaceActionFinished(event) => {
            if state
                .open_action(event.item_id)
                .is_none_or(|open| open.action != event.action)
            {
                return Err(violated(ValidationRule::NoStartedWorkspaceAction));
            }
            Ok(())
        }
        Event::StopRequested(event) => {
            let terminal = |target: StoredState| {
                !matches!(
                    target,
                    StoredState::Queued | StoredState::Running | StoredState::Stopping
                )
            };
            if event
                .targets
                .iter()
                .any(|target| terminal(target.prior) && target.prior != target.result)
            {
                return Err(violated(ValidationRule::InvalidStopTarget));
            }
            Ok(())
        }
    }
}

fn check_genesis(state: &SessionState, event: &Event) -> Result<(), Error> {
    match (state.head_seq(), event) {
        (None, Event::SessionCreated(_)) => Ok(()),
        (None, _) => Err(violated(ValidationRule::MissingGenesis)),
        (Some(_), Event::SessionCreated(_)) => Err(violated(ValidationRule::MisplacedGenesis)),
        (Some(_), _) => Ok(()),
    }
}

/// A `TurnStarted`'s follow-ups come next, in order; elsewhere those events are refused.
fn check_follow_up(state: &SessionState, event: &Event) -> Result<(), Error> {
    match (state.follow_up(), event) {
        (Some(FollowUp::UserMessage(turn)), Event::UserMessage(event)) if event.turn_id == turn => {
            Ok(())
        }
        (Some(FollowUp::BranchSet(turn)), Event::ActiveBranchSet(event))
            if event.leaf_turn_id == turn && event.cause == BranchCause::BranchStarted =>
        {
            Ok(())
        }
        (Some(FollowUp::NoProfileFailure(turn)), Event::TurnFinished(event))
            if event.turn_id == turn
                && matches!(
                    event.end,
                    TurnEnd::Failed {
                        class: FailureClass::NoProfile,
                        ..
                    }
                ) =>
        {
            Ok(())
        }
        (Some(follow_up), _) => Err(follow_up.missing()),
        (None, Event::UserMessage(_)) => Err(violated(ValidationRule::MisplacedUserMessage)),
        (None, Event::ActiveBranchSet(event)) if event.cause == BranchCause::BranchStarted => {
            Err(violated(ValidationRule::UnexpectedBranchCause))
        }
        (None, _) => Ok(()),
    }
}

fn check_turn_started(state: &SessionState, event: &TurnStarted) -> Result<(), Error> {
    if let Some(running) = state.running() {
        return Err(violated(
            if event.parent_turn_id == Some(running.turn_id()) {
                ValidationRule::RunningParent
            } else {
                ValidationRule::TurnAlreadyRunning
            },
        ));
    }
    let tree = state.tree();
    if tree.turn(event.turn_id).is_some() || tree.turn_of_item(event.item_id).is_some() {
        return Err(violated(ValidationRule::DuplicateTurn));
    }
    if let Some(parent) = event.parent_turn_id
        && tree.turn(parent).is_none()
    {
        return Err(violated(ValidationRule::UnknownParent));
    }
    if let TurnLineage::Regenerate { supersedes }
    | TurnLineage::Edit { supersedes }
    | TurnLineage::Retry { supersedes, .. } = event.lineage
    {
        let superseded = tree
            .turn(supersedes)
            .ok_or_else(|| violated(ValidationRule::UnknownSupersedes))?;
        if superseded.parent_turn_id != event.parent_turn_id {
            return Err(violated(ValidationRule::SupersedesDifferentParent));
        }
    }
    Ok(())
}

/// Refusing is always consistent: only the engine knows its registry and offer set.
fn check_decision(
    policy: &Policy,
    running: &RunningTurn,
    effects: event_records::EffectSet,
    decision: ToolDecision,
) -> Result<(), Error> {
    let offered = Policy::offered(running.mode(), effects);
    let reads_only = effects.bits()
        & !event_records::EffectSet::default()
            .with(effect_to_record(Effect::ReadWorkspace))
            .bits()
        == 0;
    let consistent = match decision {
        ToolDecision::NotPermitted => true,
        ToolDecision::AutoAllowed => reads_only,
        ToolDecision::NeedsApproval => offered,
        ToolDecision::RuleAllowed(rule) => {
            offered
                && policy
                    .is_live(rule)
                    .is_some_and(|rule| effects.contains(effect_to_record(rule.effect)))
        }
    };
    if consistent {
        Ok(())
    } else {
        Err(violated(ValidationRule::DecisionMismatch))
    }
}

fn check_block_open(
    state: &SessionState,
    turn: TurnId,
    block: id_base::BlockId,
) -> Result<(), Error> {
    if !running(state, turn)?.open_blocks.contains(&block) {
        return Err(violated(ValidationRule::BlockNotOpen));
    }
    Ok(())
}

fn running(state: &SessionState, turn: TurnId) -> Result<&RunningTurn, Error> {
    state
        .running()
        .filter(|running| running.turn_id() == turn)
        .ok_or_else(|| violated(ValidationRule::TurnNotRunning))
}

fn tool(running: &RunningTurn, call: id_base::ToolCallId) -> Result<crate::ToolRun, Error> {
    running
        .tools()
        .get(&call)
        .copied()
        .ok_or_else(|| violated(ValidationRule::InvalidToolCallState))
}
