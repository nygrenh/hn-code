//! `run_command{command, timeout?, cwd?}`: a platform shell line in the project folder.
use crate::prelude::*;

use agent::{
    BlobRef, BodyKind, Effect, EffectSet, Entry, FieldType, MAX_TOOL_PREVIEW_BYTES, OperationEnd,
    OperationKind, OutputKind, PolicySubject, ScriptResult, Tool, ToolArgs, ToolContext,
    ToolDescriptor, ToolOutcome, ToolPorts, ToolStatus, Truncation,
};
use base::BoxFuture;
use exec::{
    CommandLine, CommandRequest, CommandResult, CommandStatus, ExecutionIo, RelativeDirectory,
};
use folder::WorkspacePath;
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::Path,
    time::{Duration, Instant},
};

use crate::{
    args::{from_folder, parse, slash_path, workspace_path, written},
    bounded::check,
    registry::describe,
    report::{Meta, TEXT_MEDIA_TYPE, finish, refused, typed},
    shape::{Decl, OPT, REQ, signature},
};

pub(crate) use shell::Shell;

mod shell;

const NAME: &str = "run_command";
const SCHEMA: &str = r#"{"type":"object","properties":{"command":{"type":"string","description":"Shell command line"},"cwd":{"type":"string","description":"Only to run in a subfolder: its path relative to the project root. Leave out otherwise; commands start in the project root."},"timeout":{"type":"integer","minimum":1,"maximum":1800,"description":"Seconds before the command is stopped; default 120"}},"required":["command"],"additionalProperties":false}"#;
const INPUT: &[Decl] = &[
    ("command", FieldType::Text, REQ, "Shell command line."),
    (
        "timeout",
        FieldType::Int,
        OPT,
        "Seconds before the command is stopped.",
    ),
    (
        "cwd",
        FieldType::Text,
        OPT,
        "Only to run in a subfolder: its path relative to the project root. \
         Leave out otherwise; commands start in the project root.",
    ),
];
const OUTPUT: &[Decl] = &[
    (
        "exitCode",
        FieldType::Int,
        OPT,
        "Exit code; None unless the command exited.",
    ),
    (
        "status",
        FieldType::Text,
        REQ,
        "exited, signaled, timed_out or cancelled.",
    ),
    (
        "signal",
        FieldType::Int,
        OPT,
        "Signal number of a signaled command.",
    ),
    (
        "captured_bytes",
        FieldType::Int,
        REQ,
        "Output bytes retained for reading.",
    ),
    (
        "original_bytes",
        FieldType::Int,
        OPT,
        "Output bytes the command wrote.",
    ),
    (
        "capture",
        FieldType::Text,
        REQ,
        "complete, or truncated when the capture cap dropped output.",
    ),
    (
        "capture_loss",
        FieldType::Text,
        OPT,
        "Why capture is truncated.",
    ),
    (
        "lossy_utf8",
        FieldType::Bool,
        REQ,
        "Invalid UTF-8 in the text was replaced.",
    ),
    (
        "hint",
        FieldType::Text,
        OPT,
        "Why a program was not found, when known.",
    ),
];
/// What a POSIX shell exits with when it does not find the program.
const NOT_FOUND: i32 = 127;
const CAPTURED_PATH_HINT: &str = "a program was not found: commands of this project run in its \
captured Nix dev shell, and PATH has only the programs of that shell, not the ones installed on \
the computer. git and every other tool must be added to the dev shell in flake.nix, which the \
user then captures and activates again.";
const DEFAULT_DEADLINE: Duration = Duration::from_secs(120);
const MAX_DEADLINE: Duration = Duration::from_secs(30 * 60);

/// `cwd` is written first, so a cut preview of a long command still names its folder.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timeout: Option<u64>,
}

impl Args {
    /// The folder to run in; the root when none is given.
    fn folder(&self) -> Result<WorkspacePath, Error> {
        let cwd = self.cwd.as_deref().unwrap_or_default();
        workspace_path(cwd).map_err(cwd_error)
    }
}

/// Says that the folder, not the command, was refused.
fn cwd_error(error: Error) -> Error {
    let kind = match error.kind() {
        ErrorKind::PathEscape | ErrorKind::NotFound => ErrorKind::InvalidArguments,
        kind => kind,
    };
    let message = format!("cwd: {}", error.message());
    error_base::translate(error, kind, message)
}

