//! The life of one admitted child: approval, start, invocation and its durable end.
use crate::prelude::*;

use std::time::Duration;

use agent::{CallIdPrefix, OutputHandle, SubCallOutcome, Tool, ToolContext, ToolOutcome};
use session::{
    ToolDecision,
    re_exports::{
        ApprovalId, AttemptId, CaptureLoss, CaptureState, Effects, SeenFilesUpdate, ToolCapture,
        ToolDeadline, ToolStatus,
    },
};
use tokio::{
    sync::OwnedSemaphorePermit,
    time::{Instant, sleep_until},
};

use super::{
    admit::{Child, Route, is_read_only},
    error_outcome,
    intake::{AbortReason, Delivery, Intake},
    progress::DeltaProgress,
    service::ChildService,
};
use crate::{ApprovalVerdict, TurnFact, sub_call_status};

const CANCELLED: &str = "script cancelled";

/// How a child ended.
struct End {
    status: ToolStatus,
    outcome: ToolOutcome,
    /// `None` when it never started.
    duration: Option<Duration>,
    /// Fails the turn after the child closed.
    error: Option<Error>,
    /// Result memory, held until delivery.
    held: Option<OwnedSemaphorePermit>,
}

impl End {
    fn unstarted(status: ToolStatus, text: &str) -> Self {
        Self {
            status,
            outcome: error_outcome(text),
            duration: None,
            error: None,
            held: None,
        }
    }

    fn started(status: ToolStatus, text: &str, started: Instant, error: Option<Error>) -> Self {
        Self {
            duration: Some(started.elapsed()),
            error,
            ..Self::unstarted(status, text)
        }
    }
}

/// Drives one child to its committed end, then delivers the outcome to its ticket.
///
/// An error means its end is not durable, or the turn cannot continue after it.
pub(super) async fn lifecycle(
    service: &ChildService<'_, '_>,
    child: Child<'_>,
) -> Result<(), Error> {
    let End {
        status,
        outcome,
        duration,
        error,
        held,
    } = execute(service, &child).await?;
    let changes_world = !is_read_only(child.effects) && child.effects.bits() != 0;
    let partial_effects = if changes_world && duration.is_some() && status != ToolStatus::Ok {
        Effects::Possible
    } else {
        Effects::None
    };
    let capture = outcome.output().map(|output| ToolCapture {
        state: if outcome.truncated() {
            CaptureState::Capped
        } else {
            CaptureState::Complete
        },
        retained_start: 0,
        retained_bytes: output.size(),
        total_bytes: (!outcome.truncated()).then_some(output.size()),
        loss: outcome.truncated().then_some(CaptureLoss::Limit),
        inline: None,
    });
    let held = held.and_then(|held| Intake::trim(held, outcome.result()));
    let result = SubCallOutcome::new(
        child.id,
        sub_call_status(status),
        outcome.result().cloned(),
        outcome.output().map(|_| OutputHandle::grant(child.id)),
        outcome.summary(),
    );
    service
        .run
        .ports
        .port
        .commit(TurnFact::ToolCallCompleted {
            tool_call: child.id,
            status,
            outcome,
            duration,
            partial_effects,
            child_digest: None,
            capture,
            store_manifest: None,
            seen_files: SeenFilesUpdate::Unchanged,
            plan: None,
        })
        .await?;
    // An abandoned ticket counts as undelivered.
    let _gone = child.outcome.send(Delivery {
        outcome: result,
        held,
    });
    error.map_or(Ok(()), Err)
}

async fn execute(service: &ChildService<'_, '_>, child: &Child<'_>) -> Result<End, Error> {
    let intake = service.intake;
    let token = &intake.token;
    let port = service.run.ports.port;
    let tool = match &child.route {
        Route::Tool(tool) => *tool,
        Route::Refused(text) => {
            intake.abort(AbortReason::Permission, text.as_str());
            return Ok(End::unstarted(ToolStatus::NotPermitted, text));
        }
    };
    if token.is_cancelled() {
        return Ok(End::unstarted(ToolStatus::Cancelled, CANCELLED));
    }
    if child.decision == ToolDecision::NeedsApproval
        && let Some(end) = approve(service, child).await?
    {
        return Ok(end);
    }
    let Some(held) = intake.reserve_result(tool.descriptor()).await else {
        return Ok(End::unstarted(ToolStatus::Cancelled, CANCELLED));
    };
    let attempt =
        AttemptId::random().map_err(|error| turn_engine_err!(Entropy, "no attempt id", error))?;
    let started_fact = TurnFact::ToolCallStarted {
        tool_call: child.id,
        attempt,
        deadline: child.deadline,
        deadline_class: ToolDeadline::Native,
    };
    if let Err(error) = port
        .start_child(started_fact, child.environment.clone(), token.clone())
        .await
    {
        return match error.kind() {
            ErrorKind::WorkspaceBusy => Ok(End::unstarted(
                ToolStatus::WorkspaceBusy,
                "the workspace stayed busy",
            )),
            ErrorKind::ResourceBusy => Ok(End::unstarted(
                ToolStatus::ResourceBusy,
                "a shared resource stayed busy",
            )),
            ErrorKind::EnvironmentChanged => Ok(End::unstarted(
                ToolStatus::EnvironmentChanged,
                "the project's command environment changed while the call waited; nothing ran, and \
                 it can be called again",
            )),
            _ if token.is_cancelled() => Ok(End::unstarted(ToolStatus::Cancelled, CANCELLED)),
            _ => Err(error),
        };
    }
    let started = Instant::now();
    let cancelled = || {
        Ok(End::started(
            ToolStatus::Cancelled,
            CANCELLED,
            started,
            None,
        ))
    };
    if token.is_cancelled() {
        return cancelled();
    }
    let spool = match port.open_spool(child.id).await {
        Ok(spool) => spool,
        Err(error) => {
            let text = "the output spool is unavailable";
            return Ok(End::started(ToolStatus::Error, text, started, Some(error)));
        }
    };
    if token.is_cancelled() {
        return cancelled();
    }
    let end = invoke(service, child, tool, spool.as_ref(), started).await;
    Ok(End {
        held: Some(held),
        ..end
    })
}

