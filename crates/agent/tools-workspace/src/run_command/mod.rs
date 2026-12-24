//! `run_command{command, timeout?, cwd?}`: a platform shell line in the project folder.
use crate::prelude::*;

use agent::{
    BlobRef, BodyKind, Effect, EffectSet, Entry, MAX_TOOL_PREVIEW_BYTES, OperationEnd,
    OperationKind, OutputKind, PolicySubject, Prepared, RawOutput, Tool, ToolArgs, ToolContext,
    ToolDescriptor, ToolOutcome, ToolPorts, ToolStatus,
};
use base::BoxFuture;
use exec::{
    CommandLine, CommandRequest, CommandResult, CommandStatus, ExecutionIo, RelativeDirectory,
};
use folder::{ScratchFolder, ScratchPath, WorkspaceHandle, WorkspacePath};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::Path,
    time::{Duration, Instant},
};

use crate::{
    args::{from_folder, parse, slash_path, written},
    bounded::check,
    registry::describe,
    report::{INVALID_UTF8, Meta, TEXT_MEDIA_TYPE, finish, refused, typed},
    shape::{Decl, OPT, REQ, Ty, signature},
};

use scratch::Scratch;

pub(crate) use shell::Shell;

mod scratch;
mod shell;

const NAME: &str = "run_command";
const SCHEMA: &str = r#"{"type":"object","properties":{"command":{"type":"string","description":"Shell command line"},"cwd":{"type":"string","description":"Only to run in a subfolder: its path relative to the project root. Leave out otherwise; commands start in the project root."},"timeout":{"type":"integer","minimum":1,"maximum":1800,"description":"Seconds before the command is stopped; default 120"}},"required":["command"],"additionalProperties":false}"#;
const INPUT: &[Decl] = &[
    ("command", Ty::Text, REQ, "Shell command line."),
    (
        "timeout",
        Ty::Int,
        OPT,
        "Seconds before the command is stopped.",
    ),
    (
        "cwd",
        Ty::Text,
        OPT,
        "Only to run in a subfolder: its path relative to the project root. \
         Leave out otherwise; commands start in the project root.",
    ),
];
const OUTPUT: &[Decl] = &[
    (
        "exit_code",
        Ty::Int,
        OPT,
        "None when it was killed or timed out",
    ),
    (
        "signal",
        Ty::Int,
        OPT,
        "number of the signal that killed it",
    ),
    ("size", Ty::Int, REQ, "bytes the command wrote"),
    ("duration_ms", Ty::Int, REQ, ""),
    (
        "hint",
        Ty::Text,
        OPT,
        "why a program was not found, when known",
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
    /// Added by [`RunCommandTool::prepare`]; the schema refuses it from the model.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    uses_scratch: bool,
}

/// Where a command starts.
enum Folder {
    Project(WorkspacePath),
    Scratch(ScratchPath),
}

impl Folder {
    /// The folder of prepared arguments; the root when none is given.
    fn of(args: &Args, scratch: Option<&Path>) -> Result<Self, Error> {
        let cwd = Path::new(args.cwd.as_deref().unwrap_or_default());
        let inside = scratch.and_then(|scratch| cwd.strip_prefix(scratch).ok());
        match inside {
            Some(inside) => ScratchPath::new(inside).map(Self::Scratch),
            None => WorkspacePath::new(cwd).map(Self::Project),
        }
        .map_err(|error| cwd_error(from_folder(error)))
    }

    /// The path below the project or scratch folder.
    fn relative(&self) -> &Path {
        match self {
            Self::Project(path) => path.as_path(),
            Self::Scratch(path) => path.as_path(),
        }
    }

    fn is_root(&self) -> bool {
        self.relative().as_os_str().is_empty()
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

/// Leaves out a `cwd` that names the root, writes any other one in its one checked form, and
/// notes whether the command uses the scratch folder.
async fn prepared(shell: Shell, ports: ToolPorts<'_>, args: ToolArgs) -> Result<ToolArgs, Error> {
    let Ok(mut fields) = parse::<Args>(&args) else {
        return Ok(args);
    };
    if fields.cwd.is_none() && ports.scratch.is_none() {
        return Ok(args);
    }
    let scratch = ports
        .scratch
        .map(|path| ScratchFolder::new(path.to_path_buf()));
    let cwd = fields.cwd.take();
    let had_cwd = cwd.is_some();
    let argv = shell.argv(&fields.command).unwrap_or_default();
    let (cwd, uses_scratch) = check(&ports, "locate-cwd", move |workspace| {
        let cwd = cwd.unwrap_or_default();
        let folder = locate(workspace, scratch.as_ref(), Path::new(&cwd)).map_err(cwd_error)?;
        let Some(scratch) = scratch else {
            return Ok((written_cwd(&folder, None), false));
        };
        let uses = match &folder {
            Folder::Scratch(_) => true,
            Folder::Project(path) => {
                let start = workspace.root().join(path);
                let real = scratch.real_root().map_err(from_folder)?;
                Scratch::new(scratch.path(), real).is_used(&start, &argv)
            }
        };
        Ok((written_cwd(&folder, Some(scratch.path())), uses))
    })
    .await?;
    if !had_cwd && !uses_scratch {
        return Ok(args);
    }
    written(&Args {
        cwd,
        uses_scratch,
        ..fields
    })
}

/// Finds the folder that `cwd` names and checks that it is one.
fn locate(
    workspace: &dyn WorkspaceHandle,
    scratch: Option<&ScratchFolder>,
    cwd: &Path,
) -> Result<Folder, Error> {
    // Scratch first, as the data directory may lie in the project, which then hides it.
    if let Some(scratch) = scratch.filter(|_| cwd.is_absolute()) {
        match scratch.locate(cwd) {
            Ok(path) => {
                scratch.check_directory(&path).map_err(from_folder)?;
                return Ok(Folder::Scratch(path));
            }
            Err(error) if error.kind() == folder::ErrorKind::PathEscape => {}
            Err(error) => return Err(from_folder(error)),
        }
    }
    let path = workspace.locate(cwd).map_err(from_folder)?;
    workspace.check_directory(&path).map_err(from_folder)?;
    Ok(Folder::Project(path))
}

/// The `cwd` argument for `folder`: relative in the project, absolute in scratch.
fn written_cwd(folder: &Folder, scratch: Option<&Path>) -> Option<String> {
    match folder {
        Folder::Project(path) if path.is_root() => None,
        Folder::Project(path) => Some(slash_path(path)),
        Folder::Scratch(path) => {
            scratch.map(|scratch| scratch.join(path).to_string_lossy().into_owned())
        }
    }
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
        let folder = Folder::of(&args, context.scratch())?;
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
            let directory = RelativeDirectory::new(folder.relative())
                .map_err(|error| tools_workspace_err!(Internal, "cwd is invalid", error))?;
            request = request.with_directory(directory);
        }
        let io = ExecutionIo::new(
            context.spool(),
            context.progress(),
            context.cancellation().clone(),
        );
        let root = match (&folder, context.scratch()) {
            (Folder::Scratch(_), Some(scratch)) => scratch,
            _ => context.workspace().root(),
        };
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
        let result = context.executor().execute(root, request, io).await;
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
    ) -> BoxFuture<'a, Result<Prepared, agent::Error>> {
        Box::pin(async move {
            let args = prepared(self.shell, ports, args).await.map_err(refused)?;
            Ok(Prepared::from(args))
        })
    }

    /// `./x` in a subfolder is another file than at the root, and scratch files are written
    /// without asking, so no argv rule may match a command that uses either.
    fn policy_subject(&self, args: &ToolArgs) -> PolicySubject {
        let Ok(args) = parse::<Args>(args) else {
            return PolicySubject::opaque();
        };
        if args.uses_scratch {
            return PolicySubject::from_opaque_command(args.command);
        }
        let Ok(folder) = Folder::of(&args, None) else {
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
    let duration = u64::try_from(result.elapsed().as_millis()).unwrap_or(u64::MAX);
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
    let size = output.total_bytes();
    let invalid = lossy(output.preview(), preview_cut);
    let preview = String::from_utf8_lossy(output.preview()).into_owned();
    let (tool_status, header, exit_code, signal) = match status {
        CommandStatus::Exited { code: 0 } => {
            (ToolStatus::Ok, "exit code 0".to_owned(), Some(0), None)
        }
        CommandStatus::Exited { code } => {
            let header = format!("command exited with code {code}");
            let status = ToolStatus::Error {
                message: header.clone(),
            };
            (status, header, Some(code), None)
        }
        CommandStatus::Signaled { signal } => {
            let header = format!("command was killed by signal {signal}");
            let status = ToolStatus::Error {
                message: header.clone(),
            };
            (status, header, None, Some(signal))
        }
        CommandStatus::TimedOut { .. } => (
            ToolStatus::TimedOut,
            "command timed out".to_owned(),
            None,
            None,
        ),
        CommandStatus::Cancelled { .. } => (
            ToolStatus::Cancelled,
            "command was cancelled".to_owned(),
            None,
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
    let timed_out = matches!(status, CommandStatus::TimedOut { .. });
    let mut script = Meta::default()
        .truncated(native_loss.then_some("capture_limit"))
        .noted(timed_out.then_some("timed_out"))
        .noted(invalid.then_some(INVALID_UTF8))
        .maybe_signed("exit_code", exit_code)
        .maybe_signed("signal", signal)
        .int("size", size)
        .int("duration_ms", duration)
        .maybe_text("hint", hint)
        .build()?
        .with_raw_output(RawOutput::new(size, invalid));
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
