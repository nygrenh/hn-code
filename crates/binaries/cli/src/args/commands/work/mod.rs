//! Arguments of approval and workspace-lane subcommands.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::Args;
use client_state::re_exports::{ApprovalId, SessionId};

#[derive(Debug, Args)]
pub(crate) struct ApprovalsArgs {
    /// Only this session; otherwise pending approvals of every session.
    #[arg(long, env = "HN_CODE_SESSION")]
    pub(crate) session: Option<SessionId>,
    /// Include recently resolved approvals (needs --session).
    #[arg(long, requires = "session")]
    pub(crate) recent: bool,
    /// Rows to list, 1 to 64.
    #[arg(long, default_value = "64", value_parser = clap::value_parser!(u16).range(1..=64))]
    pub(crate) limit: u16,
}

#[derive(Debug, Args)]
pub(crate) struct ApproveArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// The approval.
    pub(crate) approval: ApprovalId,
    /// Also add a session allow-rule `TOOL:EFFECT[:MATCHER]`; MATCHER is `*`,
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
    /// Working directory relative to the session worktree root.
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

#[derive(Debug, Args)]
pub(crate) struct CommitArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// Commit message.
    #[arg(short, long)]
    pub(crate) message: String,
    /// Wait for the commit; the exit code follows its outcome.
    #[arg(long)]
    pub(crate) wait: bool,
}

#[derive(Debug, Args)]
pub(crate) struct ApplyArgs {
    /// The session.
    pub(crate) session: SessionId,
    /// Branch to merge into; the project's default branch when omitted.
    #[arg(long)]
    pub(crate) target: Option<String>,
    /// Wait for the apply; the exit code follows its outcome.
    #[arg(long)]
    pub(crate) wait: bool,
}
