//! Subcommands and their arguments.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand};
use client_state::re_exports::{InviteId, ProfileId, ProjectId, SessionId};

use super::{ModeArg, ReasoningArg};

pub(crate) use work::{ApplyArgs, ApprovalsArgs, ApproveArgs, CommitArgs, DenyArgs, ExecArgs};

mod work;

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Registered masters.
    #[command(subcommand)]
    Masters(MastersCommand),
    /// Sessions of a master.
    #[command(subcommand)]
    Sessions(SessionsCommand),
    /// Projects of a master.
    #[command(subcommand)]
    Projects(ProjectsCommand),
    /// Model profiles of a master.
    #[command(subcommand)]
    Profiles(ProfilesCommand),
    /// Send a message to a session.
    Send(SendArgs),
    /// Stop the running turn of a session.
    Stop(StopArgs),
    /// Print a session's transcript as it commits.
    Follow(FollowArgs),
    /// List approvals waiting for an answer.
    Approvals(ApprovalsArgs),
    /// Approve a tool call; the first answer wins.
    Approve(ApproveArgs),
    /// Deny a tool call; the first answer wins.
    Deny(DenyArgs),
    /// Run a command in a session's worktree (not mode-gated).
    Exec(ExecArgs),
    /// Commit a session's worktree.
    Commit(CommitArgs),
    /// Merge a session's branch into the repository.
    Apply(ApplyArgs),
}

#[derive(Debug, Subcommand)]
pub(crate) enum MastersCommand {
    /// Pair with a master. Reads the invite URI, or with `--master-key` the
    /// pairing code, from stdin without echo.
    Add(MastersAdd),
    /// List registered masters.
    Ls,
}

#[derive(Debug, Args)]
pub(crate) struct MastersAdd {
    /// Local label for the master.
    #[arg(long)]
    pub(crate) label: Option<String>,
    /// Name this device registers under.
    #[arg(long, env = "TAU_DEVICE_NAME")]
    pub(crate) device_name: Option<String>,
    /// The master's static key (64 hex digits), instead of an invite URI.
    #[arg(long, requires_all = ["endpoint", "invite_id"])]
    pub(crate) master_key: Option<String>,
    /// Endpoint of the master; repeat for several.
    #[arg(long, requires = "master_key")]
    pub(crate) endpoint: Vec<String>,
    /// The invite id.
    #[arg(long, requires = "master_key")]
    pub(crate) invite_id: Option<InviteId>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum SessionsCommand {
    /// List sessions, most recent activity first.
    Ls(SessionsLs),
    /// Create a session.
    New(SessionsNew),
}

#[derive(Debug, Args)]
pub(crate) struct SessionsLs {
    /// Only sessions of this project.
    #[arg(long)]
    pub(crate) project: Option<ProjectId>,
    /// Include archived sessions.
    #[arg(long)]
    pub(crate) archived: bool,
    /// Rows to list, 1 to 200.
    #[arg(long, default_value = "50", value_parser = clap::value_parser!(u16).range(1..=200))]
    pub(crate) limit: u16,
}

#[derive(Debug, Args)]
pub(crate) struct SessionsNew {
    /// The project; optional when the master has exactly one.
    #[arg(long)]
    pub(crate) project: Option<ProjectId>,
    /// Title; omitted means an automatic title.
    #[arg(long)]
    pub(crate) title: Option<String>,
    /// Session mode.
    #[arg(long, value_enum)]
    pub(crate) mode: Option<ModeArg>,
    /// Default model profile.
    #[arg(long, requires = "mode")]
    pub(crate) profile: Option<ProfileId>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ProjectsCommand {
    /// Register a repository on the master as a project.
    Add(ProjectsAdd),
    /// List projects.
    Ls(ProjectsLs),
}

#[derive(Debug, Args)]
pub(crate) struct ProjectsAdd {
    /// Project name.
    pub(crate) name: String,
    /// Absolute repository path on the master's machine.
    pub(crate) path: String,
    /// Default branch; detected when omitted.
    #[arg(long)]
    pub(crate) branch: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct ProjectsLs {
    /// Include archived projects.
    #[arg(long)]
    pub(crate) archived: bool,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ProfilesCommand {
    /// Add a model profile. The API key is read from stdin without echo.
    Add(ProfilesAdd),
    /// List model profiles.
    Ls,
}

#[derive(Debug, Args)]
pub(crate) struct ProfilesAdd {
    /// Profile name.
    pub(crate) name: String,
    /// Provider kind, for example `openai`.
    #[arg(long)]
    pub(crate) provider: String,
    /// Model name.
    #[arg(long)]
    pub(crate) model: String,
    /// Custom provider base URL.
    #[arg(long)]
    pub(crate) base_url: Option<String>,
    /// Output token cap.
    #[arg(long)]
    pub(crate) max_output_tokens: Option<u32>,
    /// Temperature × 1000.
    #[arg(long)]
    pub(crate) temperature_milli: Option<u16>,
    /// Reasoning effort.
    #[arg(long, value_enum)]
    pub(crate) reasoning: Option<ReasoningArg>,
    /// Store no API key (for providers that need none).
    #[arg(long)]
    pub(crate) no_secret: bool,
}

#[derive(Debug, Args)]
pub(crate) struct SendArgs {
    /// The session.
    #[arg(long, env = "TAU_SESSION")]
    pub(crate) session: SessionId,
    /// Deliver into the running turn instead of queueing a new one.
    #[arg(long)]
    pub(crate) steer: bool,
    /// Model profile for this turn.
    #[arg(long)]
    pub(crate) profile: Option<ProfileId>,
    /// Mode for this turn.
    #[arg(long, value_enum)]
    pub(crate) mode: Option<ModeArg>,
    /// Wait for the turn to finish and print it; the exit code follows its outcome.
    #[arg(long)]
    pub(crate) wait: bool,
    /// Message text; read from stdin when omitted or `-`.
    pub(crate) text: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct StopArgs {
    /// The session.
    #[arg(long, env = "TAU_SESSION")]
    pub(crate) session: SessionId,
    /// Also cancel everything queued.
    #[arg(long)]
    pub(crate) all: bool,
}

#[derive(Debug, Args)]
pub(crate) struct FollowArgs {
    /// The session.
    #[arg(long, env = "TAU_SESSION")]
    pub(crate) session: SessionId,
    /// Print the history and exit instead of following live.
    #[arg(long)]
    pub(crate) replay_only: bool,
}
