//! Drives one script: serial intake, concurrent children, the budget and one drain deadline.
use crate::prelude::*;

use std::time::Duration;

use agent::{
    CallableSet, DelegatedTool, FORM_HEAD, FORM_LINE, KEPT_PREFIX, ReadLedger, ScriptContext,
    ScriptOptions, ScriptPorts, ScriptProposals, ScriptSource, ToolOutcome, ToolPorts,
    re_exports::BoxFuture,
};
use futures_util::{FutureExt, StreamExt, stream::FuturesUnordered};
use session::{
    PlanDraft,
    re_exports::{FailureClass, Mode, ToolCallId},
};
use tokio::time::{Instant, sleep_until};

use super::{
    Halt, Run, STEER_CUTOFF, admit,
    clock::Clock,
    error_outcome,
    intake::{AbortReason, Intake, Latch, invalid},
    native,
    parking::Parking,
    preview::PreviewOutput,
    proposal::StagedPlan,
};
use crate::ScriptResources;

async fn wait_deadline(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

pub(super) struct ChildService<'a, 'p> {
    pub(super) run: &'a Run<'p>,
    pub(super) intake: &'a Intake,
    pub(super) callables: &'a CallableSet,
    pub(super) parent: ToolCallId,
    pub(super) round: u32,
    pub(super) source: &'a ScriptSource,
    pub(super) ledger: Option<&'a dyn ReadLedger>,
}

impl ChildService<'_, '_> {
    /// The turn's ports, with what this script's branch has seen of the files.
    pub(super) fn tool_ports(&self) -> ToolPorts<'_> {
        ToolPorts {
            ledger: self.ledger,
            ..self.run.ports.tool_ports.clone()
        }
    }
}

/// What a finished script leaves for the parent's completion.
pub(super) struct ScriptEnd {
    pub(super) outcome: ToolOutcome,
    /// A child was refused or denied: the round admits nothing more.
    pub(super) denied: bool,
    pub(super) halt: Option<Halt>,
    pub(super) delivered: u32,
    pub(super) unconsumed_reads: u32,
    /// The plan it proposed, which counts only if the parent succeeds.
    pub(super) plan: Option<PlanDraft>,
}

