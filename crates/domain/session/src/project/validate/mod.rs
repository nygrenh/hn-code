//! The validation table (S3-3 §4.4) for what one event can check against the state.
//!
//! Rows about work items and commit composition are in `commit::check`.
use crate::prelude::*;

use event_records::{BranchCause, ItemState as StoredState, SeenFilesUpdate, ToolStatus};
use id_base::TurnId;
use work_queue::FailureClass;

use crate::{
    ApprovalResolution, ApprovalState, Policy, RootSeed, SessionEvent as Event, SessionState,
    ToolDecision, ToolPhase, TurnEnd, TurnLineage, TurnStarted,
    failure::violated,
    state::{FollowUp, RunningTurn},
    tree::PlanTurn,
};

mod choice;
mod context;
mod plan;

/// Most blocks open at once in one turn.
const MAX_OPEN_BLOCKS: usize = 4;

pub(super) fn validate(state: &SessionState, event: &Event) -> Result<(), Error> {
    check_genesis(state, event)?;
    check_follow_up(state, event)?;
    context::check_summary_left(state, event)?;
    choice::check_left(state, event)?;
    match event {
        Event::SessionCreated(event) => {
            if event.master_id != state.key().master_id {
                return Err(violated(ValidationRule::ForeignMaster));
            }
            Ok(())
        }
        Event::TitleSet(_) | Event::StopApplied(_) | Event::Recovered(_) => Ok(()),
        Event::UserMessage(event) => plan::check_message(state, event),
        Event::PlanProposed(event) => plan::check_proposed(state, event),
        Event::PlanDecided(event) => plan::check_decided(state, event),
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
            let approval = event
                .approval_id
                .and_then(|id| state.approval(id))
                .ok_or_else(|| violated(ValidationRule::UnrememberedRule))?;
            let tool = state
                .running()
                .and_then(|run| run.tools().get(&approval.tool_call_id))
                .ok_or_else(|| violated(ValidationRule::UnrememberedRule))?;
            if !crate::policy::remember_matches(tool, &event.rule) {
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
            if !running.may_open(event.before_round) {
                return Err(violated(ValidationRule::InvalidSteerRound));
            }
            Ok(())
        }
        Event::TurnFinished(event) => {
            let running = running(state, event.turn_id)?;
            if !running.open_blocks.is_empty() {
                return Err(violated(ValidationRule::OpenBlockLeft));
            }
            if running.pending_approval().is_some() {
                return Err(violated(ValidationRule::PendingApprovalLeft));
            }
            if !running.tools.is_empty() {
                return Err(violated(ValidationRule::ToolCallLeft));
            }
            if running.open_round.is_some() {
                return Err(violated(ValidationRule::ModelCallLeft));
            }
            if !running.admission_closed {
                return Err(violated(ValidationRule::RoundAdmissionLeft));
            }
            if let Some(effects) = event.end.ending_effects()
                && (effects == work_queue::Effects::Possible) != running.world_changing_started()
            {
                return Err(violated(ValidationRule::TurnEffectsMismatch));
            }
            if running.rounds != event.rounds {
                return Err(violated(ValidationRule::RoundsMismatch));
            }
            Ok(())
        }
        Event::ModelCallStarted(event) => {
            let running = running(state, event.turn_id)?;
            if !running.may_open(event.round) {
                return Err(violated(ValidationRule::InvalidRound));
            }
            let in_effect = state
                .tree()
                .turn(event.turn_id)
                .and_then(|turn| turn.exit.root);
            if event.context_root_id != in_effect {
                return Err(violated(ValidationRule::ContextRootMismatch));
            }
            Ok(())
        }
        Event::ContextRootCreated(event) => context::check_created(state, &event.root),
        Event::ContextRootSelected(event) => context::check_selected(state, event),
        Event::ContextSummaryStarted(event) => {
            context::check_started(state, event)?;
            choice::check_used(state, event)
        }
        Event::SummaryChoiceAsked(event) => choice::check_asked(state, event),
        Event::SummaryChoiceResolved(event) => choice::check_resolved(state, event),
        Event::ContextSummaryFailed(event) => {
            context::check_open(state, event.summary_id).map(drop)
        }
        Event::ModelCallCompleted(event) => {
            if running(state, event.turn_id)?.open_round != Some(event.round) {
                return Err(violated(ValidationRule::NoOpenModelCall));
            }
            let tool_use = event.finish_reason == Some(event_records::FinishReason::ToolUse);
            if tool_use != (event.intent_count > 0)
                || (tool_use && event.status != event_records::ModelCallStatus::Ok)
            {
                return Err(violated(ValidationRule::InvalidRoundAdmission));
            }
            Ok(())
        }
        Event::RoundAdmissionClosed(event) => {
            let running = running(state, event.turn_id)?;
            if running.rounds != event.round
                || running.open_round.is_some()
                || running.admission_closed
                || !running.tools.is_empty()
                || event.admission.admitted != running.next_model_ordinal
                || event.admission.admitted > running.intent_count
                || (event.admission.admitted < running.intent_count
                    && (event.admission.cutoff
                        == Some(event_records::RoundCutoff::PermissionDenied))
                        != running.permission_cutoff)
                || (event.admission.cutoff.is_some()
                    != (event.admission.admitted < running.intent_count))
            {
                return Err(violated(ValidationRule::InvalidRoundAdmission));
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
            if state.tool_seen(event.tool_call_id) {
                return Err(violated(ValidationRule::DuplicateToolCall));
            }
            let valid = match &event.origin {
                event_records::ToolOrigin::Model { ordinal, .. } => {
                    running.rounds == event.round
                        && running.open_round.is_none()
                        && running.last_finish == Some(event_records::FinishReason::ToolUse)
                        && running.tools.is_empty()
                        && !running.admission_closed
                        && !running.permission_cutoff
                        && running.next_model_ordinal == *ordinal
                        && *ordinal < running.intent_count
                }
                event_records::ToolOrigin::Script {
                    parent, ordinal, ..
                } => running.tools.get(parent).is_some_and(|parent| {
                    parent.parent.is_none()
                        && parent.round == event.round
                        && parent.phase == ToolPhase::Running
                        && parent.decision == ToolDecision::Delegated
                        && !parent.aborted
                        && parent.digest.total == *ordinal
                        && *ordinal < u32::MAX
                }),
            };
            if !valid {
                return Err(violated(ValidationRule::InvalidToolCallOrder));
            }
            if !crate::policy::environment_fits(event.environment, event.effects) {
                return Err(violated(ValidationRule::DecisionMismatch));
            }
            let identity = crate::state::args_identity(&event.args);
            if identity != (event.args_digest, event.args_size) {
                return Err(violated(ValidationRule::DecisionMismatch));
            }
            let delegated = event.effects.contains(event_records::Effect::Delegates);
            if delegated || event.decision == ToolDecision::Delegated {
                if event.origin.parent().is_none()
                    && event.tool_name.as_str() == "run_script"
                    && event.effects
                        == event_records::EffectSet::default()
                            .with(event_records::Effect::Delegates)
                    && event.decision == ToolDecision::Delegated
                    && matches!(event.subject, event_records::ToolSubject::Delegated { .. })
                {
                    return Ok(());
                }
                return Err(violated(ValidationRule::DecisionMismatch));
            }
            if event.origin.parent().is_none()
                && (event.decision != ToolDecision::NotPermitted || event.effects.bits() != 0)
            {
                return Err(violated(ValidationRule::DecisionMismatch));
            }
            if matches!(event.subject, event_records::ToolSubject::Delegated { .. })
                || (event.subject == event_records::ToolSubject::Refusal)
                    != (event.decision == ToolDecision::NotPermitted && event.effects.bits() == 0)
            {
                return Err(violated(ValidationRule::DecisionMismatch));
            }
            check_decision(state.policy(), running, event)
        }
        Event::ToolCallStarted(event) => {
            let running = running(state, event.turn_id)?;
            let tool = tool(running, event.tool_call_id)?;
            if tool
                .parent
                .and_then(|id| running.tools.get(&id))
                .is_some_and(|parent| parent.aborted)
            {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            let deadline = if tool.decision == ToolDecision::Delegated {
                event_records::ToolDeadline::TurnBudget
            } else {
                event_records::ToolDeadline::Native
            };
            if event.deadline_class != deadline
                || event.deadline_ms == 0
                || event.environment != tool.environment
            {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            let allowed = match tool.phase {
                ToolPhase::Approved => true,
                ToolPhase::Requested => matches!(
                    tool.decision,
                    ToolDecision::AutoAllowed
                        | ToolDecision::RuleAllowed(_)
                        | ToolDecision::Delegated
                ),
                _ => false,
            };
            if !allowed {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            Ok(())
        }
        Event::ToolCallCompleted(event) => {
            use ToolStatus as S;
            let tool = tool(running(state, event.turn_id)?, event.tool_call_id)?;
            if tool.open_children != 0
                || event.environment != tool.environment
                || (event.status == S::EnvironmentChanged
                    && !tool.effects.contains(event_records::Effect::RunProcess))
                || (event.store_manifest.is_some()
                    && (tool.decision != ToolDecision::Delegated || event.status != ToolStatus::Ok))
                || (event.seen_files != SeenFilesUpdate::Unchanged
                    && (tool.decision != ToolDecision::Delegated || tool.attempt.is_none()))
            {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            if tool.decision == ToolDecision::Delegated {
                let mut expected = tool.digest.clone();
                if let Some(actual) = &event.child_digest {
                    expected.undelivered = actual.undelivered;
                    expected.unconsumed_reads = actual.unconsumed_reads;
                    expected.files = actual.files;
                    expected.unreleased_effects = actual.unreleased_effects;
                    expected.unreleased_first_names = actual.unreleased_first_names.clone();
                }
                if event.child_digest.as_ref() != Some(&expected)
                    || expected.undelivered > expected.total
                {
                    return Err(violated(ValidationRule::InvalidToolCallState));
                }
            } else if event.child_digest.is_some() {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            let expected_effects = if tool.decision == ToolDecision::Delegated {
                if tool.aborted && event.status == ToolStatus::Ok {
                    return Err(violated(ValidationRule::InvalidToolCallState));
                }
                tool.digest.partial_effects == event_records::Effects::Possible
                    || (event.status != ToolStatus::Ok && tool.digest.world_changing_started)
            } else {
                tool.phase == ToolPhase::Running
                    && tool.effects.bits() & !1 != 0
                    && event.status != ToolStatus::Ok
            };
            if (event.partial_effects == work_queue::Effects::Possible) != expected_effects {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            if let Some(capture) = &event.capture {
                if event.output.is_some() && capture.inline.is_some()
                    || event
                        .output
                        .as_ref()
                        .is_some_and(|blob| blob.size != capture.retained_bytes)
                    || (capture.retained_bytes != 0
                        && event.output.is_none()
                        && capture.inline.is_none())
                {
                    return Err(violated(ValidationRule::InvalidToolCallState));
                }
            } else if event.output.is_some() {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            if event.result.is_some()
                && (tool.phase != ToolPhase::Running || tool.decision == ToolDecision::Delegated)
            {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            if event.exit_code.is_some() && tool.phase != ToolPhase::Running {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            let prestart_failure = matches!(
                event.status,
                S::Cancelled
                    | S::Interrupted
                    | S::WorkspaceBusy
                    | S::ResourceBusy
                    | S::EnvironmentChanged
                    | S::Error
            );
            let allowed = match tool.phase {
                ToolPhase::Running => matches!(
                    event.status,
                    S::Ok | S::Error | S::TimedOut | S::Cancelled | S::Interrupted
                ),
                ToolPhase::Requested if tool.decision == ToolDecision::NotPermitted => matches!(
                    event.status,
                    S::NotPermitted | S::Error | S::Cancelled | S::Interrupted
                ),
                ToolPhase::Requested | ToolPhase::Approved => prestart_failure,
                ToolPhase::Refused => match tool.resolution {
                    Some(ApprovalResolution::Denied) => event.status == S::Denied,
                    Some(ApprovalResolution::TimedOut) => event.status == S::ApprovalTimedOut,
                    Some(ApprovalResolution::CancelledByStop) => event.status == S::Cancelled,
                    Some(ApprovalResolution::Interrupted) => {
                        matches!(event.status, S::Interrupted | S::Cancelled)
                    }
                    _ => false,
                },
                ToolPhase::AwaitingApproval => false,
            };
            if !allowed {
                return Err(violated(ValidationRule::InvalidToolCallState));
            }
            Ok(())
        }
        Event::ApprovalRequested(event) => {
            let running = running(state, event.turn_id)?;
            if state.approval_seen(event.approval_id) {
                return Err(violated(ValidationRule::DuplicateApproval));
            }
            let tool = tool(running, event.tool_call_id)?;
            if tool.phase != ToolPhase::Requested
                || tool.decision != ToolDecision::NeedsApproval
                || tool.effects != event.effects
                || event.environment != tool.environment
                || (event.args_digest, event.args_size) != (tool.args_digest, tool.args_size)
                || event
                    .remember_scopes
                    .iter()
                    .any(|scope| !crate::policy::scope_matches(scope, &tool.subject, tool.effects))
                || tool.name_digest
                    != integrity_base::BlobDigest::of(event.tool_name.as_str().as_bytes())
                || (tool.args_digest, tool.args_size)
                    != event.args.as_ref().map_or_else(
                        || {
                            (
                                integrity_base::BlobDigest::of(
                                    event.args_preview.as_str().as_bytes(),
                                ),
                                event.args_preview.as_str().len() as u64,
                            )
                        },
                        |blob| (blob.digest, blob.size),
                    )
                || tool
                    .parent
                    .and_then(|id| running.tools.get(&id))
                    .is_some_and(|parent| parent.aborted)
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
            let running = running(state, event.turn_id)?;
            let child = tool(running, event.tool_call_id)?;
            if child
                .parent
                .and_then(|id| running.tools.get(&id))
                .is_some_and(|parent| parent.aborted)
                && matches!(
                    event.resolution,
                    ApprovalResolution::Approved { .. }
                        | ApprovalResolution::Denied
                        | ApprovalResolution::TimedOut
                )
            {
                return Err(violated(ValidationRule::ApprovalMismatch));
            }
            if approval.turn_id != event.turn_id || approval.tool_call_id != event.tool_call_id {
                return Err(violated(ValidationRule::ApprovalMismatch));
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
            if state.open_action(event.item_id).is_none() {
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

/// Required follow-ups come next, in order; elsewhere those events are refused.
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
        (Some(FollowUp::PlanRoot { turn, root, plan }), Event::ContextRootCreated(event))
            if event.root.head.place.turn() == turn
                && event.root.head.id == root
                && event.root.seed == RootSeed::Plan(plan) =>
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
        (Some(FollowUp::PlanScript(call)), Event::ToolCallCompleted(event))
            if plan::completes(event, call) =>
        {
            Ok(())
        }
        (Some(follow_up), _) => Err(follow_up.missing()),
        (None, Event::UserMessage(_)) => Err(violated(ValidationRule::MisplacedUserMessage)),
        (None, Event::ActiveBranchSet(event)) if event.cause == BranchCause::BranchStarted => {
            Err(violated(ValidationRule::UnexpectedBranchCause))
        }
        (None, Event::ContextRootCreated(event))
            if matches!(event.root.seed, RootSeed::Plan(_)) =>
        {
            Err(violated(ValidationRule::MisplacedPlanRoot))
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
    // A root nobody has made yet is the one this turn's commit creates for its plan.
    let work = match event.lineage {
        TurnLineage::New => event.plan_id.map(|plan| PlanTurn {
            plan,
            new_root: event.start.root.filter(|root| tree.root(*root).is_none()),
        }),
        _ => None,
    };
    let (start, plan_id) = tree.inherited_start(event.parent_turn_id, event.lineage, work)?;
    if event.start != start {
        return Err(violated(ValidationRule::ContextStartMismatch));
    }
    if event.plan_id != plan_id {
        return Err(violated(ValidationRule::PlanMismatch));
    }
    Ok(())
}

/// Refusing is always consistent: only the engine knows its registry and offer set.
fn check_decision(
    policy: &Policy,
    running: &RunningTurn,
    event: &crate::ToolCallRequested,
) -> Result<(), Error> {
    if event.decision == ToolDecision::NotPermitted {
        return Ok(());
    }
    let decision = policy.evaluate_subject(
        running.mode(),
        event.tool_name.as_str(),
        event.effects,
        &event.subject,
        event.environment,
    );
    // A rule remembered after the engine decided leaves the stricter decision valid.
    let stricter = event.decision == ToolDecision::NeedsApproval
        && matches!(decision, ToolDecision::RuleAllowed(_));
    if event.decision == decision || stricter {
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

fn tool(running: &RunningTurn, call: id_base::ToolCallId) -> Result<&crate::ToolRun, Error> {
    running
        .tools()
        .get(&call)
        .ok_or_else(|| violated(ValidationRule::InvalidToolCallState))
}
