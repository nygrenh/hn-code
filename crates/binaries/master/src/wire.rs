#![allow(
    unused_imports,
    reason = "Error/ErrorKind come from a direct crate import; this module needs none of the other prelude items"
)]
use crate::prelude::*;
use std::{
    error::Error as StdError,
    time::{Duration, Instant},
};

use codec_json::JsonCodec;
use observe_base::tracing::warn;
use protocol::{Command, Frame, Message, WireError, WireErrorCode};

use crate::queue_wire::*;
use crate::{Error, ErrorKind};

pub(crate) fn encode_outbound_frame(codec: &JsonCodec, frame: &Frame) -> Result<Vec<u8>, Error> {
    let bytes = codec
        .encode_frame(frame)
        .map_err(|error| match error.kind() {
            codec_json::ErrorKind::FrameTooLarge | codec_json::ErrorKind::TextResourceTooLarge => {
                master_err!(
                    Resource,
                    "outbound protocol resource exceeds its limit",
                    error,
                )
            }
            _ => master_err!(Codec, "master could not encode an outbound frame", error,),
        })?;
    if bytes.len() > secure_channel::MAX_PLAINTEXT_SIZE {
        return Err(master_err!(
            Resource,
            "outbound protocol frame exceeds the secure-channel limit",
        ));
    }
    Ok(bytes)
}
pub(crate) fn operation_deadline(timeout: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(timeout).unwrap_or(now)
}
pub(crate) fn request_id_for_frame(frame: &Frame) -> Option<id_base::Id> {
    match &frame.message {
        Message::Command(command) => Some(match command {
            Command::ListToolApprovals { request_id, .. }
            | Command::RespondToolApproval { request_id, .. }
            | Command::InspectWorkspace { request_id, .. }
            | Command::CommitWorkspace { request_id, .. }
            | Command::ApplyWorkspace { request_id, .. }
            | Command::ReadWorkspaceArtifact { request_id, .. }
            | Command::CleanupWorkspace { request_id, .. }
            | Command::Pair { request_id, .. }
            | Command::CreateSession { request_id }
            | Command::ListSessions { request_id, .. }
            | Command::ListModelProfiles { request_id, .. }
            | Command::SelectModelProfile { request_id, .. }
            | Command::AddOpenRouterModelProfile { request_id, .. }
            | Command::AddModelProfile { request_id, .. }
            | Command::AppendMessage { request_id, .. }
            | Command::CreateCheckpoint { request_id, .. }
            | Command::CompleteSession { request_id, .. }
            | Command::Execute { request_id, .. }
            | Command::EnqueueMessage { request_id, .. }
            | Command::EnqueueExecute { request_id, .. }
            | Command::ListQueue { request_id, .. }
            | Command::GetQueueItem { request_id, .. }
            | Command::MoveQueueItem { request_id, .. }
            | Command::MoveQueueItemRelative { request_id, .. }
            | Command::ReplaceQueueItem { request_id, .. }
            | Command::CancelQueueItem { request_id, .. } => *request_id,
            Command::Resume(request) => request.request_id,
            Command::ResumeQueue(request) => request.request_id,
        }),
        Message::Resume(request) => Some(request.request_id),
        _ => None,
    }
}

pub(crate) enum IncomingFrame {
    Request(Box<Frame>),
    TextResourceLimit(WireError),
}

pub(crate) fn decode_incoming_frame(
    codec: &JsonCodec,
    plaintext: &[u8],
) -> Result<IncomingFrame, Error> {
    match codec.decode_frame(plaintext) {
        Ok(frame) => Ok(IncomingFrame::Request(Box::new(frame))),
        Err(error) => {
            let error = master_err!(Codec, "master received invalid JSON", error,);
            if is_text_resource_limit(&error) {
                Ok(IncomingFrame::TextResourceLimit(wire_error(&error)))
            } else {
                Err(error)
            }
        }
    }
}
pub(crate) fn wire_error(error: &Error) -> WireError {
    match error.kind() {
        ErrorKind::Protocol => protocol_wire_error(error),
        ErrorKind::Pairing => WireError::new(WireErrorCode::PairingRequired, "pairing is required"),
        ErrorKind::Model => WireError::new(WireErrorCode::Internal, "model request failed"),
        ErrorKind::Resource => WireError::new(
            WireErrorCode::ResourceLimit,
            "outbound protocol resource exceeds its limit",
        ),
        ErrorKind::Service => service_wire_error(error),
        ErrorKind::Transport
        | ErrorKind::SecureChannel
        | ErrorKind::KeyStore
        | ErrorKind::Unavailable
        | ErrorKind::Startup
        | ErrorKind::Lifecycle => WireError::new(WireErrorCode::Internal, "internal server error"),
        ErrorKind::Entropy => WireError::new(WireErrorCode::Internal, "internal server error"),
        ErrorKind::Codec => codec_wire_error(error),
    }
}

