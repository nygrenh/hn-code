use crate::prelude::*;

use crate::{Command, Id, Message, validate_request_id};

/// Bounded simultaneous approval requests, shared by master and clients.
pub const MAX_PENDING_TOOL_APPROVALS: usize = 32;
/// Approval requests expire after this finite wait.
pub const TOOL_APPROVAL_TIMEOUT_MS: u64 = 120_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case")]
pub enum ToolApprovalResponse {
    Approve,
    Deny,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case")]
pub enum ToolApprovalOutcome {
    Approved,
    Denied,
    TimedOut,
    Cancelled,
    Disconnected,
}

/// Passive wire request. Arguments are shown exactly as submitted to the tool.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct ToolApprovalRequest {
    pub approval_id: Id,
    pub session_id: Id,
    pub tool_call_id: String,
    pub tool_name: String,
    pub arguments: String,
    pub timeout_ms: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct ToolApprovalList {
    pub request_id: Id,
    pub session_id: Id,
    pub pending: Vec<ToolApprovalRequest>,
}
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct ToolApprovalResolved {
    pub request_id: Id,
    pub session_id: Id,
    pub approval_id: Id,
    pub decision: ToolApprovalResponse,
}
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct WorkspaceInspection {
    pub request_id: Id,
    pub session_id: Id,
    pub base_revision: String,
    pub head_revision: String,
    pub branch: String,
    pub path: String,
    pub status: String,
    pub diff: String,
    pub truncated: bool,
}
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct WorkspaceResult {
    pub request_id: Id,
    pub session_id: Id,
    pub revision: String,
}
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct WorkspaceArtifact {
    pub request_id: Id,
    pub session_id: Id,
    pub path: String,
    pub content: String,
}

#[derive(serde::Deserialize)]
#[serde(crate = "serde", deny_unknown_fields)]
pub(crate) struct ApprovalEventData {
    pub approval_id: Id,
    pub tool_call_id: String,
    pub tool_name: String,
    pub outcome: ToolApprovalOutcome,
}
pub(crate) fn validate_approval_event(value: &ApprovalEventData) -> Result<(), Error> {
    validate_request_id(value.approval_id, "approval decision")?;
    if !valid_tool_text(&value.tool_call_id) || !valid_tool_text(&value.tool_name) {
        return Err(protocol_err!(
            InvalidCorrelation,
            "approval tool correlation is invalid"
        ));
    }
    Ok(())
}
fn valid_tool_text(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128
}
fn validate_request(request: &ToolApprovalRequest) -> Result<(), Error> {
    validate_request_id(request.approval_id, "tool approval")?;
    validate_request_id(request.session_id, "approval session")?;
    if !valid_tool_text(&request.tool_call_id)
        || !valid_tool_text(&request.tool_name)
        || request.arguments.len() > 48 * 1024
        || request.timeout_ms == 0
        || request.timeout_ms > TOOL_APPROVAL_TIMEOUT_MS
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "tool approval request is invalid"
        ));
    }
    Ok(())
}
pub(crate) fn validate_workflow_command(command: &Command) -> Result<(), Error> {
    let session_id = match command {
        Command::ListToolApprovals { session_id, .. }
        | Command::RespondToolApproval { session_id, .. }
        | Command::InspectWorkspace { session_id, .. }
        | Command::CommitWorkspace { session_id, .. }
        | Command::ApplyWorkspace { session_id, .. }
        | Command::ReadWorkspaceArtifact { session_id, .. }
        | Command::CleanupWorkspace { session_id, .. } => *session_id,
        _ => return Ok(()),
    };
    validate_request_id(session_id, "workflow session")?;
    match command {
        Command::RespondToolApproval {
            approval_id,
            tool_call_id,
            ..
        } => {
            validate_request_id(*approval_id, "approval response")?;
            if !valid_tool_text(tool_call_id) {
                return Err(protocol_err!(
                    InvalidCorrelation,
                    "approval tool correlation is invalid"
                ));
            }
        }
        Command::CommitWorkspace { message, .. }
            if message.trim().is_empty() || message.len() > 4096 =>
        {
            return Err(protocol_err!(
                InvalidCorrelation,
                "commit message is invalid"
            ));
        }
        Command::ReadWorkspaceArtifact { path, .. } if path.is_empty() || path.len() > 4096 => {
            return Err(protocol_err!(
                InvalidCorrelation,
                "artifact path is invalid"
            ));
        }
        _ => {}
    }
    Ok(())
}
pub(crate) fn validate_workflow_message(message: &Message) -> Result<(), Error> {
    let (request_id, session_id) = match message {
        Message::ToolApprovalRequest(value) => return validate_request(value),
        Message::ToolApprovalList(value) => {
            if value.pending.len() > MAX_PENDING_TOOL_APPROVALS {
                return Err(protocol_err!(
                    InvalidCorrelation,
                    "too many pending approvals"
                ));
            }
            let mut ids = std::collections::BTreeSet::new();
            for request in &value.pending {
                validate_request(request)?;
                if request.session_id != value.session_id || !ids.insert(request.approval_id) {
                    return Err(protocol_err!(
                        InvalidCorrelation,
                        "approval list correlation is invalid"
                    ));
                }
            }
            (value.request_id, value.session_id)
        }
        Message::ToolApprovalResolved(value) => {
            validate_request_id(value.approval_id, "resolved approval")?;
            (value.request_id, value.session_id)
        }
        Message::WorkspaceInspection(value) => {
            if value.status.len() + value.diff.len() > 32 * 1024 || value.path.len() > 4096 {
                return Err(protocol_err!(
                    InvalidCorrelation,
                    "workspace inspection is too large"
                ));
            }
            (value.request_id, value.session_id)
        }
        Message::WorkspaceResult(value) => (value.request_id, value.session_id),
        Message::WorkspaceArtifact(value) => {
            if value.content.len() > 32 * 1024 || value.path.len() > 4096 {
                return Err(protocol_err!(
                    InvalidCorrelation,
                    "workspace artifact is too large"
                ));
            }
            (value.request_id, value.session_id)
        }
        _ => return Ok(()),
    };
    validate_request_id(request_id, "workflow response")?;
    validate_request_id(session_id, "workflow response session")
}
