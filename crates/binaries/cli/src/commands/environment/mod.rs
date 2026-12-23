//! `hn-code projects env …`: a project's captured command environment.
//!
//! Capturing and activating each name what the user reviewed: the source identity that
//! `inspect` printed and the environment identity that `show` printed.
use crate::prelude::*;

use client_state::re_exports::{EnvironmentIdentity, ProjectId, Timestamp};
use client_state::view::{
    CaptureStateView, EnvironmentChange, EnvironmentProblem, Intent, IntentFailure, IntentReply,
    PreconditionView, ProjectEnvironmentView, Q, ReadRequest, RpcFailureDetail, SourceState,
    StaleSource,
};

use super::{connect, unexpected};
use crate::args::{EnvActivate, EnvCapture, EnvCommand, EnvConfigure, EnvShow, ProjectArg};
use crate::client::Client;
use crate::config::Settings;
use crate::output;

mod rules;

/// The dev shell of a first configuration that names none.
const DEFAULT_SHELL: &str = "default";

/// Whether remembered command rules are listed too, which reads every recent session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rules {
    Skip,
    List,
}

/// One connection and the project it is about.
struct Target {
    client: Client,
    project: Q<ProjectId>,
    json: bool,
}

/// Runs one environment command.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when nothing is configured or a named capture does not exist;
/// [`ErrorKind::Conflict`] when the master refuses the change, for example because the
/// source changed; connection and request failures.
pub(crate) async fn run(
    settings: &Settings,
    wanted: Option<&str>,
    command: EnvCommand,
    json: bool,
) -> Result<Exit, Error> {
    let (client, master) = connect(settings, wanted).await?;
    let mut target = Target {
        client,
        project: Q::new(master, project_of(&command)),
        json,
    };
    let result = target.dispatch(command).await;
    target.client.shutdown().await;
    result
}

const fn project_of(command: &EnvCommand) -> ProjectId {
    match command {
        EnvCommand::Show(EnvShow { project, .. })
        | EnvCommand::Configure(EnvConfigure { project, .. })
        | EnvCommand::Capture(EnvCapture { project, .. })
        | EnvCommand::Activate(EnvActivate { project, .. })
        | EnvCommand::Inspect(ProjectArg { project })
        | EnvCommand::Cancel(ProjectArg { project })
        | EnvCommand::Clear(ProjectArg { project }) => *project,
    }
}

/// The environment the project's commands use now; `None` is the baseline.
///
/// # Errors
///
/// Request failures.
pub(crate) async fn active(
    client: &mut Client,
    project: Q<ProjectId>,
) -> Result<Option<EnvironmentIdentity>, Error> {
    let view = read(client, project).await?;
    Ok(view.active().map(|active| active.captured.identity))
}

async fn read(client: &mut Client, project: Q<ProjectId>) -> Result<ProjectEnvironmentView, Error> {
    let read = Intent::Read(ReadRequest::GetProjectEnvironment(project));
    let reply = client.outcome(read).await?;
    let IntentReply::ProjectEnvironment(view) = reply.map_err(|why| refused(&why))? else {
        return Err(unexpected());
    };
    Ok(*view)
}

/// The error of a request the master or the connection refused.
fn refused(failure: &IntentFailure) -> Error {
    let wording = client_present::environment_failure(failure, None);
    let headline = wording.headline(client_present::Case::Lower);
    let message = match wording.detail {
        Some(detail) => format!("{headline}: {detail}"),
        None => headline,
    };
    match failure {
        IntentFailure::Conflict(_) => cli_err!(Conflict, message),
        IntentFailure::Rejected(refusal)
            if matches!(refusal.detail, RpcFailureDetail::Precondition(_)) =>
        {
            cli_err!(Conflict, message)
        }
        IntentFailure::UnknownMaster
        | IntentFailure::NotConnected
        | IntentFailure::ConnectionLost
        | IntentFailure::MasterUnavailable => cli_err!(Unreachable, message),
        IntentFailure::Timeout | IntentFailure::Abandoned => cli_err!(Timeout, message),
        _ => cli_err!(Rejected, message),
    }
}