pub(crate) fn is_text_resource_limit(error: &Error) -> bool {
    let Some(source) = StdError::source(error) else {
        return false;
    };
    let Some(codec_error) = source.downcast_ref::<codec_json::Error>() else {
        return false;
    };
    codec_error.kind() == codec_json::ErrorKind::TextResourceTooLarge
}

pub(crate) fn codec_wire_error(error: &Error) -> WireError {
    let Some(source) = StdError::source(error) else {
        return WireError::new(WireErrorCode::Internal, "internal server error");
    };
    let Some(codec_error) = source.downcast_ref::<codec_json::Error>() else {
        return WireError::new(WireErrorCode::Internal, "internal server error");
    };
    match codec_error.kind() {
        codec_json::ErrorKind::TextResourceTooLarge => WireError::new(
            WireErrorCode::ResourceLimit,
            "text resource exceeds protocol limit",
        ),
        codec_json::ErrorKind::InvalidMaxFrameSize { .. }
        | codec_json::ErrorKind::FrameTooLarge
        | codec_json::ErrorKind::InvalidJson
        | codec_json::ErrorKind::InvalidFrame
        | codec_json::ErrorKind::UnsupportedVersion => {
            WireError::new(WireErrorCode::Internal, "internal server error")
        }
    }
}

pub(crate) fn protocol_wire_error(error: &Error) -> WireError {
    let Some(source) = StdError::source(error) else {
        return WireError::new(WireErrorCode::InvalidRequest, "request is invalid");
    };
    let Some(protocol_error) = source.downcast_ref::<protocol::Error>() else {
        return WireError::new(WireErrorCode::InvalidRequest, "request is invalid");
    };
    WireError::from_protocol_error(protocol_error)
}

/// Finds the source [`session_sqlite::Error`] behind a
/// [`master_services::Error`], whether it came from a plain
/// `SqliteSessionRepository`-backed [`MasterService`] or was erased one layer
/// deeper through [`QueueRepositoryError`] on the queue path.
pub(crate) fn repository_sqlite_error(
    service_error: &master_services::Error,
) -> Option<&session_sqlite::Error> {
    let source = StdError::source(service_error)?;
    if let Some(sqlite_error) = source.downcast_ref::<session_sqlite::Error>() {
        return Some(sqlite_error);
    }
    source
        .downcast_ref::<QueueRepositoryError>()
        .and_then(|queue_error| queue_error.0.downcast_ref::<session_sqlite::Error>())
}

pub(crate) fn service_wire_error(error: &Error) -> WireError {
    let Some(source) = StdError::source(error) else {
        return WireError::new(WireErrorCode::Internal, "request could not be completed");
    };
    let Some(service_error) = source.downcast_ref::<master_services::Error>() else {
        return WireError::new(WireErrorCode::Internal, "request could not be completed");
    };
    match service_error.kind() {
        master_services::ErrorKind::InvalidRequest => {
            WireError::new(WireErrorCode::NotFound, "session was not found")
        }
        master_services::ErrorKind::Resource => {
            WireError::new(WireErrorCode::ResourceLimit, "queue capacity exceeded")
        }
        master_services::ErrorKind::Repository => {
            match repository_sqlite_error(service_error).map(session_sqlite::Error::kind) {
                Some(session_sqlite::ErrorKind::Conflict) => {
                    WireError::new(WireErrorCode::Conflict, "session is already initialized")
                }
                Some(session_sqlite::ErrorKind::NotFound) => {
                    WireError::new(WireErrorCode::NotFound, "the requested item was not found")
                }
                _ => WireError::new(WireErrorCode::Internal, "request could not be completed"),
            }
        }
        master_services::ErrorKind::Entropy => {
            WireError::new(WireErrorCode::Internal, "request could not be completed")
        }
    }
}

pub(crate) fn supervised_handler_result(
    result: Result<Result<(), Error>, ::tokio::task::JoinError>,
) -> Result<(), Error> {
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) if is_expected_peer_fault(&error) => {
            warn!(
                kind = ?error.kind(),
                error = %error.message(),
                "master closed a connection after a peer fault"
            );
            Ok(())
        }
        Ok(Err(error)) => Err(error),
        Err(error) => Err(master_err!(
            Lifecycle,
            "master connection handler task failed",
            error,
        )),
    }
}

pub(crate) fn is_expected_peer_fault(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Transport | ErrorKind::Codec | ErrorKind::Protocol | ErrorKind::SecureChannel
    )
}