/// Runs one started parent until the adapter returned and every child closed.
///
/// # Errors
///
/// The halt that ends the turn when cleanup outlived the drain deadline: children or
/// the adapter are then unresolved and the actor closes them from its own state.
pub(super) async fn run(
    run: &mut Run<'_>,
    round: u32,
    parent: ToolCallId,
    tool: &dyn DelegatedTool,
    script: (ScriptSource, ScriptOptions),
    callables: CallableSet,
    resources: &dyn ScriptResources,
) -> Result<ScriptEnd, Halt> {
    let parts = *run.spec.config.parts();
    let (intake, mut requests) = Intake::new(
        parts.max_pending_intent_bytes,
        parts.max_result_bytes_in_flight,
    );
    let clock = Clock::new(run.budget_deadline);
    let parking = Parking::new(run.ports.port.turn_slot(), &clock, &intake.token);
    let printed = PreviewOutput::new(resources, parent);
    let staged = StagedPlan::default();
    let grace = parts.stop_drain_deadline;
    let mut halt = None;
    // The adapter's return, and the latch it saw.
    let mut terminal: Option<(Result<ToolOutcome, agent::Error>, Option<Latch>)> = None;
    let mut drain = None;
    // The clock is closed by then, so this wait is credited apart.
    let mut retaken = Duration::ZERO;
    let resolved = {
        let service = ChildService {
            run,
            intake: &intake,
            callables: &callables,
            parent,
            round,
            source: &script.0,
            ledger: resources.ledger(),
        };
        let mut children: FuturesUnordered<BoxFuture<'_, Result<(), Error>>> =
            FuturesUnordered::new();
        let mut admission: Option<BoxFuture<'_, Result<Option<admit::Child<'_>>, Error>>> = None;
        let mut ordinal = 0_u32;
        let mut keys = std::collections::HashSet::new();
        let mut open = true;
        let mut helper_deadline = None;
        let script_work = parking.work();
        let context = ScriptContext::new(
            run.spec.session_id,
            parent,
            script.0.clone(),
            script.1,
            callables.clone(),
            ScriptPorts {
                sub_calls: &intake,
                reads: resources,
                store: resources,
                output: &printed,
                proposals: (run.spec.mode == Mode::Plan).then_some(&staged as &dyn ScriptProposals),
                files: resources.files(),
                work: &script_work,
            },
            intake.token.clone(),
        );
        let mut invocation = tool.invoke(context);
        let resolved = loop {
            if open && intake.token.is_cancelled() {
                open = false;
                clock.close();
                requests.close();
            }
            let idle = children.is_empty() && admission.is_none();
            if idle && helper_deadline.is_none() && intake.reason() == Some(AbortReason::Steer) {
                helper_deadline = Some(Instant::now() + grace);
            }
            if drain.is_none() && intake.execution_token.is_cancelled() {
                drain = Some(Instant::now() + grace);
            }
            if idle && terminal.is_some() {
                break true;
            }
            // Ends the turn; the first halt stands.
            let mut fail = |new: Halt| {
                intake.end_turn(halt.get_or_insert(new));
            };
            tokio::select! {
                biased;
                () = run.cancel.cancelled(), if !intake.halted() => fail(Halt::Stop),
                () = wait_deadline(clock.deadline()), if drain.is_none() => fail(Halt::budget()),
                () = wait_deadline(drain), if drain.is_some() => break false,
                () = wait_deadline(helper_deadline), if drain.is_none() && terminal.is_none() => {
                    fail(Halt::fail(FailureClass::Internal, "script did not stop for a steer"));
                }
                () = clock.changed(), if drain.is_none() => {}
                () = intake.token.cancelled(), if open => {}
                result = &mut invocation, if terminal.is_none() => {
                    let reason = if result.is_ok() { AbortReason::Ended } else { AbortReason::Failed };
                    terminal = Some((result, intake.latch()));
                    parking.end_script();
                    intake.abort(reason, "");
                }
                Some(result) = children.next(), if !children.is_empty() => {
                    if let Err(error) = result {
                        fail(Halt::from_error(error, &run.cancel));
                    }
                }
                admitted = admission_end(&mut admission), if admission.is_some() => {
                    admission = None;
                    match admitted {
                        Ok(Some(child)) => {
                            match ordinal.checked_add(1) {
                                Some(next) => ordinal = next,
                                None => fail(Halt::fail(
                                    FailureClass::Internal,
                                    "child ordinals are exhausted",
                                )),
                            }
                            let mut child: BoxFuture<'_, _> =
                                Box::pin(native::lifecycle(&service, child));
                            // The first poll takes the folder ticket, so tickets follow
                            // admission order.
                            match (&mut child).now_or_never() {
                                None => children.push(child),
                                Some(Ok(())) => {}
                                Some(Err(error)) => fail(Halt::from_error(error, &run.cancel)),
                            }
                        }
                        Ok(None) => {}
                        Err(error) => fail(Halt::from_error(error, &run.cancel)),
                    }
                }
                Some(request) = requests.recv(), if open && admission.is_none() => {
                    if keys.insert(request.request.key()) {
                        admission = Some(Box::pin(admit::admit(
                            &service,
                            ordinal,
                            request,
                            parking.work(),
                        )));
                    } else {
                        let text = "duplicate child correlation key";
                        let _gone = request.reply.send(Err(invalid(text)));
                        intake.abort(AbortReason::Failed, text);
                    }
                }
            }
        };
        // A script that ended while it was parked leaves the turn without its slot.
        if resolved && halt.is_none() {
            let since = Instant::now();
            halt = tokio::select! {
                biased;
                () = run.cancel.cancelled() => Some(Halt::Stop),
                taken = script_work.go_on() => taken
                    .err()
                    .map(|error| Halt::from_error(Error::from_agent(error), &run.cancel)),
            };
            retaken = since.elapsed();
        }
        resolved
    };
    let (budget, paused) = clock.finish();
    let (budget, paused) = (budget + retaken, paused + retaken);
    run.budget_deadline = budget;
    run.paused += paused;
    run.drain_deadline = Some(drain.unwrap_or_else(|| Instant::now() + grace));
    let Some((result, seen)) = terminal.filter(|_| resolved) else {
        run.drain_timed_out = true;
        return Err(halt.unwrap_or_else(|| {
            Halt::fail(FailureClass::Internal, "script cleanup is unresolved")
        }));
    };
    if run.cancel.is_cancelled() {
        halt.get_or_insert(Halt::Stop);
    }
    let outcome = match result {
        Ok(outcome) => outcome,
        // The first reason to end stands; an error after it is part of the cleanup.
        Err(_after_cutoff) if seen.is_some() => ToolOutcome::new(agent::ToolStatus::Cancelled, ""),
        Err(error) => {
            let error = Error::from_agent(error);
            let outcome = error_outcome(&format!("the script could not run: {}", error.message()));
            halt.get_or_insert_with(|| Halt::from_error(error, &run.cancel));
            outcome
        }
    };
    let mut outcome = conclude(outcome, intake.latch());
    // A stop or a denial can also come while the script is closing.
    if intake.halted() || intake.denied() {
        outcome = without(outcome, &[FORM_HEAD, FORM_LINE]);
    }
    if outcome.output_preview().is_empty() {
        outcome = outcome.with_preview(printed.text());
    }
    Ok(ScriptEnd {
        outcome,
        denied: intake.denied(),
        halt,
        delivered: intake.delivered(),
        unconsumed_reads: intake.unconsumed_reads(),
        plan: staged.into_draft(),
    })
}

