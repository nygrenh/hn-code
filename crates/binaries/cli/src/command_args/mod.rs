use crate::prelude::*;

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum CredentialBackend {
    Filesystem,
    Native,
}

impl CredentialBackend {
    pub(crate) const fn platform_default() -> Self {
        if cfg!(target_os = "macos") {
            Self::Native
        } else {
            Self::Filesystem
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "tau-cli",
    about = "Tau command-line client",
    long_about = "Tau command-line client. Mutating commands record a private pending request before sending. After cancellation or an uncertain transport failure, rerun the exact same command to reuse its request ID; a changed command is rejected until the original receives a committed response."
)]
pub(crate) struct Cli {
    /// Replica database URL. TAU_REPLICA_DATABASE is used when omitted.
    #[arg(long)]
    pub(crate) replica_database: Option<String>,

    /// Master WebSocket URL. TAU_MASTER_URL is used when omitted.
    #[arg(long)]
    pub(crate) master_url: Option<String>,

    /// Session UUID. TAU_SESSION_ID is used when omitted.
    #[arg(long, global = true)]
    pub(crate) session_id: Option<String>,

    /// Credential backend. Linux defaults to filesystem; macOS defaults to native.
    #[arg(long, value_enum)]
    pub(crate) credential_backend: Option<CredentialBackend>,

    /// Directory for the explicitly selected filesystem credential backend.
    #[arg(long)]
    pub(crate) key_store: Option<PathBuf>,

    /// Durable pending-command record used for retry-stable request IDs.
    #[arg(long)]
    pub(crate) pending_file: Option<PathBuf>,

