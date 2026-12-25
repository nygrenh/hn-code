//! Subcommands and their arguments.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::{Args, Subcommand};
use client_state::re_exports::{ProfileId, ProjectId, SessionId};

use super::ModeArg;

pub(crate) use pairing::{
    DeviceArg, DevicesCommand, DevicesRename, InvitesCommand, InvitesCreate, InvitesRevoke,
    MastersAdd, MastersCommand, MastersRm, MastersSet, Switch,
};

#[cfg(test)]
pub(crate) use profiles::usd_per_mtok;
pub(crate) use profiles::{
    ModelsCommand, ModelsLs, ParamArgs, ProfilesAdd, ProfilesCheck, ProfilesCommand,
    ProfilesUpdate, ProviderArg, ReasoningArg, RoutingArgs,
};

pub(crate) use choices::{AnswerArg, ChoiceAnswerArgs, ChoiceCommand};
pub(crate) use defaults::{DefaultsCommand, DefaultsSet};
pub(crate) use environment::{EnvActivate, EnvCapture, EnvCommand, EnvConfigure, EnvShow};
pub(crate) use history::{
    BranchCommand, BranchList, BranchSwitch, EditResendArgs, OverrideArgs, PolicyCommand,
    PolicySet, RegenerateArgs, RetryArgs, SessionArg, TitleCommand,
};
pub(crate) use master::{MasterCommand, MasterStart, MasterTarget};
pub(crate) use plans::{PlansCommand, PlansShow};
pub(crate) use queue::{
    QueueArgs, QueueCancel, QueueCommand, QueueEdit, QueueLs, QueueMoveArgs, QueueSteer,
};
pub(crate) use servers::{ServersCommand, ServersSet};
pub(crate) use setup::SetupArgs;
pub(crate) use work::{ApprovalsArgs, ApproveArgs, CallsArgs, DenyArgs, ExecArgs, ScriptsArgs};

mod choices;
mod defaults;
mod environment;
mod history;
mod master;
mod pairing;
mod plans;
mod profiles;
mod queue;
mod servers;
mod setup;
mod work;

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Guided setup: master, device, model, project and first session. `--non-interactive` for scripts.
    Setup(SetupArgs),
    /// The local master process: start, stop or show it.
    #[command(subcommand)]
    Master(MasterCommand),
    /// Registered masters.
    #[command(subcommand)]
    Masters(MastersCommand),
    /// Devices paired with a master.
    #[command(subcommand)]
    Devices(DevicesCommand),
    /// Invites of a master, for pairing another device.
    #[command(subcommand)]
    Invites(InvitesCommand),
    /// Sessions of a master.
    #[command(subcommand)]
    Sessions(SessionsCommand),
    /// Projects of a master.
    #[command(subcommand)]
    Projects(ProjectsCommand),
    /// Model profiles of a master.
    #[command(subcommand)]
    Profiles(ProfilesCommand),
    /// Model servers: how many requests each gets at the same time and who goes next.
    #[command(subcommand)]
    Servers(ServersCommand),
    /// What new sessions start with: mode, model and what runs without asking.
    #[command(subcommand)]
    Defaults(DefaultsCommand),
    /// Model catalogues the master reads from providers.
    #[command(subcommand)]
    Models(ModelsCommand),
    /// Send a message to a session.
    Send(SendArgs),
    /// Stop the running turn of a session.
    Stop(StopArgs),
    /// Print a session's transcript as it commits.
    Follow(FollowArgs),
    /// List approvals waiting for an answer.
    Approvals(ApprovalsArgs),
    /// List the scripts a turn ran, oldest first.
    Scripts(ScriptsArgs),
    /// List the calls a script made, in order.
    Calls(CallsArgs),
    /// Approve a tool call; the first answer wins.
    Approve(ApproveArgs),
    /// Deny a tool call; the first answer wins.
    Deny(DenyArgs),
    /// Plans the model proposed: show one, accept it or put it aside.
    #[command(subcommand)]
    Plans(PlansCommand),
    /// Run a command in a session's project folder (not mode-gated).
    Exec(ExecArgs),
    /// A session's queue: list or follow it, or edit a queued item.
    Queue(QueueArgs),
    /// Run a turn again as a new branch with the same message.
    Regenerate(RegenerateArgs),
    /// Edit a turn's message and resend it as a new branch.
    EditResend(EditResendArgs),
    /// Retry a failed, interrupted or stopped item.
    Retry(RetryArgs),
    /// The turn tree: list branches or switch the active one.
    #[command(subcommand)]
    Branch(BranchCommand),
    /// The session policy: mode, default profile, approval timeout, allow-rules.
    #[command(subcommand)]
    Policy(PolicyCommand),
    /// Session titles.
    #[command(subcommand)]
    Title(TitleCommand),
}

