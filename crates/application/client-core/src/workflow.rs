use crate::prelude::*;

use id_base::{Id, RequestId};
use protocol::{Command, Frame, Message, ToolApprovalResponse};
use replica::ReplicaStore;

impl<S: ReplicaStore> Client<S> {
    /// Lists live approval requests for this client's session.
    pub fn list_tool_approvals_command(&self, request_id: RequestId) -> Frame {
        self.workflow(Command::ListToolApprovals {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
        })
    }
    /// Replies to the exact approval and provider call correlation shown by master.
    /// Master rejects stale, duplicate, expired or differently correlated replies.
    pub fn respond_tool_approval_command(
        &self,
        request_id: RequestId,
        approval_id: Id,
        tool_call_id: impl Into<String>,
        decision: ToolApprovalResponse,
    ) -> Frame {
        self.workflow(Command::RespondToolApproval {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            approval_id,
            tool_call_id: tool_call_id.into(),
            decision,
        })
    }
    /// Inspects retained workspace status and diff without changing files.
    pub fn inspect_workspace_command(&self, request_id: RequestId) -> Frame {
        self.workflow(Command::InspectWorkspace {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
        })
    }
    /// Explicitly commits retained workspace changes using a retry-stable request id.
    pub fn commit_workspace_command(
        &self,
        request_id: RequestId,
        message: impl Into<String>,
    ) -> Frame {
        self.workflow(Command::CommitWorkspace {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            message: message.into(),
        })
    }
    /// Explicitly requests a conflict-preserving apply to the configured repository.
    pub fn apply_workspace_command(&self, request_id: RequestId) -> Frame {
        self.workflow(Command::ApplyWorkspace {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
        })
    }
    /// Reads one bounded retained execution artifact below the session workspace.
    pub fn workspace_artifact_command(
        &self,
        request_id: RequestId,
        path: impl Into<String>,
    ) -> Frame {
        self.workflow(Command::ReadWorkspaceArtifact {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
            path: path.into(),
        })
    }
    /// Requests cleanup; master preserves dirty files and unapplied commits.
    pub fn cleanup_workspace_command(&self, request_id: RequestId) -> Frame {
        self.workflow(Command::CleanupWorkspace {
            request_id: request_id.into(),
            session_id: self.session_id.into(),
        })
    }
    fn workflow(&self, command: Command) -> Frame {
        Frame::new(Message::Command(command))
    }
}
