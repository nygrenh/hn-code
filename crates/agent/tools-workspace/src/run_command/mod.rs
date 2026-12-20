//! `run_command{command, timeout?}`: a platform shell line in the project folder.
use crate::prelude::*;

use agent::{
    BlobRef, Effect, EffectSet, FieldValue, MAX_TOOL_PREVIEW_BYTES, OutputKind, PolicySubject,
    ScriptResult, Tool, ToolArgs, ToolContext, ToolDescriptor, ToolOutcome, ToolStatus, Truncation,
};
use base::BoxFuture;
use exec::{CommandLine, CommandRequest, CommandResult, CommandStatus, ExecutionIo};
use serde::Deserialize;
use std::{
    fmt,
    time::{Duration, Instant},
};

use crate::{
    args::parse,
    registry::describe,
    report::{TEXT_MEDIA_TYPE, finish, typed},
};

pub(crate) use shell::Shell;

mod shell;

const NAME: &str = "run_command";
const SCHEMA: &str = r#"{"type":"object","properties":{"command":{"type":"string","description":"Shell command line"},"timeout":{"type":"integer","minimum":1,"maximum":1800,"description":"Seconds before the command is stopped; default 120"}},"required":["command"],"additionalProperties":false}"#;
const DEFAULT_DEADLINE: Duration = Duration::from_secs(120);
const MAX_DEADLINE: Duration = Duration::from_secs(30 * 60);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    command: String,
    #[serde(default)]
    timeout: Option<u64>,
}

/// Runs a shell command through the context's executor; see the crate docs.
pub struct RunCommandTool {
    descriptor: ToolDescriptor,
    shell: Shell,
}

impl RunCommandTool {
    /// Builds the tool for the local executor's shell: `/bin/sh -c` on unix,
    /// `cmd.exe /D /S /C` on Windows, where command lines never match argv rules.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Internal`] if the built-in descriptor is refused. No side effects.
    pub fn try_new() -> Result<Self, Error> {
        Self::for_shell(Shell::HOST)
    }

    /// Builds the tool for `shell`, which must be the executor's shell.
    pub(crate) fn for_shell(shell: Shell) -> Result<Self, Error> {
        Ok(Self {
            shell,
            descriptor: describe(
                NAME,
                shell.description(),
                SCHEMA,
                EffectSet::from_iter([Effect::RunProcess, Effect::WriteWorkspace]),
                (DEFAULT_DEADLINE, MAX_DEADLINE),
                OutputKind::Process,
            )?,
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let Args { command, timeout } = parse(&args)?;
        let requested = requested(timeout)?.unwrap_or(DEFAULT_DEADLINE);
        // The engine's deadline already covers the requested one; never outlive it.
        let timeout = requested.min(context.deadline().saturating_duration_since(Instant::now()));
        if timeout.is_zero() {
            return Ok(ToolOutcome::new(
                ToolStatus::TimedOut,
                "run_command timed out",
            ));
        }
        let line = CommandLine::shell(command).map_err(|error| {
            tools_workspace_err!(
                InvalidArguments,
                "command is empty, too long or contains a NUL byte",
                error
            )
        })?;
        let request = CommandRequest::new(line, timeout)
            .and_then(|request| request.with_preview_limit(MAX_TOOL_PREVIEW_BYTES))
            .map_err(|error| tools_workspace_err!(Internal, "command request is invalid", error))?;
        let io = ExecutionIo::new(
            context.spool(),
            context.progress(),
            context.cancellation().clone(),
        );
        let result = context
            .executor()
            .execute(context.workspace().root(), request, io)
            .await
            .map_err(|error| tools_workspace_err!(Command, "command could not run", error))?;
        outcome(result)
    }
}

impl Tool for RunCommandTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn invoke<'a>(
        &'a self,
        context: ToolContext<'a>,
        args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, agent::Error>> {
        Box::pin(async move { finish(self.run(context, args).await) })
    }

    fn policy_subject(&self, args: &ToolArgs) -> PolicySubject {
        parse::<Args>(args)
            .ok()
            .and_then(|args| self.shell.argv(&args.command))
            .map_or_else(PolicySubject::opaque, PolicySubject::from_argv)
    }

    fn requested_deadline(&self, args: &ToolArgs) -> Option<Duration> {
        parse::<Args>(args)
            .ok()
            .and_then(|args| requested(args.timeout).ok().flatten())
    }
}

impl fmt::Debug for RunCommandTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RunCommandTool")
            .field("descriptor", &self.descriptor)
            .field("shell", &self.shell)
            .finish()
    }
}

/// The asked-for timeout clamped to the tool's maximum.
fn requested(timeout: Option<u64>) -> Result<Option<Duration>, Error> {
    match timeout {
        None => Ok(None),
        Some(0) => Err(tools_workspace_err!(
            InvalidArguments,
            "timeout must be at least 1 second"
        )),
        Some(seconds) => Ok(Some(Duration::from_secs(seconds).min(MAX_DEADLINE))),
    }
}

fn outcome(result: CommandResult) -> Result<ToolOutcome, Error> {
    let status = result.status();
    let output = result.into_output();
    let blob = output
        .blob()
        .map(|spooled| {
            BlobRef::try_new(spooled.digest(), spooled.size(), TEXT_MEDIA_TYPE).map_err(|error| {
                tools_workspace_err!(Internal, "spooled output reference is invalid", error)
            })
        })
        .transpose()?;
    let truncated = output.truncated() || output.blob().is_some_and(|spooled| spooled.truncated());
    let preview = String::from_utf8_lossy(output.preview()).into_owned();
    let (tool_status, header, exit_code) = match status {
        CommandStatus::Exited { code: 0 } => (ToolStatus::Ok, "exit code 0".to_owned(), Some(0)),
        CommandStatus::Exited { code } => {
            let header = format!("command exited with code {code}");
            let status = ToolStatus::Error {
                message: header.clone(),
            };
            (status, header, Some(code))
        }
        CommandStatus::Signaled { signal } => {
            let header = format!("command was killed by signal {signal}");
            let status = ToolStatus::Error {
                message: header.clone(),
            };
            (status, header, None)
        }
        CommandStatus::TimedOut { .. } => {
            (ToolStatus::TimedOut, "command timed out".to_owned(), None)
        }
        CommandStatus::Cancelled { .. } => (
            ToolStatus::Cancelled,
            "command was cancelled".to_owned(),
            None,
        ),
    };
    let note = if truncated {
        " [output truncated: the end is shown, the full output is stored]"
    } else {
        ""
    };
    // The model reads summary then preview, so the output goes in the preview only.
    // Without a stored blob the preview is the whole capture; with one, the blob is.
    let native_loss = output.blob().is_some_and(|spooled| spooled.truncated());
    let body_result = ScriptResult::new(if native_loss {
        Truncation::Truncated
    } else {
        Truncation::Complete
    });
    let body_result = match &blob {
        Some(blob) => body_result.with_blob(blob.clone()),
        None => typed(body_result.with_text(preview.as_str()))?,
    };
    let body_result = typed(body_result.with_field(
        "exit_code",
        exit_code.map_or(FieldValue::Null, |code| FieldValue::Int(i64::from(code))),
    ))?;
    let mut outcome = ToolOutcome::new(tool_status, format!("{header}{note}"))
        .with_preview(preview)
        .with_result(body_result);
    if let Some(code) = exit_code {
        outcome = outcome.with_exit_code(code);
    }
    if let Some(blob) = blob {
        outcome = outcome.with_output(blob);
    }
    if truncated {
        outcome = outcome.with_truncated_output();
    }
    Ok(outcome)
}