impl Command {
    /// Whether the command sends exactly one change to a master, so
    /// `--idempotency-key` applies to it.
    pub(crate) const fn mutates(&self) -> bool {
        match self {
            Self::Setup(_)
            | Self::Master(_)
            | Self::Masters(_)
            | Self::Models(_)
            | Self::Follow(_)
            | Self::Approvals(_)
            | Self::Scripts(_)
            | Self::Calls(_) => false,
            Self::Devices(command) => !matches!(command, DevicesCommand::Ls),
            Self::Invites(command) => {
                !matches!(command, InvitesCommand::Setup | InvitesCommand::Ls)
            }
            Self::Sessions(command) => !matches!(
                command,
                SessionsCommand::Setup
                    | SessionsCommand::Ls(_)
                    | SessionsCommand::Show(_)
                    | SessionsCommand::Context(_)
                    | SessionsCommand::Summary(_)
                    | SessionsCommand::SummaryChoice(ChoiceCommand::Show(_))
                    | SessionsCommand::Files(_)
                    | SessionsCommand::Search(_)
            ),
            Self::Projects(command) => !matches!(
                command,
                ProjectsCommand::Setup | ProjectsCommand::Ls(_) | ProjectsCommand::Env(_)
            ),
            Self::Profiles(command) => {
                !matches!(command, ProfilesCommand::Ls | ProfilesCommand::Check(_))
            }
            Self::Defaults(_) | Self::Servers(_) => false,
            Self::Plans(command) => !matches!(command, PlansCommand::Show(_)),
            Self::Queue(queue) => !matches!(queue.command, None | Some(QueueCommand::Ls(_))),
            Self::Branch(command) => matches!(command, BranchCommand::Switch(_)),
            Self::Policy(command) => matches!(command, PolicyCommand::Set(_)),
            Self::Send(_)
            | Self::Stop(_)
            | Self::Approve(_)
            | Self::Deny(_)
            | Self::Exec(_)
            | Self::Regenerate(_)
            | Self::EditResend(_)
            | Self::Retry(_)
            | Self::Title(_) => true,
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum SessionsCommand {
    /// Choose a project and model interactively, then create a session.
    Setup,
    /// List sessions, most recent activity first.
    Ls(SessionsLs),
    /// Create a session.
    New(SessionsNew),
    /// Show one session with its policy and allow-rules.
    Show(SessionArg),
    /// Show how much of the model's space the conversation uses.
    Context(SessionArg),
    /// Let the model summarise the older messages and read the summary instead of them. Waits
    /// until it is written, or prints why it was not.
    Summarise(SessionsSummarise),
    /// Show the summary that the model reads instead of the older messages.
    Summary(SessionArg),
    /// Let the model read the older messages again instead of the summary.
    UndoSummary(SessionArg),
    /// Use an undone summary again.
    RedoSummary(SessionArg),
    /// The question which model summarises a conversation that does not fit the next one.
    #[command(subcommand)]
    SummaryChoice(ChoiceCommand),
    /// List a session's scratch folder, or write one of its files to stdout.
    Files(SessionsFiles),
    /// Rename a session.
    Rename(SessionsRename),
    /// Archive an idle session.
    Archive(SessionArg),
    /// Unarchive a session.
    Unarchive(SessionArg),
    /// Delete a session and its history; the project folder stays.
    Delete(SessionsDelete),
    /// Search session titles.
    Search(SessionsSearch),
}

#[derive(Debug, Args)]
pub(crate) struct SessionsSummarise {
    /// The session.
    pub(crate) session: SessionId,
    /// What the summary should pay attention to.
    #[arg(long, default_value = "")]
    pub(crate) focus: String,
}

#[derive(Debug, Args)]
pub(crate) struct SessionsFiles {
    /// The session.
    pub(crate) session: SessionId,
    /// A folder or file in the scratch folder, with `/` between names.
    #[arg(default_value = "")]
    pub(crate) path: String,
}

#[derive(Debug, Args)]
pub(crate) struct SessionsRename {
    /// The session.
    pub(crate) session: SessionId,
    /// The new title.
    pub(crate) title: String,
}

#[derive(Debug, Args)]
pub(crate) struct SessionsDelete {
    /// The session.
    pub(crate) session: SessionId,
    /// Confirm the deletion; it cannot be undone.
    #[arg(long)]
    pub(crate) yes: bool,
}

#[derive(Debug, Args)]
pub(crate) struct SessionsSearch {
    /// Words to find in titles.
    pub(crate) query: String,
    /// Only sessions of this project.
    #[arg(long)]
    pub(crate) project: Option<ProjectId>,
    /// Include archived sessions.
    #[arg(long)]
    pub(crate) archived: bool,
    /// Results, 1 to 100.
    #[arg(long, default_value = "20", value_parser = clap::value_parser!(u16).range(1..=100))]
    pub(crate) limit: u16,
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
    /// Session mode; without it the master's saved default applies.
    #[arg(long, value_enum)]
    pub(crate) mode: Option<ModeArg>,
    /// Default model profile; without it the master's saved default applies.
    #[arg(long)]
    pub(crate) profile: Option<ProfileId>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ProjectsCommand {
    /// Register a repository and create its first session interactively.
    Setup,
    /// Register a repository on the master as a project.
    Add(ProjectsAdd),
    /// List projects.
    Ls(ProjectsLs),
    /// Rename a project.
    Rename(ProjectsRename),
    /// Archive a project whose sessions are all archived.
    Archive(ProjectArg),
    /// Unarchive an archived project.
    Unarchive(ProjectArg),
    /// The captured dev shell that a project's commands run in.
    #[command(subcommand)]
    Env(EnvCommand),
}

#[derive(Debug, Args)]
pub(crate) struct ProjectsAdd {
    /// Project name.
    pub(crate) name: String,
    /// Repository path; relative and `~` paths are resolved for a local master.
    pub(crate) path: String,
}

#[derive(Debug, Args)]
pub(crate) struct ProjectsRename {
    /// The project.
    pub(crate) project: ProjectId,
    /// New name.
    pub(crate) name: String,
}

#[derive(Debug, Args)]
pub(crate) struct ProjectArg {
    /// The project.
    pub(crate) project: ProjectId,
}

#[derive(Debug, Args)]
pub(crate) struct ProjectsLs {
    /// Include archived projects.
    #[arg(long)]
    pub(crate) archived: bool,
}

#[derive(Debug, Args)]
pub(crate) struct SendArgs {
    /// The session.
    #[arg(long, env = "HN_CODE_SESSION")]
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
    #[arg(long, env = "HN_CODE_SESSION")]
    pub(crate) session: SessionId,
    /// Also cancel everything queued.
    #[arg(long)]
    pub(crate) all: bool,
}

#[derive(Debug, Args)]
pub(crate) struct FollowArgs {
    /// The session.
    #[arg(long, env = "HN_CODE_SESSION")]
    pub(crate) session: SessionId,
    /// Print the history and exit instead of following live.
    #[arg(long)]
    pub(crate) replay_only: bool,
    /// Also print live records, each once and in arrival order: text deltas,
    /// tool and workspace-action output (`output`, UTF-8 text with byte
    /// offsets), tool-argument text (`tool_args_delta`) and gaps. Implies
    /// NDJSON output.
    #[arg(long, conflicts_with = "replay_only")]
    pub(crate) stream: bool,
}
