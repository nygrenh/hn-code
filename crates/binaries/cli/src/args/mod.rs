//! Command-line arguments. Secrets are never accepted here: API keys and
//! invite codes are read from stdin (see [`crate::secret`]).
use crate::prelude::*;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgAction, Parser, ValueEnum};
use client_state::re_exports::{IdempotencyKey, SessionId};
use client_state::view::{Mode, ReasoningLevel};

pub(crate) use commands::{
    ApplyArgs, ApprovalsArgs, ApproveArgs, BranchCommand, BranchList, BranchSwitch, Command,
    CommitArgs, DenyArgs, DeviceArg, DevicesCommand, DevicesRename, EditResendArgs, ExecArgs,
    FollowArgs, InvitesCommand, InvitesCreate, InvitesRevoke, MastersAdd, MastersCommand,
    MastersRm, MastersSet, OverrideArgs, PolicyCommand, PolicySet, ProfilesAdd, ProfilesCommand,
    ProjectArg, ProjectsAdd, ProjectsCommand, ProjectsLs, ProjectsRename, QueueArgs, QueueCancel,
    QueueCommand, QueueEdit, QueueLs, QueueMoveArgs, QueueSteer, RegenerateArgs, RetryArgs,
    SendArgs, SessionsCommand, SessionsDelete, SessionsLs, SessionsNew, SessionsRename,
    SessionsSearch, StopArgs, Switch, TitleCommand,
};

mod commands;

/// The Tau client.
#[derive(Debug, Parser)]
#[command(name = "tau", version, about, propagate_version = true)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
    /// Master to use: a label or a prefix of its id. Needed when several are registered.
    #[arg(long, global = true, env = "TAU_MASTER")]
    pub(crate) master: Option<String>,
    /// Print machine-readable JSON (NDJSON for `follow`).
    #[arg(long, global = true)]
    pub(crate) json: bool,
    /// Directory holding `client.db` (master registry, outbox, offline cache) and device keys.
    #[arg(long, global = true, env = "TAU_CONFIG_DIR")]
    pub(crate) config_dir: Option<PathBuf>,
    /// Seconds to wait for the master and each request.
    #[arg(long, global = true, env = "TAU_TIMEOUT", default_value = "30", value_parser = seconds)]
    pub(crate) timeout: Duration,
    /// Re-issue a queue edit that lost a revision race against the item's
    /// current revision (at most a few times) instead of failing with exit 12.
    #[arg(long, global = true)]
    pub(crate) rebase: bool,
    /// Idempotency key (lowercase UUIDv4) of the one change a mutating
    /// command sends. Rerunning the exact command with the same key is safe:
    /// the master applies it once and replays the original result
    /// (`"replayed": true`). The same key with a different change exits 12.
    /// Queue edits need `--revision` so a rerun sends the same change.
    #[arg(long, global = true, value_name = "KEY", value_parser = idempotency_key)]
    pub(crate) idempotency_key: Option<IdempotencyKey>,
    /// More log output on stderr (`TAU_LOG` overrides it).
    #[arg(short, long, global = true, action = ArgAction::Count)]
    pub(crate) verbose: u8,
    /// Session to open; defaults to the most recently active one.
    #[arg(long)]
    pub(crate) session: Option<SessionId>,
    /// Use the plain sink even on a terminal.
    #[arg(long)]
    pub(crate) plain: bool,
    /// Reprint the transcript at the new width on resize.
    #[arg(long, env = "TAU_REFLOW_ON_RESIZE")]
    pub(crate) reflow: bool,
    /// Do not ring the terminal bell for approvals and finished turns.
    #[arg(long, env = "TAU_NO_BELL")]
    pub(crate) no_bell: bool,
}

/// A session mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum ModeArg {
    Ask,
    Plan,
    Agent,
}

impl From<ModeArg> for Mode {
    fn from(mode: ModeArg) -> Self {
        match mode {
            ModeArg::Ask => Self::Ask,
            ModeArg::Plan => Self::Plan,
            ModeArg::Agent => Self::Agent,
        }
    }
}

/// A reasoning effort.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum ReasoningArg {
    Low,
    Medium,
    High,
}

impl From<ReasoningArg> for ReasoningLevel {
    fn from(level: ReasoningArg) -> Self {
        match level {
            ReasoningArg::Low => Self::Low,
            ReasoningArg::Medium => Self::Medium,
            ReasoningArg::High => Self::High,
        }
    }
}

/// A parse that ended the process: help, version or a usage error.
#[derive(Debug)]
pub(crate) struct ParseExit(clap::Error);

impl ParseExit {
    /// Prints clap's message and returns 0 for help and version, else [`Exit::Usage`].
    pub(crate) fn report(&self) -> ExitCode {
        // Printing help can fail only when stdout is gone; the exit code still tells.
        match self.0.print() {
            Ok(()) | Err(_) => {}
        }
        if self.0.use_stderr() {
            ExitCode::from(Exit::Usage.code())
        } else {
            ExitCode::SUCCESS
        }
    }

    /// clap's error kind.
    #[cfg(test)]
    pub(crate) fn kind(&self) -> clap::error::ErrorKind {
        self.0.kind()
    }
}

/// Parses `args`, the first being the program name.
///
/// # Errors
///
/// [`ParseExit`] for `--help`, `--version` and invalid arguments.
pub(crate) fn parse<I, T>(args: I) -> Result<Cli, ParseExit>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    Cli::try_parse_from(args).map_err(ParseExit)
}

fn idempotency_key(text: &str) -> Result<IdempotencyKey, String> {
    let key: IdempotencyKey = text
        .parse()
        .map_err(|_error| String::from("expected a lowercase hyphenated UUID"))?;
    let bytes = key.as_bytes();
    let version = bytes.get(6).map(|byte| byte >> 4);
    let variant = bytes.get(8).map(|byte| byte & 0xc0);
    if version == Some(4) && variant == Some(0x80) {
        Ok(key)
    } else {
        Err(String::from("expected a version-4 UUID"))
    }
}

fn seconds(text: &str) -> Result<Duration, String> {
    match text.parse::<u64>() {
        Ok(0) => Err(String::from("must be at least 1")),
        Ok(seconds) => Ok(Duration::from_secs(seconds)),
        Err(error) => Err(error.to_string()),
    }
}