/// Applies the first abort reason to the adapter's outcome, keeping its text.
fn conclude(outcome: ToolOutcome, latch: Option<Latch>) -> ToolOutcome {
    let Some(Latch { reason, detail }) = latch else {
        return outcome;
    };
    // Nobody asked for the form of some data after a stop or a denial.
    let hidden: &[&str] = match reason {
        AbortReason::Ended | AbortReason::Failed => &[],
        // The next turn begins with a note that names the kept results.
        AbortReason::Halt => &[KEPT_PREFIX, FORM_HEAD, FORM_LINE],
        AbortReason::Permission | AbortReason::Deadline | AbortReason::Steer => {
            &[FORM_HEAD, FORM_LINE]
        }
    };
    let outcome = without(outcome, hidden);
    let failed = |message: &str| agent::ToolStatus::Error {
        message: message.to_owned(),
    };
    let (status, lead) = match reason {
        AbortReason::Ended => return outcome,
        AbortReason::Failed => match outcome.status() {
            agent::ToolStatus::Ok | agent::ToolStatus::Cancelled => {
                let lead = if detail.is_empty() {
                    "script aborted".to_owned()
                } else {
                    detail
                };
                (failed(&lead), lead)
            }
            // The adapter already says how its script failed.
            agent::ToolStatus::Error { .. } | agent::ToolStatus::TimedOut => return outcome,
        },
        AbortReason::Permission => (
            failed(&detail),
            format!(
                "script ended: {detail}. Respect this: do not attempt the same effect another way"
            ),
        ),
        AbortReason::Deadline => (
            agent::ToolStatus::TimedOut,
            format!("script ended: {detail}"),
        ),
        AbortReason::Halt => {
            return super::ended_as(outcome, agent::ToolStatus::Cancelled, &detail);
        }
        AbortReason::Steer => (agent::ToolStatus::Cancelled, STEER_CUTOFF.to_owned()),
    };
    super::ended_as(outcome, status, &lead)
}

/// Drops the lines of the summary that begin with one of `prefixes`.
fn without(outcome: ToolOutcome, prefixes: &[&str]) -> ToolOutcome {
    let is_kept = |line: &&str| !prefixes.iter().any(|prefix| line.starts_with(prefix));
    let summary = outcome.summary();
    if summary.lines().all(|line| is_kept(&line)) {
        return outcome;
    }
    let said: Vec<_> = summary.lines().filter(is_kept).collect();
    let said = said.join("\n");
    outcome.with_summary(said)
}

async fn admission_end<'a>(
    admission: &mut Option<BoxFuture<'a, Result<Option<admit::Child<'a>>, Error>>>,
) -> Result<Option<admit::Child<'a>>, Error> {
    match admission {
        Some(admission) => admission.await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests;
