use crate::prelude::*;

use id_base::{CommandIdentity, Id, RequestId};
use integrity_base::sha2::{Digest as Sha2Digest, Sha256};

/// Terminal decision for a model-requested tool invocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolApprovalOutcome {
    Approved,
    Denied,
    TimedOut,
    Cancelled,
    Disconnected,
}

impl ToolApprovalOutcome {
    fn text(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::Disconnected => "disconnected",
        }
    }
}

/// Validated durable approval record. Tool arguments and output are excluded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolApprovalDecision {
    approval_id: RequestId,
    tool_call_id: String,
    tool_name: String,
    outcome: ToolApprovalOutcome,
    body: String,
}

impl ToolApprovalDecision {
    /// Constructs a decision without performing I/O or changing external state.
    ///
    /// # Errors
    /// Returns [`ErrorKind::InvalidPayload`] for nil correlation or empty,
    /// oversized, or control-bearing tool identifiers. No record is returned.
    ///
    /// # Panics
    /// Does not panic for arbitrary identifiers or UTF-8 text.
    pub fn try_new(
        approval_id: RequestId,
        tool_call_id: String,
        tool_name: String,
        outcome: ToolApprovalOutcome,
    ) -> Result<Self, Error> {
        if approval_id.into_uuid() == Id::nil()
            || !valid_identifier(&tool_call_id)
            || !valid_identifier(&tool_name)
        {
            return Err(event_log_err!(
                InvalidPayload,
                "tool approval correlation is invalid"
            ));
        }
        let body = format!(
            "{approval_id}\n{tool_call_id}\n{tool_name}\n{}",
            outcome.text()
        );
        Ok(Self {
            approval_id,
            tool_call_id,
            tool_name,
            outcome,
            body,
        })
    }

    /// Returns the approval request correlation.
    pub const fn approval_id(&self) -> RequestId {
        self.approval_id
    }
    /// Borrows the provider's tool call identifier.
    pub fn tool_call_id(&self) -> &str {
        &self.tool_call_id
    }
    /// Borrows the tool name.
    pub fn tool_name(&self) -> &str {
        &self.tool_name
    }
    /// Returns the terminal approval outcome.
    pub const fn outcome(&self) -> ToolApprovalOutcome {
        self.outcome
    }
    /// Returns a domain-separated identity for idempotent persistence.
    pub fn command_identity(&self) -> CommandIdentity {
        let mut hash = Sha256::new();
        hash.update(b"tau:tool-approval-decision:v1\0");
        hash.update(self.body.as_bytes());
        CommandIdentity::from_bytes(hash.finalize().into())
    }
    pub(crate) fn body(&self) -> &str {
        &self.body
    }

    pub(crate) fn from_storage(body: String) -> Result<Self, Error> {
        let mut fields = body.split('\n');
        let mut next = || {
            fields
                .next()
                .ok_or_else(|| event_log_err!(InvalidPayload, "tool approval body is invalid"))
        };
        let approval_id = next()?
            .parse::<Id>()
            .map(RequestId::from_uuid)
            .map_err(|error| {
                event_log_err!(InvalidPayload, "tool approval id is invalid", error)
            })?;
        let tool_call_id = next()?.to_owned();
        let tool_name = next()?.to_owned();
        let outcome = match next()? {
            "approved" => ToolApprovalOutcome::Approved,
            "denied" => ToolApprovalOutcome::Denied,
            "timed_out" => ToolApprovalOutcome::TimedOut,
            "cancelled" => ToolApprovalOutcome::Cancelled,
            "disconnected" => ToolApprovalOutcome::Disconnected,
            _ => {
                return Err(event_log_err!(
                    InvalidPayload,
                    "tool approval outcome is invalid"
                ));
            }
        };
        if fields.next().is_some() {
            return Err(event_log_err!(
                InvalidPayload,
                "tool approval body has extra fields"
            ));
        }
        let decision = Self::try_new(approval_id, tool_call_id, tool_name, outcome)?;
        if decision.body != body {
            return Err(event_log_err!(
                InvalidPayload,
                "tool approval body is not canonical"
            ));
        }
        Ok(decision)
    }
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}
