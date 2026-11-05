use crate::prelude::*;
use event_log::{EventHash, EventPayload, LogEvent};
use id_base::{EventId, SessionId};
use protocol::{WireEvent, WireEventPayload};

/// Converts and validates a protocol event at the replica boundary.
///
/// This function is intentionally free-standing because replica owns both the
/// wire DTO and domain event sides of the conversion.
///
/// # Errors
///
/// Returns an error for invalid timestamps, hash lengths, or a hash that does
/// not match the event's canonical contents.
///
/// # Panics
///
/// This function does not panic for malformed wire fields, invalid timestamps,
/// invalid hash lengths, or hash-inconsistent event contents.
pub fn from_wire_event(event: &WireEvent) -> Result<LogEvent, Error> {
    let payload = match &event.payload {
        WireEventPayload::SessionStarted => EventPayload::SessionStarted,
        WireEventPayload::Message { content } => EventPayload::Message {
            content: content.clone(),
        },
        WireEventPayload::AssistantResponse {
            request_id,
            content,
        } => EventPayload::AssistantResponse(
            event_log::AssistantResponse::try_new((*request_id).into(), content.clone())
                .map_err(event_error)?,
        ),
        WireEventPayload::ExecutionResult {
            request_id,
            command_identity,
            outcome,
            stdout_artifact,
            stderr_artifact,
            stdout_truncated,
            stderr_truncated,
        } => EventPayload::ExecutionResult(
            event_log::ExecutionResult::try_new(
                (*request_id).into(),
                (*command_identity).into(),
                wire_outcome(*outcome),
                *stdout_artifact,
                *stderr_artifact,
                *stdout_truncated,
                *stderr_truncated,
            )
            .map_err(event_error)?,
        ),
        WireEventPayload::Checkpoint { label } => EventPayload::Checkpoint {
            label: label.clone(),
        },
        WireEventPayload::ToolApprovalDecision {
            approval_id,
            tool_call_id,
            tool_name,
            outcome,
        } => EventPayload::ToolApprovalDecision(
            event_log::ToolApprovalDecision::try_new(
                (*approval_id).into(),
                tool_call_id.clone(),
                tool_name.clone(),
                match outcome {
                    protocol::ToolApprovalOutcome::Approved => {
                        event_log::ToolApprovalOutcome::Approved
                    }
                    protocol::ToolApprovalOutcome::Denied => event_log::ToolApprovalOutcome::Denied,
                    protocol::ToolApprovalOutcome::TimedOut => {
                        event_log::ToolApprovalOutcome::TimedOut
                    }
                    protocol::ToolApprovalOutcome::Cancelled => {
                        event_log::ToolApprovalOutcome::Cancelled
                    }
                    protocol::ToolApprovalOutcome::Disconnected => {
                        event_log::ToolApprovalOutcome::Disconnected
                    }
                },
            )
            .map_err(event_error)?,
        ),
        WireEventPayload::ModelProfileSelected { profile } => EventPayload::ModelProfileSelected {
            profile: profile.clone(),
        },
        WireEventPayload::SessionCompleted => EventPayload::SessionCompleted,
        WireEventPayload::Unknown { event_type, data } => EventPayload::Unknown {
            event_type: event_type.clone(),
            data: data.clone(),
        },
    };
    let occurred_at = event
        .occurred_at
        .to_timestamp()
        .map_err(|error| replica_err!(InvalidEvent, "wire event timestamp is invalid", error,))?;
    let previous_hash = event
        .previous_hash
        .map(|bytes| EventHash::from_bytes(&bytes))
        .transpose()
        .map_err(event_error)?;
    let hash = EventHash::from_bytes(&event.hash).map_err(event_error)?;
    LogEvent::from_storage(
        SessionId::from(event.session_id),
        event.sequence,
        EventId::from(event.event_id),
        occurred_at,
        previous_hash,
        hash,
        payload,
    )
    .map_err(event_error)
}

/// Converts a validated domain event to its passive protocol DTO.
pub fn to_wire_event(event: &LogEvent) -> WireEvent {
    let payload = match event.payload() {
        EventPayload::SessionStarted => WireEventPayload::SessionStarted,
        EventPayload::Message { content } => WireEventPayload::Message {
            content: content.clone(),
        },
        EventPayload::AssistantResponse(response) => WireEventPayload::AssistantResponse {
            request_id: response.request_id().into(),
            content: response.content().to_owned(),
        },
        EventPayload::ExecutionResult(result) => WireEventPayload::ExecutionResult {
            request_id: result.request_id().into_uuid(),
            command_identity: result.command_identity().into_bytes(),
            outcome: domain_outcome(result.outcome()),
            stdout_artifact: result.stdout_artifact(),
            stderr_artifact: result.stderr_artifact(),
            stdout_truncated: result.stdout_truncated(),
            stderr_truncated: result.stderr_truncated(),
        },
        EventPayload::Checkpoint { label } => WireEventPayload::Checkpoint {
            label: label.clone(),
        },
        EventPayload::ToolApprovalDecision(decision) => WireEventPayload::ToolApprovalDecision {
            approval_id: decision.approval_id().into(),
            tool_call_id: decision.tool_call_id().to_owned(),
            tool_name: decision.tool_name().to_owned(),
            outcome: match decision.outcome() {
                event_log::ToolApprovalOutcome::Approved => protocol::ToolApprovalOutcome::Approved,
                event_log::ToolApprovalOutcome::Denied => protocol::ToolApprovalOutcome::Denied,
                event_log::ToolApprovalOutcome::TimedOut => protocol::ToolApprovalOutcome::TimedOut,
                event_log::ToolApprovalOutcome::Cancelled => {
                    protocol::ToolApprovalOutcome::Cancelled
                }
                event_log::ToolApprovalOutcome::Disconnected => {
                    protocol::ToolApprovalOutcome::Disconnected
                }
            },
        },
        EventPayload::ModelProfileSelected { profile } => WireEventPayload::ModelProfileSelected {
            profile: profile.clone(),
        },
        EventPayload::SessionCompleted => WireEventPayload::SessionCompleted,
        EventPayload::Unknown { event_type, data } => WireEventPayload::Unknown {
            event_type: event_type.clone(),
            data: data.clone(),
        },
    };
    WireEvent {
        session_id: event.session_id().into(),
        sequence: event.sequence(),
        event_id: event.event_id().into(),
        occurred_at: protocol::WireTimestamp::from_timestamp(event.occurred_at()),
        previous_hash: event.previous_hash().map(|hash| *hash.as_bytes()),
        hash: *event.hash().as_bytes(),
        payload,
    }
}

fn event_error(error: event_log::Error) -> Error {
    replica_err!(InvalidEvent, "replica event failed validation", error,)
}

fn wire_outcome(outcome: protocol::ExecutionOutcome) -> event_log::ExecutionOutcome {
    match outcome {
        protocol::ExecutionOutcome::Exited { code } => event_log::ExecutionOutcome::Exited { code },
        protocol::ExecutionOutcome::TimedOut => event_log::ExecutionOutcome::TimedOut,
        protocol::ExecutionOutcome::Cancelled => event_log::ExecutionOutcome::Cancelled,
    }
}

fn domain_outcome(outcome: event_log::ExecutionOutcome) -> protocol::ExecutionOutcome {
    match outcome {
        event_log::ExecutionOutcome::Exited { code } => protocol::ExecutionOutcome::Exited { code },
        event_log::ExecutionOutcome::TimedOut => protocol::ExecutionOutcome::TimedOut,
        event_log::ExecutionOutcome::Cancelled => protocol::ExecutionOutcome::Cancelled,
    }
}
