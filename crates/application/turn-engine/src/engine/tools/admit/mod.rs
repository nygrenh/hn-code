//! Serial admission of one child: checks, policy, then the durable request.
use crate::prelude::*;

use std::time::Duration;

use agent::re_exports::CommandEnvironment;
use agent::{
    Dispatch, Prepared, RUN_SCRIPT_NAME, StructuredDiff, SubCallTicket, Tool, ToolArgs, ToolName,
};
use session::{
    ToolDecision,
    re_exports::{BoundedText, BoundedVec, EffectSet, ToolCallId, ToolOrigin, ToolSubject},
};
use tokio::sync::{OwnedSemaphorePermit, oneshot};

use super::{
    effect_set_to_record,
    intake::{AbortReason, Delivery, Request, closed, invalid},
    parking::Work,
    schema,
    service::ChildService,
};
use crate::{EnvironmentAnswer, TurnFact};

// Names listed in an unknown-tool refusal.
const MAX_LISTED_NAMES: usize = 16;

/// One durably requested child.
pub(super) struct Child<'a> {
    pub(super) id: ToolCallId,
    pub(super) args: ToolArgs,
    /// What an approval shows; `None` when nobody is asked.
    pub(super) diff: Option<StructuredDiff>,
    pub(super) name: ToolName,
    pub(super) route: Route<'a>,
    pub(super) effects: EffectSet,
    pub(super) decision: ToolDecision,
    pub(super) scopes: BoundedVec<event_records::ApprovalScope, 3>,
    pub(super) deadline: Duration,
    /// What its commands run with; held until the call ended.
    pub(super) environment: Option<CommandEnvironment>,
    pub(super) outcome: oneshot::Sender<Delivery>,
    /// Its share in the work of the script.
    pub(super) work: Work<'a>,
    _reservation: OwnedSemaphorePermit,
}

/// Where a child call goes.
pub(super) enum Route<'a> {
    /// A callable native tool.
    Tool(&'a dyn Tool),
    /// Refused; the text tells the model why.
    Refused(String),
}

/// Resolves an exact name against the callable set and the registry entry.
///
/// A mode refusal keeps the tool's own effects and subject in its record.
fn resolve<'a>(
    service: &'a ChildService<'_, '_>,
    name: &str,
) -> (Option<&'a dyn Tool>, Option<String>) {
    let tool = match service.run.ports.tools.dispatch(name) {
        Dispatch::Native(tool) => tool,
        Dispatch::Delegated(_) => {
            let text = format!("{RUN_SCRIPT_NAME} cannot be called from inside a script");
            return (None, Some(text));
        }
        Dispatch::Unknown => {
            let known: Vec<&str> = service
                .callables
                .descriptors()
                .iter()
                .take(MAX_LISTED_NAMES)
                .map(|tool| tool.name().as_str())
                .collect();
            let text = format!(
                "unknown tool '{name}'; available tools: {}",
                known.join(", ")
            );
            return (None, Some(text));
        }
    };
    let effects = effect_set_to_record(tool.descriptor().effects());
    if !session::Policy::offered(service.run.spec.mode, effects) {
        let text = format!("{name}: tool is not permitted in this mode");
        return (Some(tool), Some(text));
    }
    if service.callables.get(name) != Some(tool.descriptor()) {
        return (
            None,
            Some(format!("{name}: tool is unavailable in this script")),
        );
    }
    (Some(tool), None)
}