/// Leaves out a `cwd` that names the root and writes any other one relative and checked.
async fn prepared(ports: ToolPorts<'_>, args: ToolArgs) -> Result<ToolArgs, Error> {
    let Ok(mut fields) = parse::<Args>(&args) else {
        return Ok(args);
    };
    let Some(cwd) = fields.cwd.take() else {
        return Ok(args);
    };
    fields.cwd = check(&ports, "locate-cwd", move |workspace| {
        let folder = workspace.locate(Path::new(&cwd)).map_err(from_folder)?;
        workspace.check_directory(&folder).map_err(from_folder)?;
        Ok((!folder.is_root()).then(|| slash_path(&folder)))
    })
    .await
    .map_err(cwd_error)?;
    written(&fields)
}

/// Whether `program` is found through the folder the command starts in.
fn names_a_relative_file(program: &str) -> bool {
    program.contains('/') && !program.starts_with('/')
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
        let descriptor = describe(
            NAME,
            shell.description(),
            SCHEMA,
            EffectSet::from_iter([Effect::RunProcess, Effect::WriteWorkspace]),
            (DEFAULT_DEADLINE, MAX_DEADLINE),
            OutputKind::Process,
        )?;
        Ok(Self {
            shell,
            descriptor: descriptor.with_signature(signature(INPUT, OUTPUT, BodyKind::Text)?),
        })
    }

    async fn run(&self, context: ToolContext<'_>, args: ToolArgs) -> Result<ToolOutcome, Error> {
        let args: Args = parse(&args)?;
        let folder = args.folder()?;
        let Args {
            command, timeout, ..
        } = args;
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
        let mut request = CommandRequest::new(line, timeout)
            .and_then(|request| request.with_preview_limit(MAX_TOOL_PREVIEW_BYTES))
            .map_err(|error| tools_workspace_err!(Internal, "command request is invalid", error))?;
        if !folder.is_root() {
            let directory = RelativeDirectory::new(folder.as_path())
                .map_err(|error| tools_workspace_err!(Internal, "cwd is invalid", error))?;
            request = request.with_directory(directory);
        }
        let io = ExecutionIo::new(
            context.spool(),
            context.progress(),
            context.cancellation().clone(),
        );
        let guard = match context.begin_operation(OperationKind::Process, NAME) {
            Ok(guard) => guard,
            Err(error) if matches!(error.kind(), agent::ErrorKind::Cancelled) => {
                return Ok(ToolOutcome::new(
                    ToolStatus::Cancelled,
                    "run_command was cancelled",
                ));
            }
            Err(error) => {
                return Err(tools_workspace_err!(
                    Internal,
                    "operation could not be registered",
                    error
                ));
            }
        };
        match guard.enter() {
            Entry::Proceed => {}
            Entry::Cancelled => {
                guard.finish(OperationEnd::Completed);
                return Ok(ToolOutcome::new(
                    ToolStatus::Cancelled,
                    "run_command was cancelled",
                ));
            }
            Entry::DeadlineExpired => {
                guard.finish(OperationEnd::Completed);
                return Ok(ToolOutcome::new(
                    ToolStatus::TimedOut,
                    "run_command timed out",
                ));
            }
        }
        // A dropped future drops the guard, which the supervisor records as dropped.
        let result = context
            .executor()
            .execute(context.workspace().root(), request, io)
            .await;
        // A refused launch leaves no process behind to account for.
        let unlaunched = |error: &exec::Error| {
            matches!(
                error.kind(),
                exec::ErrorKind::EnvironmentChanged | exec::ErrorKind::InvalidDirectory
            )
        };
        guard.finish(if result.as_ref().err().is_none_or(unlaunched) {
            OperationEnd::Completed
        } else {
            OperationEnd::Failed
        });
        let result = match result {
            Err(error)
                if error.kind() == exec::ErrorKind::InvalidDirectory && !folder.is_root() =>
            {
                let message = format!("cwd: {}; nothing ran", error.message());
                return Err(tools_workspace_err!(InvalidArguments, message, error));
            }
            Err(error) if error.kind() == exec::ErrorKind::EnvironmentChanged => {
                let text = "the project's command environment changed before the command started; \
                            nothing ran, and it can be called again";
                return Ok(ToolOutcome::new(
                    ToolStatus::Error {
                        message: text.to_owned(),
                    },
                    text,
                ));
            }
            result => result
                .map_err(|error| tools_workspace_err!(Command, "command could not run", error))?,
        };
        let captured = context.environment().identity().is_some();
        let not_found = result.status() == CommandStatus::Exited { code: NOT_FOUND };
        outcome(
            result,
            (captured && not_found).then_some(CAPTURED_PATH_HINT),
        )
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

    fn prepare<'a>(
        &'a self,
        ports: ToolPorts<'a>,
        args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolArgs, agent::Error>> {
        Box::pin(async move { prepared(ports, args).await.map_err(refused) })
    }

    /// `./x` in a subfolder is another file than at the root, so no argv rule may match it.
    fn policy_subject(&self, args: &ToolArgs) -> PolicySubject {
        let Ok(args) = parse::<Args>(args) else {
            return PolicySubject::opaque();
        };
        let Ok(folder) = args.folder() else {
            return PolicySubject::opaque();
        };
        let elsewhere = |argv: &Vec<String>| {
            !folder.is_root() && argv.first().is_some_and(|word| names_a_relative_file(word))
        };
        match self.shell.argv(&args.command) {
            Some(argv) if !elsewhere(&argv) => PolicySubject::from_argv(argv),
            _ => PolicySubject::from_opaque_command(args.command),
        }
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

/// Whether `bytes` would change in a lossy UTF-8 conversion.
///
/// A tail preview may start inside a character; those leading bytes are not invalid text.
fn lossy(bytes: &[u8], cut_prefix: bool) -> bool {
    let skip = if cut_prefix {
        bytes
            .iter()
            .take(3)
            .take_while(|byte| **byte & 0xC0 == 0x80)
            .count()
    } else {
        0
    };
    bytes
        .get(skip..)
        .is_some_and(|rest| std::str::from_utf8(rest).is_err())
}

fn outcome(result: CommandResult, hint: Option<&'static str>) -> Result<ToolOutcome, Error> {
    let status = result.status();
    let output = result.into_output();
    let spooled = output.blob();
    let blob = spooled
        .map(|spooled| {
            BlobRef::try_new(spooled.digest(), spooled.size(), TEXT_MEDIA_TYPE).map_err(|error| {
                tools_workspace_err!(Internal, "spooled output reference is invalid", error)
            })
        })
        .transpose()?;
    // The preview is only a tail; the spool alone says whether capture lost output.
    let native_loss = spooled.is_some_and(|spooled| spooled.truncated());
    let preview_cut = output.truncated();
    let captured = spooled.map_or(output.preview().len() as u64, |spooled| spooled.size());
    let original = output.total_bytes();
    let invalid = lossy(output.preview(), preview_cut);
    let preview = String::from_utf8_lossy(output.preview()).into_owned();
    let (tool_status, header, exit_code, name, signal) = match status {
        CommandStatus::Exited { code: 0 } => (
            ToolStatus::Ok,
            "exit code 0".to_owned(),
            Some(0),
            "exited",
            None,
        ),
        CommandStatus::Exited { code } => {
            let header = format!("command exited with code {code}");
            let status = ToolStatus::Error {
                message: header.clone(),
            };
            (status, header, Some(code), "exited", None)
        }
        CommandStatus::Signaled { signal } => {
            let header = format!("command was killed by signal {signal}");
            let status = ToolStatus::Error {
                message: header.clone(),
            };
            (status, header, None, "signaled", Some(signal))
        }
        CommandStatus::TimedOut { .. } => (
            ToolStatus::TimedOut,
            "command timed out".to_owned(),
            None,
            "timed_out",
            None,
        ),
        CommandStatus::Cancelled { .. } => (
            ToolStatus::Cancelled,
            "command was cancelled".to_owned(),
            None,
            "cancelled",
            None,
        ),
    };
    let note = if native_loss {
        " [output truncated: the capture limit dropped output]"
    } else if preview_cut {
        " [the end of the output is shown; the full output is stored]"
    } else {
        ""
    };
    // The model reads summary then preview, so the output goes in the preview only.
    // Without a stored blob the preview is the whole capture; with one, the blob is.
    let truncation = if native_loss {
        Truncation::Truncated
    } else {
        Truncation::Complete
    };
    let meta = Meta::default()
        .maybe_signed("exitCode", exit_code)
        .label("status", name)
        .maybe_signed("signal", signal)
        .int("captured_bytes", captured)
        .int("original_bytes", original)
        .label(
            "capture",
            if native_loss { "truncated" } else { "complete" },
        )
        .maybe_label("capture_loss", native_loss.then_some("capture_limit"))
        .flag("lossy_utf8", invalid)
        .maybe_label("hint", hint);
    let mut script = meta.apply(ScriptResult::new(truncation))?;
    script = match &blob {
        Some(blob) => script.with_blob(blob.clone()),
        None => typed(script.with_text(preview.as_str()))?,
    };
    let hint = hint.map_or_else(String::new, |hint| format!("; {hint}"));
    let summary = format!("{header}{note}{hint}");
    let mut outcome = ToolOutcome::new(tool_status, summary)
        .with_preview(preview)
        .with_result(script);
    if let Some(code) = exit_code {
        outcome = outcome.with_exit_code(code);
    }
    if let Some(blob) = blob {
        outcome = outcome.with_output(blob);
    }
    if native_loss || preview_cut {
        outcome = outcome.with_truncated_output();
    }
    Ok(outcome)
}
