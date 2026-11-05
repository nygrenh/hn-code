use crate::prelude::*;

use crate::connection::MasterEndpoint;
use agent::{Approval, ToolCall};
use exec::Cancellation;
use id_base::{Id, RequestId, SessionId};
use protocol::{ToolApprovalOutcome, ToolApprovalRequest};
pub(crate) use registry::ApprovalRegistry;
use session::SessionRepository;
use std::time::Duration;
use time_base::Timestamp;
mod registry;

impl<R: SessionRepository + Send + Sync + 'static> MasterEndpoint<R> {
    /// Requests exact-call approval from trusted connected clients, with a finite
    /// deadline. Cancellation is polled every 20 ms; timeout, absent peers and
    /// disconnect deny execution. The pending entry is removed on every exit,
    /// including dropping this future. A durable decision is appended before an
    /// approved call can execute. Persistence failure leaves the tool unexecuted.
    /// No blocking work or detached task is started; decisions follow call order.
    pub(crate) async fn request_tool_approval(
        &self,
        session_id: Id,
        call: &ToolCall,
        cancellation: Cancellation,
    ) -> Result<Approval, Error> {
        let approval_id = RequestId::new()
            .map_err(|error| master_err!(Entropy, "failed to generate approval id", error))?;
        let outcome = if cancellation.is_cancelled() {
            ToolApprovalOutcome::Cancelled
        } else if let Some(policy) = self.approval_policy.as_ref() {
            match policy.approve(call) {
                Approval::Approved => ToolApprovalOutcome::Approved,
                Approval::Denied => ToolApprovalOutcome::Denied,
            }
        } else {
            let timeout_ms = (self.config.model_timeout().as_millis() / 2)
                .clamp(1, u128::from(protocol::TOOL_APPROVAL_TIMEOUT_MS))
                as u64;
            let timeout = Duration::from_millis(timeout_ms);
            let request = ToolApprovalRequest {
                approval_id: approval_id.into(),
                session_id,
                tool_call_id: call.id().as_str().to_owned(),
                tool_name: call.name().to_owned(),
                arguments: call.arguments().to_owned(),
                timeout_ms,
            };
            match self.approvals.register(request, &self.codec, timeout)? {
                None => ToolApprovalOutcome::Disconnected,
                Some((_guard, mut receiver)) => {
                    let deadline = tokio::time::sleep(timeout);
                    tokio::pin!(deadline);
                    let mut poll = tokio::time::interval(Duration::from_millis(20));
                    loop {
                        tokio::select! { biased;
                            _=&mut deadline=>break ToolApprovalOutcome::TimedOut,
                            result=&mut receiver=>break result.unwrap_or(ToolApprovalOutcome::Disconnected),
                            _=poll.tick()=>{if cancellation.is_cancelled() {break ToolApprovalOutcome::Cancelled;}}
                        }
                    }
                }
            }
        };
        let outcome = if cancellation.is_cancelled() {
            ToolApprovalOutcome::Cancelled
        } else {
            outcome
        };
        let domain_outcome = match outcome {
            ToolApprovalOutcome::Approved => event_log::ToolApprovalOutcome::Approved,
            ToolApprovalOutcome::Denied => event_log::ToolApprovalOutcome::Denied,
            ToolApprovalOutcome::TimedOut => event_log::ToolApprovalOutcome::TimedOut,
            ToolApprovalOutcome::Cancelled => event_log::ToolApprovalOutcome::Cancelled,
            ToolApprovalOutcome::Disconnected => event_log::ToolApprovalOutcome::Disconnected,
        };
        let decision = event_log::ToolApprovalDecision::try_new(
            approval_id,
            call.id().as_str().to_owned(),
            call.name().to_owned(),
            domain_outcome,
        )
        .map_err(|error| master_err!(Service, "tool approval decision is invalid", error))?;
        self.service
            .append_tool_approval_decision(
                SessionId::from_uuid(session_id),
                Timestamp::now_utc(),
                decision,
            )
            .await
            .map_err(|error| {
                master_err!(Service, "failed to persist tool approval decision", error)
            })?;
        Ok(if outcome == ToolApprovalOutcome::Approved {
            Approval::Approved
        } else {
            Approval::Denied
        })
    }
}