/// Waits for the user with nothing held; returns an end unless approved. An approved call
/// goes on once the turn has its slots again.
async fn approve(service: &ChildService<'_, '_>, child: &Child<'_>) -> Result<Option<End>, Error> {
    let intake = service.intake;
    let port = service.run.ports.port;
    let approval =
        ApprovalId::random().map_err(|error| turn_engine_err!(Entropy, "no approval id", error))?;
    port.commit(TurnFact::ApprovalRequested {
        approval,
        tool_call: child.id,
        tool_name: child.name.clone(),
        effects: child.effects,
        args: child.args.clone(),
        diff: child.diff.clone(),
        remember_scopes: child.scopes.clone(),
    })
    .await?;
    port.delta(crate::TurnDelta::Phase {
        round: service.round,
        phase: crate::TurnPhase::AwaitingApproval,
    });
    child.work.wait();
    let verdict = tokio::select! {
        biased;
        () = intake.token.cancelled() => {
            // An answer that won the race stands; the start check still refuses the launch.
            port.cancel_approval(approval, intake.approval_cancel())
                .await?;
            port.await_approval(approval).await?
        }
        verdict = port.await_approval(approval) => verdict?,
    };
    if verdict == ApprovalVerdict::Approved {
        tokio::select! {
            biased;
            () = intake.token.cancelled() => {}
            taken = child.work.go_on() => taken.map_err(Error::from_agent)?,
        }
    }
    let name = &child.name;
    Ok(match verdict {
        ApprovalVerdict::Approved => intake
            .token
            .is_cancelled()
            .then(|| End::unstarted(ToolStatus::Cancelled, CANCELLED)),
        ApprovalVerdict::Denied { reason } => {
            let text = reason.map_or_else(
                || format!("{name}: the user denied this call"),
                |reason| format!("{name}: the user denied this call: {reason}"),
            );
            intake.abort(AbortReason::Permission, text.as_str());
            Some(End::unstarted(ToolStatus::Denied, &text))
        }
        ApprovalVerdict::TimedOut => {
            let text = format!("{name}: approval timed out");
            intake.abort(AbortReason::Permission, text.as_str());
            Some(End::unstarted(ToolStatus::ApprovalTimedOut, &text))
        }
        ApprovalVerdict::Interrupted => Some(End::unstarted(
            ToolStatus::Cancelled,
            "approval interrupted",
        )),
        ApprovalVerdict::CancelledByStop => {
            // The actor saw a Stop first. After a halt this only answers our own request.
            if !intake.halted() {
                service.run.cancel.cancel();
            }
            Some(End::unstarted(ToolStatus::Cancelled, CANCELLED))
        }
    })
}

/// Runs the tool under its deadline. The service's drain deadline bounds a hung tool.
async fn invoke(
    service: &ChildService<'_, '_>,
    child: &Child<'_>,
    tool: &dyn Tool,
    spool: &dyn agent::re_exports::OutputSpool,
    started: Instant,
) -> End {
    let intake = service.intake;
    let progress = DeltaProgress::new(service.run.ports.port, child.id);
    let token = intake.execution_token.child();
    let context = ToolContext::new(
        service.run.spec.session_id,
        child.id,
        service.tool_ports(),
        spool,
        &progress,
        token.clone(),
        std::time::Instant::now() + child.deadline,
    );
    let context = match &child.environment {
        Some(environment) => context.with_environment(environment.clone()),
        None => context,
    };
    let past_deadline = || {
        let text = format!(
            "{} ran past its deadline of {} s; recall(\"{}\") gives what it wrote before that",
            child.name,
            child.deadline.as_secs(),
            CallIdPrefix::short(child.id),
        );
        intake.abort(AbortReason::Deadline, text);
    };
    let mut invocation = tool.invoke(context, child.args.clone());
    let hard = started + child.deadline + service.run.spec.config.parts().tool_kill_grace;
    let (result, expired) = tokio::select! {
        biased;
        result = &mut invocation => (result, false),
        () = sleep_until(hard) => {
            past_deadline();
            token.cancel();
            (invocation.await, true)
        }
    };
    progress.flush();
    let (outcome, error) = match result {
        Ok(outcome) => (outcome, None),
        Err(error) => (
            error_outcome("native invocation failed"),
            Some(Error::from_agent(error)),
        ),
    };
    // Edits and writes run to completion, so theirs is the result that counts.
    let stoppable =
        is_read_only(child.effects) || child.effects.contains(event_records::Effect::RunProcess);
    let status = if expired {
        ToolStatus::TimedOut
    } else if intake.execution_token.is_cancelled() && stoppable {
        ToolStatus::Cancelled
    } else {
        crate::convert::tool_status_to_record(outcome.status())
    };
    if status == ToolStatus::TimedOut {
        past_deadline();
    }
    End {
        status,
        outcome,
        duration: Some(started.elapsed()),
        error,
        held: None,
    }
}
