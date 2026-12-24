//! Model parents and native children have separate execution paths.
use crate::prelude::*;

use agent::{CallableSet, Dispatch, Presence, ToolComposition, ToolOutcome};
use session::{
    Policy, ToolDecision,
    re_exports::{
        AttemptId, BoundedText, EffectSet, Effects, FileCounts, Mode, RoundAdmission, RoundCutoff,
        SeenFilesUpdate, ToolCallId, ToolDeadline, ToolOrigin, ToolStatus, ToolSubject,
    },
};
use tokio::time::{Instant, timeout_at};

use super::{Halt, Run, round::ModelCall};
use crate::{TurnFact, effect_set_to_record};

mod admit;
mod clock;
mod envelope;
mod intake;
mod native;
mod parking;
mod preview;
mod progress;
mod proposal;
mod schema;
mod service;

pub(crate) use intake::{MAX_INTENT_BYTES, MAX_RESULT_BYTES};

const STEER_CUTOFF: &str = "steer received; script ended at a call boundary";

/// The native tools a script may call in `mode`.
pub(crate) fn callables(tools: &ToolComposition, mode: Mode) -> Result<CallableSet, Error> {
    tools
        .callables(|tool| Policy::offered(mode, effect_set_to_record(tool.effects())))
        .map_err(Error::from_agent)
}

/// The system prompt text that teaches scripts to call the native tools.
///
/// It lists what any mode offers, so a mode change keeps the prompt, and with it the
/// provider's cache. Deterministic for one tool set; the actor adds it to every turn's prompt.
///
/// # Errors
///
/// [`ErrorKind::Agent`] when the set cannot be composed or rendered. No side effects.
pub fn script_prompt(tools: &ToolComposition) -> Result<String, Error> {
    // `Policy::offered` allows in this mode whatever another one allows.
    let callables = callables(tools, Mode::Agent)?;
    tools.prompt_fragment(&callables).map_err(Error::from_agent)
}