/// Why the master refused to use the environment, when that is what happened.
const fn problem(failure: &IntentFailure) -> Option<EnvironmentProblem> {
    match failure {
        IntentFailure::Conflict(refusal) | IntentFailure::Rejected(refusal) => {
            match refusal.detail {
                RpcFailureDetail::Precondition(PreconditionView::Environment(problem)) => {
                    Some(problem)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

impl Target {
    async fn dispatch(&mut self, command: EnvCommand) -> Result<Exit, Error> {
        match command {
            EnvCommand::Show(args) => self.show(args.rules).await,
            EnvCommand::Configure(args) => self.configure(args).await,
            EnvCommand::Inspect(_) => self.inspect().await,
            EnvCommand::Capture(args) => self.capture(args).await,
            EnvCommand::Cancel(_) => {
                let view = self.change(EnvironmentChange::CancelCapture).await?;
                self.print(&view, Rules::Skip).await
            }
            EnvCommand::Activate(args) => self.activate(args).await,
            EnvCommand::Clear(_) => self.clear().await,
        }
    }

    async fn read(&mut self) -> Result<ProjectEnvironmentView, Error> {
        read(&mut self.client, self.project).await
    }

    async fn change(&mut self, change: EnvironmentChange) -> Result<ProjectEnvironmentView, Error> {
        let intent = Intent::ChangeEnvironment {
            project: self.project,
            change,
        };
        let reply = self.client.outcome(intent).await?;
        let IntentReply::ProjectEnvironment(view) = reply.map_err(|why| refused(&why))? else {
            return Err(unexpected());
        };
        Ok(*view)
    }

    /// Prints the state, whether its source changed, and with [`Rules::List`] the command
    /// rules that hold only in another environment.
    async fn print(&mut self, view: &ProjectEnvironmentView, rules: Rules) -> Result<Exit, Error> {
        let source = self.source_state(view).await?;
        let found = match rules {
            Rules::Skip => None,
            Rules::List => {
                let active = view.active().map(|active| active.captured.identity);
                Some(rules::inactive(&mut self.client, self.project, active).await?)
            }
        };
        if self.json {
            let mut value = output::environment(view, source);
            if let (Some(found), Some(fields)) = (&found, value.as_object_mut()) {
                fields.extend(found.json());
            }
            output::json_line(&value)?;
            return Ok(Exit::Success);
        }
        let now = Timestamp::now()
            .map_err(|error| cli_err!(Runtime, "the clock could not be read", error))?;
        for line in output::environment_text(view, source, now) {
            output::line(&line)?;
        }
        if let Some(found) = found {
            found.print()?;
        }
        Ok(Exit::Success)
    }

    /// Compares the active environment with the project's files. A failed inspection
    /// leaves that unknown; the state itself is still worth printing.
    async fn source_state(&mut self, view: &ProjectEnvironmentView) -> Result<SourceState, Error> {
        if view.active().is_none() {
            return Ok(SourceState::Unknown);
        }
        let read = Intent::Read(ReadRequest::InspectEnvironment(self.project));
        match self.client.outcome(read).await? {
            Ok(IntentReply::EnvironmentSource(source)) => Ok(view.source_state(Ok(&source))),
            Ok(_) => Err(unexpected()),
            Err(failure) => Ok(problem(&failure).map_or(SourceState::Unknown, |problem| {
                view.source_state(Err(problem))
            })),
        }
    }

    async fn show(&mut self, rules: bool) -> Result<Exit, Error> {
        let view = self.read().await?;
        let rules = if rules { Rules::List } else { Rules::Skip };
        self.print(&view, rules).await
    }

    async fn configure(&mut self, args: EnvConfigure) -> Result<Exit, Error> {
        let state = self.read().await?.state;
        let kept = state.as_ref();
        let inputs = match (args.no_inputs, args.input.is_empty(), kept) {
            (true, _, _) => Vec::new(),
            (false, true, Some(kept)) => kept.inputs.clone(),
            (false, _, _) => args.input,
        };
        let shell = args
            .shell
            .or_else(|| kept.map(|kept| kept.shell.clone()))
            .unwrap_or_else(|| DEFAULT_SHELL.to_owned());
        let change = EnvironmentChange::Configure {
            expected_revision: kept.map(|kept| kept.revision),
            shell,
            inputs,
        };
        let view = self.change(change).await?;
        self.print(&view, Rules::Skip).await?;
        self.hint(&format!(
            "Review what a capture reads with `hn-code projects env inspect {}`.",
            self.project.id()
        ))
    }

    async fn inspect(&mut self) -> Result<Exit, Error> {
        let read = Intent::Read(ReadRequest::InspectEnvironment(self.project));
        let reply = self.client.outcome(read).await?;
        let IntentReply::EnvironmentSource(source) = reply.map_err(|why| refused(&why))? else {
            return Err(unexpected());
        };
        if self.json {
            output::json_line(&output::environment_source(&source))?;
            return Ok(Exit::Success);
        }
        for (label, value) in client_present::source_facts(&source) {
            output::line(&format!("{label}: {value}"))?;
        }
        let warning = client_present::capture_warning();
        output::note(&format!(
            "{}. {}",
            warning.headline,
            warning.detail.as_deref().unwrap_or_default()
        ))?;
        self.hint(&format!(
            "To approve it, run `hn-code projects env capture {} {}`.",
            self.project.id(),
            source.source
        ))
    }

    async fn capture(&mut self, args: EnvCapture) -> Result<Exit, Error> {
        let source = args.source;
        let mut view = self.change(EnvironmentChange::Capture { source }).await?;
        if args.no_wait {
            return self.print(&view, Rules::Skip).await;
        }
        if view.capture_running() {
            self.hint(&format!(
                "Capturing. It goes on when this command is interrupted; stop it with `hn-code projects env cancel {}`.",
                self.project.id()
            ))?;
        }
        let started = tokio::time::Instant::now();
        // The master ends every capture, so this does too.
        while let Some(wait) = view.next_read(started.elapsed()) {
            tokio::time::sleep(wait).await;
            view = self.read().await?;
        }
        self.print(&view, Rules::Skip).await?;
        let Some(state) = &view.state else {
            // Another client cleared the environment, which cancels its capture.
            return Ok(Exit::TurnStopped);
        };
        match &state.capture {
            CaptureStateView::Failed { problem, .. } => Ok(match problem {
                EnvironmentProblem::Cancelled => Exit::TurnStopped,
                EnvironmentProblem::Interrupted => Exit::TurnInterrupted,
                _ => Exit::TurnFailed,
            }),
            CaptureStateView::Idle | CaptureStateView::Running { .. } => {
                if let Some(waiting) = view.waiting() {
                    self.hint(&format!(
                        "To use it, run `hn-code projects env activate {} {}`.",
                        self.project.id(),
                        waiting.identity
                    ))?;
                }
                Ok(Exit::Success)
            }
        }
    }

    async fn activate(&mut self, args: EnvActivate) -> Result<Exit, Error> {
        let change = EnvironmentChange::Activate {
            identity: args.environment,
            stale: if args.accept_stale {
                StaleSource::Accept
            } else {
                StaleSource::Refuse
            },
        };
        let view = self.change(change).await?;
        self.print(&view, Rules::List).await
    }

    async fn clear(&mut self) -> Result<Exit, Error> {
        let view = self.read().await?;
        let Some(state) = &view.state else {
            return self.print(&view, Rules::Skip).await;
        };
        let change = EnvironmentChange::Clear {
            expected_revision: state.revision,
        };
        let view = self.change(change).await?;
        self.print(&view, Rules::List).await
    }

    /// Tells a person what to do next; machine output has none.
    fn hint(&self, text: &str) -> Result<Exit, Error> {
        if !self.json {
            output::note(text)?;
        }
        Ok(Exit::Success)
    }
}