/// Admits one queued call. `None` means it was rejected before any durable fact.
pub(super) async fn admit<'a>(
    service: &'a ChildService<'_, '_>,
    ordinal: u32,
    pending: Request,
    work: Work<'a>,
) -> Result<Option<Child<'a>>, Error> {
    let Request {
        request,
        reply,
        reservation,
    } = pending;
    if service.intake.token.is_cancelled() {
        return reject(reply, closed());
    }
    if !service.run.ports.port.pending_steer().await?.is_empty() {
        service
            .intake
            .abort(AbortReason::Steer, super::STEER_CUTOFF);
        return reject(reply, closed());
    }
    let name = request.name().clone();
    let mut prepared = Prepared::from(request.args().clone());
    let (tool, refusal) = resolve(service, name.as_str());
    if let (Some(tool), None) = (tool, &refusal)
        && let Err(problem) = schema::check(tool.descriptor(), prepared.args.as_str())
    {
        return reject(reply, invalid(problem));
    }
    if let (Some(tool), None) = (tool, &refusal) {
        let ports = service.tool_ports();
        let answer = tokio::select! {
            biased;
            () = service.intake.token.cancelled() => return reject(reply, closed()),
            answer = tool.prepare(ports, prepared.args) => answer,
        };
        prepared = match answer {
            Ok(prepared) => prepared,
            Err(error) => return reject(reply, invalid(format!("{name}: {}", error.message()))),
        };
    }
    let Prepared { args, diff } = prepared;
    let environment = match tool {
        Some(tool) if refusal.is_none() && runs_processes(tool) => {
            let answer = tokio::select! {
                biased;
                () = service.intake.token.cancelled() => return reject(reply, closed()),
                answer = service.run.ports.port.command_environment() => answer,
            };
            match answer {
                EnvironmentAnswer::Ready(environment) => Some(environment),
                EnvironmentAnswer::Refused(text) => {
                    return reject(reply, invalid(format!("{name} did not run: {text}")));
                }
            }
        }
        _ => None,
    };
    let identity = environment.as_ref().and_then(CommandEnvironment::identity);
    let id =
        ToolCallId::random().map_err(|error| turn_engine_err!(Entropy, "no child id", error))?;
    let (effects, subject, decision, deadline) = if let Some(tool) = tool {
        let effects = effect_set_to_record(tool.descriptor().effects());
        let stored = bind_subject(&tool.policy_subject(&args));
        let policy = service.run.ports.port.read_policy().await?;
        let decision = policy.evaluate_subject(
            service.run.spec.mode,
            name.as_str(),
            effects,
            &stored,
            identity,
        );
        let deadlines = tool.descriptor().deadlines();
        let deadline = tool
            .requested_deadline(&args)
            .unwrap_or_else(|| deadlines.default_deadline())
            .min(deadlines.max_deadline())
            .min(service.run.spec.config.parts().tool_deadline_max);
        (effects, stored, decision, deadline)
    } else {
        (
            EffectSet::default(),
            ToolSubject::Refusal,
            ToolDecision::NotPermitted,
            Duration::ZERO,
        )
    };
    let route = match (tool, refusal) {
        (Some(tool), None) if decision != ToolDecision::NotPermitted => Route::Tool(tool),
        (_, refusal) => Route::Refused(
            refusal.unwrap_or_else(|| format!("{name}: tool is not permitted in this mode")),
        ),
    };
    let scopes = remember_scopes(&subject, effects);
    let (send, receive) = oneshot::channel();
    if service.intake.token.is_cancelled() {
        return reject(reply, closed());
    }
    service
        .run
        .ports
        .port
        .commit(TurnFact::ToolCallRequested {
            tool_call: id,
            round: service.round,
            origin: ToolOrigin::Script {
                parent: service.parent,
                ordinal,
                line_hint: request.span().and_then(|span| {
                    let start = usize::try_from(span.start()).ok()?;
                    let prefix = service.source.as_str().get(..start)?;
                    u32::try_from(
                        prefix
                            .bytes()
                            .filter(|byte| *byte == b'\n')
                            .count()
                            .saturating_add(1),
                    )
                    .ok()
                }),
            },
            tool_name: name.clone(),
            effects,
            args: args.clone(),
            subject,
            decision,
            environment: identity,
        })
        .await?;
    let read = is_read_only(effects);
    if read {
        service.intake.read_admitted();
    }
    // A dropped submit leaves the child running; its result counts as undelivered.
    let _gone = reply.send(Ok(SubCallTicket::new(
        id,
        ordinal,
        request.key(),
        service.intake.delivery(id, receive, read),
    )));
    Ok(Some(Child {
        id,
        args,
        diff: diff.filter(|_| decision == ToolDecision::NeedsApproval),
        name,
        route,
        effects,
        decision,
        scopes,
        deadline,
        environment,
        outcome: send,
        work,
        _reservation: reservation,
    }))
}

