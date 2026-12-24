//! Arguments of approval and workspace-lane subcommands.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::Args;
use client_state::re_exports::{ApprovalId, SessionId, ToolCallId, TurnId};

#[derive(Debug, Args)]
pub(crate) struct ApprovalsArgs {
    /// Only this session; otherwise pending approvals of every session.
    #[arg(long, env = "HN_CODE_SESSION")]
    pub(crate) session: Option<SessionId>,
    /// Include recently resolved approvals (needs --session).
    #[arg(long, requires = "session")]
    pub(crate) recent: bool,
    /// Print the diff of each proposed change, and complete arguments instead of a preview.
    #[arg(long)]
    pub(crate) full: bool,
    /// Continue one session's listing below this `requested_seq` (needs --session).
    #[arg(long, requires = "session", value_name = "SEQ", value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) before: Option<u64>,
    /// Rows to list, 1 to 64.
    #[arg(long, default_value = "64", value_parser = clap::value_parser!(u16).range(1..=64))]
    pub(crate) limit: u16,
}

#[derive(Debug, Args)]
pub(crate) struct ScriptsArgs {
    /// The session.
    #[arg(long, env = "HN_CODE_SESSION")]
    pub(crate) session: SessionId,
    /// The turn; without it the latest one of the active branch.
    #[arg(long)]
    pub(crate) turn: Option<TurnId>,
    /// Print each script's complete source.
    #[arg(long)]
    pub(crate) full: bool,
    /// Continue the listing after the script with this `requested_seq`.
    #[arg(long, value_name = "SEQ", value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) after: Option<u64>,
}

#[derive(Debug, Args)]
pub(crate) struct CallsArgs {
    /// The session.
    #[arg(long, env = "HN_CODE_SESSION")]
    pub(crate) session: SessionId,
    /// The script's tool call, as `scripts` lists it.
    pub(crate) script: ToolCallId,
    /// The first call to list, counted from 1.
    #[arg(long, default_value = "1", value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) from: u32,
}

#[derive(Debug, Args)]
pub(crate) struct ApproveArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// The approval.
    pub(crate) approval: ApprovalId,
    /// Also add a session allow-rule `TOOL:EFFECT[:MATCHER]`, one that the
    /// approval offers (see `approvals --json`); MATCHER is `*`,
    /// `argv=WORD…` or `glob=PATTERN`.
    #[arg(long, value_name = "RULE")]
    pub(crate) remember: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct DenyArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// The approval.
    pub(crate) approval: ApprovalId,
    /// Reason shown to the model.
    #[arg(long, default_value = "")]
    pub(crate) reason: String,
}

#[derive(Debug, Args)]
pub(crate) struct ExecArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// Working directory relative to the project folder.
    #[arg(long, default_value = "")]
    pub(crate) cwd: String,
    /// Seconds before the command is killed, 1 to 1800.
    #[arg(long = "timeout-s", default_value = "600", value_parser = clap::value_parser!(u32).range(1..=1800))]
    pub(crate) timeout_s: u32,
    /// Wait for the command and print its output; the exit code follows its outcome.
    #[arg(long)]
    pub(crate) wait: bool,
    /// The command and its arguments, after `--`.
    #[arg(last = true, required = true, num_args = 1..=64)]
    pub(crate) argv: Vec<String>,
}