    #[command(subcommand)]
    pub(crate) command: Command,
}

impl Cli {
    #[cfg(test)]
    pub(crate) fn parse_from<I, T>(arguments: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        Self::try_parse_from(arguments)
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// List pending model tool approvals for the selected session.
    ApprovalList,
    /// List checkpoint labels and event sequences after synchronization.
    Checkpoints,
    /// Approve or deny one exact pending tool call.
    ApprovalRespond {
        approval_id: String,
        tool_call_id: String,
        #[arg(value_enum)]
        decision: ApprovalDecision,
    },
    /// Inspect the retained coding workspace and review its diff.
    WorkspaceStatus,
    /// Explicitly commit the retained workspace changes.
    WorkspaceCommit {
        message: String,
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Apply committed workspace changes, preserving conflicts.
    WorkspaceApply {
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Read bounded output from a retained workspace artifact.
    WorkspaceOutput { path: String },
    /// Remove an unchanged workspace; changed files and unapplied commits are preserved.
    WorkspaceCleanup,

    /// Show local state; requires --replica-database or TAU_REPLICA_DATABASE.
    Status,
    /// Synchronize the selected session from the master.
    Resume,
    /// Start an interactive chat session with the master.
    Chat,
    /// Create a new session.
    CreateSession {
        /// Stable UUID to use for this request.
        #[arg(long)]
        request_id: Option<String>,
    },
    /// List sessions known to the master, oldest first.
    ListSessions {
        /// Stable UUID to use for this request.
        #[arg(long)]
        request_id: Option<String>,
        /// Session id to resume listing after; omit to start from the oldest.
        #[arg(long)]
        after: Option<String>,
        /// Maximum sessions to return in one page.
        #[arg(long, default_value_t = 32)]
        page_sessions: u32,
    },
    /// Append a user message and return the durable assistant response.
    Message {
        content: String,
        /// Stable UUID to use for this request.
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Create a named checkpoint.
    Checkpoint {
        label: String,
        /// Stable UUID to use for this request.
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Complete the selected session.
    Complete {
        /// Stable UUID to use for this request.
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Execute an argv command in an isolated worktree on the master.
    Execute {
        /// Configured master workspace name.
        #[arg(long)]
        workspace: String,
        /// Git revision used as the isolated worktree start point.
        #[arg(long)]
        revision: String,
        /// Optional normalized directory relative to the worktree.
        #[arg(long)]
        directory: Option<String>,
        /// Explicit environment entry in KEY=VALUE form; inherited environment is disabled.
        #[arg(long = "env")]
        environment: Vec<String>,
        /// Finite execution timeout in milliseconds.
        #[arg(long, default_value_t = 30_000)]
        timeout_ms: u64,
        /// Maximum retained bytes per output stream.
        #[arg(long, default_value_t = 262_144)]
        output_limit: usize,
        /// Stable UUID to use for this request.
        #[arg(long)]
        request_id: Option<String>,
        /// Program followed by arguments. No shell parsing is performed.
        #[arg(required = true, trailing_var_arg = true)]
        argv: Vec<String>,
    },
    /// Inspect or edit the master-wide command queue.
    Queue {
        #[command(subcommand)]
        command: QueueCommand,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum ApprovalDecision {
    Approve,
    Deny,
}
impl From<ApprovalDecision> for protocol::ToolApprovalResponse {
    fn from(value: ApprovalDecision) -> Self {
        match value {
            ApprovalDecision::Approve => Self::Approve,
            ApprovalDecision::Deny => Self::Deny,
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum QueueCommand {
    List {
        #[arg(long)]
        after: Option<String>,
        #[arg(long, default_value_t = 32)]
        page_items: u32,
    },
    Watch {
        #[arg(long, default_value_t = 32)]
        page_items: u32,
    },
    Move {
        item_id: String,
        #[arg(long)]
        expected_queue_revision: u64,
        #[arg(long)]
        expected_item_revision: u64,
        #[arg(long)]
        position: u64,
        #[arg(long)]
        request_id: Option<String>,
    },
    ReplaceMessage {
        item_id: String,
        #[arg(long)]
        expected_queue_revision: u64,
        #[arg(long)]
        expected_item_revision: u64,
        content: String,
        #[arg(long)]
        request_id: Option<String>,
    },
    ReplaceExecute {
        item_id: String,
        #[arg(long)]
        expected_queue_revision: u64,
        #[arg(long)]
        expected_item_revision: u64,
        #[arg(long)]
        workspace: String,
        #[arg(long)]
        revision: String,
        #[arg(long)]
        directory: Option<String>,
        #[arg(long = "env")]
        environment: Vec<String>,
        #[arg(long, default_value_t = 30_000)]
        timeout_ms: u64,
        #[arg(long, default_value_t = 262_144)]
        output_limit: usize,
        #[arg(long)]
        request_id: Option<String>,
        #[arg(required = true, trailing_var_arg = true)]
        argv: Vec<String>,
    },
    Cancel {
        item_id: String,
        #[arg(long)]
        expected_queue_revision: u64,
        #[arg(long)]
        expected_item_revision: u64,
        #[arg(long)]
        request_id: Option<String>,
    },
}

impl Command {
    pub(crate) const fn name(&self) -> &'static str {
        match self {
            Self::ApprovalList => "approval_list",
            Self::Checkpoints => "checkpoints",
            Self::ApprovalRespond { .. } => "approval_respond",
            Self::WorkspaceStatus => "workspace_status",
            Self::WorkspaceCommit { .. } => "workspace_commit",
            Self::WorkspaceApply { .. } => "workspace_apply",
            Self::WorkspaceOutput { .. } => "workspace_output",
            Self::WorkspaceCleanup => "workspace_cleanup",
            Self::Status => "status",
            Self::Resume => "resume",
            Self::Chat => "chat",
            Self::CreateSession { .. } => "create_session",
            Self::ListSessions { .. } => "list_sessions",
            Self::Message { .. } => "message",
            Self::Checkpoint { .. } => "checkpoint",
            Self::Complete { .. } => "complete",
            Self::Execute { .. } => "execute",
            Self::Queue { command } => match command {
                QueueCommand::List { .. } => "queue_list",
                QueueCommand::Watch { .. } => "queue_watch",
                QueueCommand::Move { .. } => "queue_move",
                QueueCommand::ReplaceMessage { .. } => "queue_replace_message",
                QueueCommand::ReplaceExecute { .. } => "queue_replace_execute",
                QueueCommand::Cancel { .. } => "queue_cancel",
            },
        }
    }

    pub(crate) fn request_id(&self) -> Option<&str> {
        match self {
            Self::WorkspaceCommit { request_id, .. } | Self::WorkspaceApply { request_id } => {
                request_id.as_deref()
            }
            Self::Checkpoints
            | Self::ApprovalList
            | Self::ApprovalRespond { .. }
            | Self::WorkspaceStatus
            | Self::WorkspaceOutput { .. }
            | Self::WorkspaceCleanup => None,
            Self::CreateSession { request_id }
            | Self::ListSessions { request_id, .. }
            | Self::Message { request_id, .. }
            | Self::Checkpoint { request_id, .. }
            | Self::Complete { request_id } => request_id.as_deref(),
            Self::Execute { request_id, .. } => request_id.as_deref(),
            Self::Queue { command } => match command {
                QueueCommand::Move { request_id, .. }
                | QueueCommand::ReplaceMessage { request_id, .. }
                | QueueCommand::ReplaceExecute { request_id, .. }
                | QueueCommand::Cancel { request_id, .. } => request_id.as_deref(),
                QueueCommand::List { .. } | QueueCommand::Watch { .. } => None,
            },
            Self::Status | Self::Resume | Self::Chat => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_explicit_command() {
        for arguments in [
            vec!["tau-cli", "status"],
            vec!["tau-cli", "resume"],
            vec!["tau-cli", "chat"],
            vec!["tau-cli", "create-session"],
            vec!["tau-cli", "list-sessions"],
            vec!["tau-cli", "message", "hello"],
            vec!["tau-cli", "checkpoint", "ready"],
            vec!["tau-cli", "complete"],
            vec!["tau-cli", "queue", "list"],
            vec!["tau-cli", "queue", "watch"],
            vec![
                "tau-cli",
                "execute",
                "--workspace",
                "main",
                "--revision",
                "HEAD",
                "printf",
                "tau",
            ],
        ] {
            Cli::parse_from(arguments).unwrap();
        }
    }

    #[test]
    fn rejects_the_old_ambiguous_positional_interface() {
        Cli::parse_from(["tau-cli", "hello"]).unwrap_err();
    }

    #[test]
    fn list_sessions_exposes_its_name_and_request_id() {
        let request_id = "00000000-0000-4000-8000-000000000002";
        let cli = Cli::parse_from([
            "tau-cli",
            "list-sessions",
            "--request-id",
            request_id,
            "--after",
            "00000000-0000-4000-8000-000000000003",
            "--page-sessions",
            "10",
        ])
        .unwrap();
        assert_eq!(cli.command.name(), "list_sessions");
        assert_eq!(cli.command.request_id(), Some(request_id));
    }

    #[test]
    fn queue_edits_expose_a_stable_request_id() {
        let request_id = "00000000-0000-4000-8000-000000000001";
        let cli = Cli::parse_from([
            "tau-cli",
            "queue",
            "cancel",
            "00000000-0000-4000-8000-000000000002",
            "--expected-queue-revision",
            "1",
            "--expected-item-revision",
            "1",
            "--request-id",
            request_id,
        ])
        .unwrap();
        assert_eq!(cli.command.name(), "queue_cancel");
        assert_eq!(cli.command.request_id(), Some(request_id));
    }

    #[test]
    fn parses_explicit_request_and_linux_credential_configuration() {
        let request_id = "00000000-0000-4000-8000-000000000001";
        let cli = Cli::parse_from([
            "tau-cli",
            "--credential-backend",
            "filesystem",
            "--key-store",
            "/tmp/tau-keys",
            "message",
            "--request-id",
            request_id,
            "hello",
        ])
        .unwrap();
        assert_eq!(cli.credential_backend, Some(CredentialBackend::Filesystem));
        assert_eq!(cli.command.request_id(), Some(request_id));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_defaults_to_the_explicit_filesystem_adapter() {
        assert_eq!(
            CredentialBackend::platform_default(),
            CredentialBackend::Filesystem
        );
    }
}

#[cfg(test)]
mod workflow_tests {
    use super::Cli;
    use crate::prelude::*;
    #[test]
    fn approval_requires_an_explicit_decision_and_exact_correlation_arguments() {
        let approval = "00000000-0000-4000-8000-000000000001";
        for decision in ["approve", "deny"] {
            Cli::parse_from(["tau-cli", "approval-respond", approval, "call-1", decision]).unwrap();
        }
        Cli::parse_from(["tau-cli", "approval-respond", approval, "approve"]).unwrap_err();
        Cli::parse_from(["tau-cli", "approval-respond", approval, "call-1", "maybe"]).unwrap_err();
    }
    #[test]
    fn workspace_mutations_accept_explicit_retry_identity() {
        let request = "00000000-0000-4000-8000-000000000001";
        for args in [
            vec![
                "tau-cli",
                "workspace-commit",
                "reviewed change",
                "--request-id",
                request,
            ],
            vec!["tau-cli", "workspace-apply", "--request-id", request],
        ] {
            let cli = Cli::parse_from(args).unwrap();
            assert_eq!(cli.command.request_id(), Some(request));
        }
        for args in [
            vec!["tau-cli", "approval-list"],
            vec!["tau-cli", "workspace-status"],
            vec!["tau-cli", "workspace-output", "@output"],
            vec!["tau-cli", "workspace-cleanup"],
            vec!["tau-cli", "checkpoints"],
        ] {
            Cli::parse_from(args).unwrap();
        }
    }
}