fn reject<'a>(
    reply: oneshot::Sender<Result<SubCallTicket, agent::Error>>,
    error: agent::Error,
) -> Result<Option<Child<'a>>, Error> {
    // The adapter may have dropped its submit already.
    let _gone = reply.send(Err(error));
    Ok(None)
}

fn runs_processes(tool: &dyn Tool) -> bool {
    tool.descriptor()
        .effects()
        .contains(agent::Effect::RunProcess)
}

/// Whether the call can only read the workspace.
pub(super) fn is_read_only(effects: EffectSet) -> bool {
    effects == EffectSet::default().with(event_records::Effect::ReadWorkspace)
}

fn remember_scopes(
    subject: &ToolSubject,
    effects: EffectSet,
) -> BoundedVec<event_records::ApprovalScope, 3> {
    use event_records::{ApprovalScope, Effect, Matcher};
    let effect = [
        Effect::RunProcess,
        Effect::WriteWorkspace,
        Effect::Network,
        Effect::External,
    ]
    .into_iter()
    .find(|effect| effects.contains(*effect));
    let Some(effect) = effect else {
        return BoundedVec::empty();
    };
    let mut scopes = vec![ApprovalScope {
        effect,
        matcher: Matcher::Any,
        pattern: BoundedText::truncated(""),
    }];
    let matched = match subject {
        ToolSubject::Argv { words, .. } => words
            .iter()
            .next()
            .filter(|word| !word.is_empty() && !word.as_str().chars().any(char::is_whitespace))
            .map(|word| (Matcher::ArgvPrefix, word.as_str())),
        ToolSubject::Paths { paths, omitted: 0 } if paths.len() == 1 => paths
            .iter()
            .next()
            .filter(|path| !path.is_empty() && !path.as_str().contains(['*', '?', '[', ']', '\\']))
            .map(|path| (Matcher::PathGlob, path.as_str())),
        _ => None,
    };
    if let Some((matcher, pattern)) = matched {
        scopes.push(ApprovalScope {
            effect,
            matcher,
            pattern: BoundedText::truncated(pattern),
        });
    }
    BoundedVec::new(scopes).unwrap_or_else(|_error| BoundedVec::empty())
}

/// The bounded evidence of what a call acts on; policy decides on exactly this.
fn bind_subject(subject: &agent::PolicySubject) -> ToolSubject {
    if let Some(argv) = subject.argv() {
        let (words, omitted) = whole_prefix(argv);
        if !words.is_empty() {
            return ToolSubject::Argv { words, omitted };
        }
        if !argv.is_empty() {
            // Not even the program fits: show the line, which no rule can match.
            return opaque_command(&argv.join(" "));
        }
    }
    if let Some(command) = subject.opaque_command() {
        return opaque_command(command);
    }
    if !subject.paths().is_empty() {
        let (paths, omitted) = whole_prefix(subject.paths());
        return ToolSubject::Paths { paths, omitted };
    }
    ToolSubject::Other(BoundedText::truncated("opaque subject"))
}

fn opaque_command(command: &str) -> ToolSubject {
    let text = BoundedText::truncated(command);
    let omitted = command.len().saturating_sub(text.as_str().len());
    ToolSubject::OpaqueCommand {
        text,
        omitted_bytes: u64::try_from(omitted).unwrap_or(u64::MAX),
    }
}

/// The leading values that fit whole, and how many follow. A value is never cut, so
/// a stored one is exact.
fn whole_prefix<const BYTES: usize, const COUNT: usize>(
    values: &[String],
) -> (BoundedVec<BoundedText<BYTES>, COUNT>, u32) {
    let kept: Vec<BoundedText<BYTES>> = values
        .iter()
        .take(COUNT)
        .map_while(|value| BoundedText::new(value.as_str()).ok())
        .collect();
    let omitted = u32::try_from(values.len().saturating_sub(kept.len())).unwrap_or(u32::MAX);
    BoundedVec::new(kept).map_or_else(
        |_too_many| {
            let all = u32::try_from(values.len()).unwrap_or(u32::MAX);
            (BoundedVec::empty(), all)
        },
        |kept| (kept, omitted),
    )
}