impl Run<'_> {
    /// Admits the round's calls in order, then records how many were admitted.
    pub(super) async fn run_tools(
        &mut self,
        round: u32,
        calls: Vec<ModelCall>,
    ) -> Result<(), Halt> {
        let total = u32::try_from(calls.len())
            .map_err(|_error| Halt::invalid_response("too many intents"))?;
        let mut admitted = 0;
        let mut cutoff = None;
        for call in calls {
            if !self
                .guard(self.ports.port.pending_steer())
                .await?
                .is_empty()
            {
                cutoff = Some(RoundCutoff::Steer);
                break;
            }
            if self.run_parent(round, admitted, call).await? {
                admitted += 1;
                cutoff = Some(RoundCutoff::PermissionDenied);
                break;
            }
            admitted += 1;
        }
        self.commit(TurnFact::RoundAdmissionClosed {
            round,
            admission: RoundAdmission {
                admitted,
                cutoff: (admitted < total).then_some(cutoff.unwrap_or(RoundCutoff::Failure)),
            },
        })
        .await
    }

    /// Why the model may not call `name` directly, and what to do instead.
    fn refusal(&self, name: &str, route: &Dispatch<'_>) -> String {
        if self.offered.is_empty() {
            return format!("{name}: no tools are available with this model");
        }
        let only = "tools are only available inside run_script";
        let Dispatch::Native(tool) = route else {
            return format!("unknown tool '{name}'; {only}, the one tool you can call");
        };
        let tool = tool.descriptor();
        if !Policy::offered(self.spec.mode, effect_set_to_record(tool.effects())) {
            return format!("{only}, and {name} is not permitted in this mode");
        }
        let args: Vec<String> = tool
            .signature()
            .into_iter()
            .flat_map(|signature| signature.input())
            .filter(|field| field.presence() == Presence::Required)
            .map(|field| format!("{}=...", field.name()))
            .collect();
        format!("{only}; use await tools.{name}({})", args.join(", "))
    }

    /// Runs one model call to its durable end. True when a child was refused or denied.
    async fn run_parent(
        &mut self,
        round: u32,
        ordinal: u32,
        call: ModelCall,
    ) -> Result<bool, Halt> {
        let name = call.tool_name.as_str();
        let offered = self.offered.contains(&call.tool_name);
        let accepted = match self.ports.tools.dispatch(name) {
            Dispatch::Delegated(tool) if offered => envelope::parse(&call.args)
                .map(|script| (tool, script))
                .map_err(|text| (ToolStatus::Error, text)),
            route => Err((ToolStatus::NotPermitted, self.refusal(name, &route))),
        };
        let script = accepted.as_ref().ok().map(|(_, script)| script);
        let id = call.tool_call;
        let origin = ToolOrigin::Model {
            provider_call_id: BoundedText::truncated(call.provider_call_id.as_str()),
            ordinal,
        };
        self.commit(TurnFact::ToolCallRequested {
            tool_call: id,
            round,
            origin,
            tool_name: call.tool_name.clone(),
            args: call.args,
            subject: if script.is_some() {
                ToolSubject::Delegated {
                    short_description: script
                        .and_then(|script| script.short_description.as_deref())
                        .map_or_else(BoundedText::default, BoundedText::truncated),
                }
            } else {
                ToolSubject::Refusal
            },
            effects: if script.is_some() {
                EffectSet::default().with(event_records::Effect::Delegates)
            } else {
                EffectSet::default()
            },
            decision: if script.is_some() {
                ToolDecision::Delegated
            } else {
                ToolDecision::NotPermitted
            },
            environment: None,
        })
        .await?;
        let (tool, script) = match accepted {
            Ok(accepted) => accepted,
            Err((status, text)) => {
                self.commit(refused(id, status, &text)).await?;
                return Ok(false);
            }
        };
        let envelope::ScriptCall {
            source,
            short_description: _,
            options,
        } = script;
        let attempt = AttemptId::random().map_err(|error| {
            Halt::from_error(
                turn_engine_err!(Entropy, "no attempt id", error),
                &self.cancel,
            )
        })?;
        self.commit(TurnFact::ToolCallStarted {
            tool_call: id,
            attempt,
            deadline: self
                .budget_deadline
                .saturating_duration_since(Instant::now()),
            deadline_class: ToolDeadline::TurnBudget,
        })
        .await?;
        let resources = self.guard(self.ports.port.open_script(id)).await?;
        let callables = callables(self.ports.tools, self.spec.mode)
            .map_err(|error| Halt::from_error(error, &self.cancel))?;
        let maybe_encoded_twice = envelope::looks_double_encoded(&source);
        let started = Instant::now();
        let ended = service::run(
            self,
            round,
            id,
            tool,
            (source, options),
            callables,
            resources.as_ref(),
        )
        .await;
        let service::ScriptEnd {
            outcome,
            denied,
            mut halt,
            delivered,
            unconsumed_reads,
            plan,
        } = ended?;
        let report = outcome.script_report().cloned();
        let deadline = self.closing_deadline();
        let ending = halt.is_some();
        let closing = async {
            let mut outcome = outcome;
            let mut digest = self.ports.port.child_digest(id).await?;
            if delivered > digest.total {
                return Err(turn_engine_err!(
                    Port,
                    "durable child count is inconsistent"
                ));
            }
            digest.undelivered = digest.total.saturating_sub(delivered);
            digest.unconsumed_reads = unconsumed_reads;
            digest.files = resources
                .files()
                .map(|files| file_counts(files.counts()))
                .unwrap_or_default();
            if let Some(report) = report {
                if report.undelivered() > digest.total || report.unconsumed_reads() > digest.total {
                    return Err(turn_engine_err!(
                        Port,
                        "script report disagrees with durable children"
                    ));
                }
                // The adapter may have dropped results the engine counts as delivered.
                digest.undelivered = digest.undelivered.max(report.undelivered());
                digest.unconsumed_reads = digest.unconsumed_reads.max(report.unconsumed_reads());
                digest.unreleased_effects = report.unreleased_effects();
                digest.unreleased_first_names = session::re_exports::BoundedVec::new(
                    report
                        .unreleased_first_names()
                        .iter()
                        .map(|name| BoundedText::truncated(name))
                        .collect(),
                )
                .map_err(|error| {
                    turn_engine_err!(Port, "script report names exceed storage bound", error)
                })?;
            }
            if !digest.counts_consistent(0) {
                return Err(turn_engine_err!(
                    Port,
                    "script digest counts are inconsistent"
                ));
            }
            if self.cancel.is_cancelled() {
                halt.get_or_insert(Halt::Stop);
            }
            if halt.is_none()
                && outcome.status() == &agent::ToolStatus::Ok
                && !self.ports.port.pending_steer().await?.is_empty()
            {
                outcome = ended_as(outcome, agent::ToolStatus::Cancelled, STEER_CUTOFF);
            }
            if self.cancel.is_cancelled() {
                halt.get_or_insert(Halt::Stop);
            }
            if halt.is_some() && outcome.status() == &agent::ToolStatus::Ok {
                outcome = ended_as(outcome, agent::ToolStatus::Cancelled, "turn ended");
            }
            if maybe_encoded_twice
                && digest.total == 0
                && outcome.status() == &agent::ToolStatus::Ok
            {
                let text = format!(
                    "{}\nThe source is one string or object literal, so no call ran. \
                    If it was encoded twice, send the Python text itself in code.",
                    outcome.summary()
                );
                outcome = outcome.with_summary(text.trim_start());
            }
            let status = crate::convert::tool_status_to_record(outcome.status());
            let sealed = resources
                .seal(status == ToolStatus::Ok && halt.is_none())
                .await?;
            Ok::<_, Error>((digest, status, sealed, outcome))
        };
        let closing = if ending {
            timeout_at(deadline, closing).await.ok()
        } else {
            self.close_running(closing).await
        };
        let (digest, status, sealed, mut outcome) = match closing {
            Some(Ok(evidence)) => evidence,
            Some(Err(error)) => {
                return Err(halt.unwrap_or_else(|| Halt::from_error(error, &self.cancel)));
            }
            None => {
                self.drain_timed_out = true;
                return Err(halt.unwrap_or_else(|| {
                    if self.cancel.is_cancelled() {
                        Halt::Stop
                    } else {
                        Halt::fail(
                            session::re_exports::FailureClass::Internal,
                            "parent evidence closure timed out",
                        )
                    }
                }));
            }
        };
        // A budget spent while the parent closed ends the turn, so its success does not count.
        let (mut status, mut manifest) = (status, sealed.manifest);
        if halt.is_none() && Instant::now() >= self.budget_deadline {
            halt = Some(Halt::budget());
            if status == ToolStatus::Ok {
                outcome = ended_as(outcome, agent::ToolStatus::Cancelled, "turn ended");
                (status, manifest) = (ToolStatus::Cancelled, None);
            }
        }
        if let Some(output) = sealed.output {
            outcome = outcome.with_output(output);
        }
        let fact = TurnFact::ToolCallCompleted {
            tool_call: id,
            status,
            outcome,
            duration: Some(started.elapsed()),
            partial_effects: if digest.partial_effects
                == session::re_exports::RecordEffects::Possible
                || (status != ToolStatus::Ok && digest.world_changing_started)
            {
                Effects::Possible
            } else {
                Effects::None
            },
            child_digest: Some(digest),
            capture: sealed.capture,
            store_manifest: manifest,
            seen_files: sealed.seen_files,
            plan: plan.filter(|_| status == ToolStatus::Ok),
        };
        let acked = if halt.is_some() {
            self.commit_closing(fact).await
        } else {
            let committed = self.close_running(self.ports.port.commit(fact)).await;
            matches!(committed, Some(Ok(())))
        };
        if !acked {
            self.drain_timed_out = true;
            return Err(halt.unwrap_or_else(|| {
                Halt::fail(
                    session::re_exports::FailureClass::Internal,
                    "parent completion is unresolved",
                )
            }));
        }
        if let Some(halt) = halt {
            return Err(halt);
        }
        self.drain_deadline = None;
        Ok(denied)
    }
}

fn error_outcome(text: &str) -> ToolOutcome {
    ToolOutcome::new(
        agent::ToolStatus::Error {
            message: text.to_owned(),
        },
        text,
    )
}

/// Ends a script as `status`, putting `lead` before what the adapter reported.
fn ended_as(outcome: ToolOutcome, status: agent::ToolStatus, lead: &str) -> ToolOutcome {
    let summary = match outcome.summary() {
        "" => lead.to_owned(),
        said => format!("{lead}\n{said}"),
    };
    outcome.with_status(status).with_summary(summary)
}

fn refused(id: ToolCallId, status: ToolStatus, text: &str) -> TurnFact {
    TurnFact::ToolCallCompleted {
        tool_call: id,
        status,
        outcome: error_outcome(text),
        duration: None,
        partial_effects: Effects::None,
        child_digest: None,
        capture: None,
        store_manifest: None,
        seen_files: SeenFilesUpdate::Unchanged,
        plan: None,
    }
}

const fn file_counts(counts: agent::FileCounts) -> FileCounts {
    FileCounts {
        files_read: counts.files_read,
        bytes_read: counts.bytes_read,
        listings: counts.listings,
        scratch_writes: counts.scratch_writes,
        scratch_bytes: counts.scratch_bytes,
    }
}
