//! Versioned wire DTOs shared by Tau protocol codecs.
//!
//! The current wire contract is JSON-defined at protocol version 9. The
//! explicit JSON codec is the authoritative boundary for size and semantic
//! validation. Direct Serde use is supported as an adapter and reports the
//! format's own diagnostics; callers should use the codec for untrusted
//! frames. The codec rejects any individual UTF-8 text resource larger than
//! [`MAX_TEXT_RESOURCE_BYTES`] before materializing a protocol frame. Postcard
//! support is intentionally not part of this contract yet.

#![forbid(unsafe_code)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use id_base::{CommandIdentity, Id};
use integrity_base::sha2::{Digest as Sha2Digest, Sha256};
use json_base::serde_json;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time_base::Timestamp;

pub use workflow::*;

pub const PROTOCOL_VERSION: u16 = 9;

/// Maximum UTF-8 byte length for an administrator-defined model profile alias.
pub const MAX_MODEL_PROFILE_ALIAS_BYTES: usize = 128;
/// Maximum UTF-8 byte length for an API key supplied while configuring a profile.
pub const MAX_MODEL_PROFILE_API_KEY_BYTES: usize = 512;
/// Maximum UTF-8 byte length of a custom OpenAI-compatible API base URL.
pub const MAX_MODEL_PROFILE_BASE_URL_BYTES: usize = 2048;

pub const MAX_EXECUTE_ARGUMENTS: usize = 128;
pub const MAX_EXECUTE_ENVIRONMENT: usize = 64;
pub const MAX_EXECUTE_ITEM_BYTES: usize = 4096;
pub const MAX_EXECUTE_OUTPUT_BYTES: usize = 1024 * 1024;
pub const MAX_EXECUTE_TIMEOUT_MS: u64 = 5 * 60 * 1000;

/// Size of a Noise static public key carried by a pairing response.
pub const NOISE_STATIC_KEY_BYTES: usize = 32;

/// Required encoded length of the first-pairing secret.
pub const PAIRING_CODE_LENGTH: usize = 64;

/// Length of a Noise static public key in the pairing credential DTO.
pub const NOISE_STATIC_KEY_LENGTH: usize = NOISE_STATIC_KEY_BYTES;

/// Maximum UTF-8 byte length of one text resource in a JSON protocol frame.
///
/// This is enforced by the untrusted JSON codec for string values and object
/// keys. It is deliberately a wire-resource limit: domain event payloads keep
/// their domain-owned representation and may apply a different persistence
/// policy. Direct trusted Serde adapters do not enforce this limit.
pub const MAX_TEXT_RESOURCE_BYTES: usize = 256 * 1024;

/// Maximum UTF-8 byte length of model content in a [`ChatResponse`].
pub const MAX_CHAT_RESPONSE_CONTENT_BYTES: usize = MAX_TEXT_RESOURCE_BYTES;

/// Maximum UTF-8 byte length of one delta in a [`ChatResponseChunk`].
///
/// Smaller than [`MAX_CHAT_RESPONSE_CONTENT_BYTES`] because a chunk carries
/// one incremental fragment of a streamed response, not the full content.
pub const MAX_CHAT_CHUNK_DELTA_BYTES: usize = 16 * 1024;

/// Stable machine-readable categories for errors sent over the wire.
///
/// These values are protocol vocabulary, not a serialization of any Tau
/// crate's internal `ErrorKind`. Adding a variant is a protocol change and
/// must preserve the existing snake-case spellings.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case")]
pub enum WireErrorCode {
    InvalidRequest,
    Unauthorized,
    PairingRequired,
    NotFound,
    Conflict,
    InvalidEvent,
    InvalidFrame,
    UnsupportedVersion,
    ResourceLimit,
    Internal,
}

/// Safe, stable error data carried by [`Message::Error`].
///
/// The message is intended for a remote human and must not contain secrets,
/// internal error-kind names, or source diagnostics. Callers translate their
/// local errors to this DTO before constructing a protocol response.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct WireError {
    pub code: WireErrorCode,
    pub message: String,
}

impl WireError {
    /// Creates a protocol error response from a validated protocol error.
    ///
    /// The returned message is stable wire vocabulary; internal diagnostics
    /// and error sources are deliberately not exposed to the peer.
    pub fn new(code: WireErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Maps protocol validation failures to their stable wire categories.
    pub fn from_protocol_error(error: &Error) -> Self {
        match error.kind() {
            ErrorKind::InvalidTimestamp => {
                Self::new(WireErrorCode::InvalidEvent, "event timestamp is invalid")
            }
            ErrorKind::InvalidChatResponse => {
                Self::new(WireErrorCode::InvalidRequest, "chat response is invalid")
            }
            ErrorKind::InvalidCorrelation => Self::new(
                WireErrorCode::InvalidRequest,
                "request correlation is invalid",
            ),
            ErrorKind::InvalidPairingCode | ErrorKind::InvalidPairingCredential => {
                Self::new(WireErrorCode::InvalidRequest, "pairing data is invalid")
            }
            ErrorKind::UnsupportedVersion { .. } => Self::new(
                WireErrorCode::UnsupportedVersion,
                "protocol version is unsupported",
            ),
        }
    }
}

error_base::define_error!(
    Error,
    ErrorKind,
    protocol_err {
        InvalidTimestamp,
        InvalidChatResponse,
        InvalidCorrelation,
        InvalidPairingCode,
        InvalidPairingCredential,
        UnsupportedVersion { version: u16 },
    }
);

/// A transient API key for a model-provider configuration command.
///
/// Its [`Debug`] implementation deliberately redacts the key. It is only
/// transported in the authenticated encrypted command and never returned in a
/// response or represented by an event.
#[derive(Clone, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", transparent)]
pub struct ModelProfileApiKey(String);

impl ModelProfileApiKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ModelProfileApiKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ModelProfileApiKey([REDACTED])")
    }
}

impl TryFrom<String> for ModelProfileApiKey {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if valid_model_profile_api_key(&value) {
            Ok(Self(value))
        } else {
            Err(protocol_err!(
                InvalidCorrelation,
                "model profile API key is invalid"
            ))
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct WireTimestamp {
    pub seconds: i64,
    pub nanoseconds: u32,
}

/// Safe provider classification exposed for configured model profiles.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case")]
pub enum ModelProviderKind {
    OpenAiCompatible,
    OpenRouter,
}

/// Provider-specific, safe configuration supplied when adding a model profile.
///
/// Credentials are intentionally carried separately in [`ModelProfileApiKey`].
/// The OpenRouter route has a canonical endpoint and therefore accepts only a
/// model identifier; custom compatible endpoints must explicitly provide an
/// HTTPS API base URL, never a full chat-completions URL.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModelProfileConfiguration {
    OpenRouter { model: String },
    OpenAiCompatible { model: String, base_url: String },
}

impl ModelProfileConfiguration {
    pub fn provider_kind(&self) -> ModelProviderKind {
        match self {
            Self::OpenRouter { .. } => ModelProviderKind::OpenRouter,
            Self::OpenAiCompatible { .. } => ModelProviderKind::OpenAiCompatible,
        }
    }

    pub fn model(&self) -> &str {
        match self {
            Self::OpenRouter { model } | Self::OpenAiCompatible { model, .. } => model,
        }
    }
}

/// Safe metadata for a configured profile. Credentials and endpoints are never
/// represented on the wire.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct ModelProfile {
    pub alias: String,
    pub provider: ModelProviderKind,
    pub model: String,
    pub active: bool,
}

impl WireTimestamp {
    /// Converts a domain timestamp to its wire representation.
    ///
    /// This conversion is infallible, does not allocate or block, and does
    /// not modify the supplied timestamp.
    pub fn from_timestamp(timestamp: Timestamp) -> Self {
        Self {
            seconds: timestamp.unix_timestamp(),
            nanoseconds: timestamp.nanosecond(),
        }
    }

    /// Validates and converts this wire timestamp to a domain timestamp.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidTimestamp`] when the seconds or nanoseconds
    /// fields cannot represent a valid domain timestamp. The wire value is
    /// passed by value and remains unchanged for the caller; no partial state
    /// is committed.
    ///
    /// # Panics
    ///
    /// This conversion does not panic for arbitrary wire fields.
    pub fn to_timestamp(self) -> Result<Timestamp, Error> {
        Timestamp::from_unix_timestamp(self.seconds)
            .and_then(|timestamp| timestamp.replace_nanosecond(self.nanoseconds))
            .map_err(|error| protocol_err!(InvalidTimestamp, "wire timestamp is invalid", error,))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct WireEvent {
    pub session_id: Id,
    pub sequence: u64,
    pub event_id: Id,
    pub occurred_at: WireTimestamp,
    pub previous_hash: Option<[u8; 32]>,
    pub hash: [u8; 32],
    pub payload: WireEventPayload,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WireEventPayload {
    ToolApprovalDecision {
        approval_id: Id,
        tool_call_id: String,
        tool_name: String,
        outcome: ToolApprovalOutcome,
    },
    SessionStarted,
    Message {
        content: String,
    },
    AssistantResponse {
        request_id: Id,
        content: String,
    },
    ExecutionResult {
        request_id: Id,
        command_identity: [u8; 32],
        outcome: ExecutionOutcome,
        stdout_artifact: Option<[u8; 32]>,
        stderr_artifact: Option<[u8; 32]>,
        stdout_truncated: bool,
        stderr_truncated: bool,
    },
    Checkpoint {
        label: String,
    },
    ModelProfileSelected {
        profile: String,
    },
    SessionCompleted,
    Unknown {
        event_type: String,
        /// The exact JSON bytes of the unknown event's `data` value.
        data: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", tag = "type", content = "data")]
enum KnownWireEventPayload {
    ToolApprovalDecision {
        approval_id: Id,
        tool_call_id: String,
        tool_name: String,
        outcome: ToolApprovalOutcome,
    },
    SessionStarted,
    Message {
        content: String,
    },
    AssistantResponse {
        request_id: Id,
        content: String,
    },
    ExecutionResult {
        request_id: Id,
        command_identity: [u8; 32],
        outcome: ExecutionOutcome,
        stdout_artifact: Option<[u8; 32]>,
        stderr_artifact: Option<[u8; 32]>,
        stdout_truncated: bool,
        stderr_truncated: bool,
    },
    Checkpoint {
        label: String,
    },
    ModelProfileSelected {
        profile: String,
    },
    SessionCompleted,
}

impl Serialize for WireEventPayload {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::ToolApprovalDecision {
                approval_id,
                tool_call_id,
                tool_name,
                outcome,
            } => KnownWireEventPayload::ToolApprovalDecision {
                approval_id: *approval_id,
                tool_call_id: tool_call_id.clone(),
                tool_name: tool_name.clone(),
                outcome: *outcome,
            }
            .serialize(serializer),
            Self::SessionStarted => KnownWireEventPayload::SessionStarted.serialize(serializer),
            Self::Message { content } => KnownWireEventPayload::Message {
                content: content.clone(),
            }
            .serialize(serializer),
            Self::AssistantResponse {
                request_id,
                content,
            } => KnownWireEventPayload::AssistantResponse {
                request_id: *request_id,
                content: content.clone(),
            }
            .serialize(serializer),
            Self::ExecutionResult {
                request_id,
                command_identity,
                outcome,
                stdout_artifact,
                stderr_artifact,
                stdout_truncated,
                stderr_truncated,
            } => KnownWireEventPayload::ExecutionResult {
                request_id: *request_id,
                command_identity: *command_identity,
                outcome: *outcome,
                stdout_artifact: *stdout_artifact,
                stderr_artifact: *stderr_artifact,
                stdout_truncated: *stdout_truncated,
                stderr_truncated: *stderr_truncated,
            }
            .serialize(serializer),
            Self::Checkpoint { label } => KnownWireEventPayload::Checkpoint {
                label: label.clone(),
            }
            .serialize(serializer),
            Self::ModelProfileSelected { profile } => KnownWireEventPayload::ModelProfileSelected {
                profile: profile.clone(),
            }
            .serialize(serializer),
            Self::SessionCompleted => KnownWireEventPayload::SessionCompleted.serialize(serializer),
            Self::Unknown { event_type, data } => {
                use serde::ser::SerializeStruct;

                let raw_data = serde_json::value::RawValue::from_string(data.clone())
                    .map_err(serde::ser::Error::custom)?;
                let mut payload = serializer.serialize_struct("WireEventPayload", 2)?;
                payload.serialize_field("type", event_type)?;
                payload.serialize_field("data", &raw_data)?;
                payload.end()
            }
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(crate = "serde")]
struct RawWireEventPayload {
    #[serde(rename = "type")]
    event_type: String,
    data: Option<Box<serde_json::value::RawValue>>,
}

impl<'de> Deserialize<'de> for WireEventPayload {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let payload = RawWireEventPayload::deserialize(deserializer)?;
        let event_type = payload.event_type;

        match event_type.as_str() {
            "ToolApprovalDecision"
            | "SessionStarted"
            | "Message"
            | "AssistantResponse"
            | "ExecutionResult"
            | "Checkpoint"
            | "ModelProfileSelected"
            | "SessionCompleted" => {
                let data = payload.data;
                match event_type.as_str() {
                    "ToolApprovalDecision" => {
                        let data = data.ok_or_else(|| {
                            serde::de::Error::custom("approval decision has no data")
                        })?;
                        let payload: workflow::ApprovalEventData =
                            serde_json::from_str(data.get()).map_err(serde::de::Error::custom)?;
                        workflow::validate_approval_event(&payload)
                            .map_err(serde::de::Error::custom)?;
                        Ok(Self::ToolApprovalDecision {
                            approval_id: payload.approval_id,
                            tool_call_id: payload.tool_call_id,
                            tool_name: payload.tool_name,
                            outcome: payload.outcome,
                        })
                    }
                    "SessionStarted" => {
                        reject_unit_payload(data, "SessionStarted", serde::de::Error::custom)?;
                        Ok(Self::SessionStarted)
                    }
                    "Message" => Ok(Self::Message {
                        content: decode_payload_string(
                            data.map(|data| data.get().to_owned()),
                            "Message",
                            serde::de::Error::custom,
                        )?,
                    }),
                    "AssistantResponse" => {
                        let data = data.ok_or_else(|| {
                            serde::de::Error::custom("AssistantResponse event payload has no data")
                        })?;
                        let payload = serde_json::from_str::<AssistantResponsePayload>(data.get())
                            .map_err(serde::de::Error::custom)?;
                        Ok(Self::AssistantResponse {
                            request_id: payload.request_id,
                            content: payload.content,
                        })
                    }
                    "ExecutionResult" => {
                        let data = data.ok_or_else(|| {
                            serde::de::Error::custom("ExecutionResult event payload has no data")
                        })?;
                        let payload = serde_json::from_str::<ExecutionResultPayload>(data.get())
                            .map_err(serde::de::Error::custom)?;
                        Ok(Self::ExecutionResult {
                            request_id: payload.request_id,
                            command_identity: payload.command_identity,
                            outcome: payload.outcome,
                            stdout_artifact: payload.stdout_artifact,
                            stderr_artifact: payload.stderr_artifact,
                            stdout_truncated: payload.stdout_truncated,
                            stderr_truncated: payload.stderr_truncated,
                        })
                    }
                    "Checkpoint" => Ok(Self::Checkpoint {
                        label: decode_payload_string(
                            data.map(|data| data.get().to_owned()),
                            "Checkpoint",
                            serde::de::Error::custom,
                        )?,
                    }),
                    "ModelProfileSelected" => Ok(Self::ModelProfileSelected {
                        profile: decode_payload_string(
                            data.map(|data| data.get().to_owned()),
                            "ModelProfileSelected",
                            serde::de::Error::custom,
                        )?,
                    }),
                    "SessionCompleted" => {
                        reject_unit_payload(data, "SessionCompleted", serde::de::Error::custom)?;
                        Ok(Self::SessionCompleted)
                    }
                    _ => Err(serde::de::Error::custom("unknown known event payload type")),
                }
            }
            _ => Ok(Self::Unknown {
                event_type,
                data: payload
                    .data
                    .map_or_else(|| "null".to_owned(), |data| data.get().to_owned()),
            }),
        }
    }
}

fn reject_unit_payload<E>(
    data: Option<Box<serde_json::value::RawValue>>,
    event_type: &str,
    error: impl Fn(String) -> E,
) -> Result<(), E> {
    if data.is_some() {
        Err(error(format!(
            "{event_type} event payload must not contain data"
        )))
    } else {
        Ok(())
    }
}

fn decode_payload_string<E>(
    data: Option<String>,
    event_type: &str,
    error: impl Fn(String) -> E,
) -> Result<String, E> {
    let data = data.ok_or_else(|| error(format!("{event_type} event payload has no data")))?;
    match event_type {
        "Message" => serde_json::from_str::<MessagePayload>(&data)
            .map(|payload| payload.content)
            .map_err(|decode_error| error(decode_error.to_string())),
        "Checkpoint" => serde_json::from_str::<CheckpointPayload>(&data)
            .map(|payload| payload.label)
            .map_err(|decode_error| error(decode_error.to_string())),
        "ModelProfileSelected" => serde_json::from_str::<ModelProfileSelectedPayload>(&data)
            .map(|payload| payload.profile)
            .map_err(|decode_error| error(decode_error.to_string())),
        _ => Err(error(format!(
            "unsupported string event payload: {event_type}"
        ))),
    }
}

#[derive(serde::Deserialize)]
#[serde(crate = "serde")]
struct MessagePayload {
    content: String,
}

#[derive(serde::Deserialize)]
#[serde(crate = "serde")]
struct CheckpointPayload {
    label: String,
}

#[derive(serde::Deserialize)]
#[serde(crate = "serde")]
struct ModelProfileSelectedPayload {
    profile: String,
}

#[derive(serde::Deserialize)]
#[serde(crate = "serde")]
struct AssistantResponsePayload {
    request_id: Id,
    content: String,
}

#[derive(serde::Deserialize)]
#[serde(crate = "serde")]
struct ExecutionResultPayload {
    request_id: Id,
    command_identity: [u8; 32],
    outcome: ExecutionOutcome,
    stdout_artifact: Option<[u8; 32]>,
    stderr_artifact: Option<[u8; 32]>,
    stdout_truncated: bool,
    stderr_truncated: bool,
}

/// The kind of work a queue item performs, mirrored from
/// [`session::QueueItemKind`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case")]
pub enum WireQueueItemKind {
    Message,
    Execute,
    CreateCheckpoint,
    CompleteSession,
    SelectModelProfile,
}

/// The lifecycle state of a queue item, mirrored from
/// [`session::QueueItemState`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case")]
pub enum WireQueueItemState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

impl From<session::QueueItemKind> for WireQueueItemKind {
    fn from(kind: session::QueueItemKind) -> Self {
        match kind {
            session::QueueItemKind::Message => Self::Message,
            session::QueueItemKind::Execute => Self::Execute,
            session::QueueItemKind::CreateCheckpoint => Self::CreateCheckpoint,
            session::QueueItemKind::CompleteSession => Self::CompleteSession,
            session::QueueItemKind::SelectModelProfile => Self::SelectModelProfile,
        }
    }
}

/// A relative destination for a queued item.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case")]
pub enum WireQueueMoveAnchor {
    Head,
    Tail,
    Before { item_id: Id },
    After { item_id: Id },
}

/// The payload of one queue item at the protocol boundary: message text or a
/// validated execution request. Mirrors [`session::QueueItemPayload`]; never
/// carries an API key or other secret.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case", deny_unknown_fields)]
pub enum WireQueueItemPayload {
    Message {
        content: String,
    },
    Execute {
        workspace: String,
        revision: String,
        program: String,
        arguments: Vec<String>,
        directory: Option<String>,
        environment: BTreeMap<String, String>,
        timeout_ms: u64,
        output_limit: usize,
    },
    CreateCheckpoint {
        label: String,
    },
    CompleteSession,
    SelectModelProfile {
        profile: String,
    },
}

impl WireQueueItemPayload {
    const fn kind(&self) -> WireQueueItemKind {
        match self {
            Self::Message { .. } => WireQueueItemKind::Message,
            Self::Execute { .. } => WireQueueItemKind::Execute,
            Self::CreateCheckpoint { .. } => WireQueueItemKind::CreateCheckpoint,
            Self::CompleteSession => WireQueueItemKind::CompleteSession,
            Self::SelectModelProfile { .. } => WireQueueItemKind::SelectModelProfile,
        }
    }
}

impl TryFrom<WireQueueItemPayload> for session::QueueItemPayload {
    type Error = Error;

    fn try_from(payload: WireQueueItemPayload) -> Result<Self, Self::Error> {
        match payload {
            WireQueueItemPayload::Message { content } => {
                session::QueueItemPayload::message(content).map_err(|error| {
                    protocol_err!(InvalidCorrelation, "queue payload is invalid", error)
                })
            }
            WireQueueItemPayload::Execute {
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            } => session::QueueExecutePayload::try_new(
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            )
            .map(session::QueueItemPayload::Execute)
            .map_err(|error| protocol_err!(InvalidCorrelation, "queue payload is invalid", error)),
            WireQueueItemPayload::CreateCheckpoint { label } => {
                session::QueueItemPayload::create_checkpoint(label).map_err(|error| {
                    protocol_err!(InvalidCorrelation, "queue payload is invalid", error)
                })
            }
            WireQueueItemPayload::CompleteSession => {
                Ok(session::QueueItemPayload::complete_session())
            }
            WireQueueItemPayload::SelectModelProfile { profile } => {
                session::QueueItemPayload::select_model_profile(profile).map_err(|error| {
                    protocol_err!(InvalidCorrelation, "queue payload is invalid", error)
                })
            }
        }
    }
}

impl From<session::QueueItemPayload> for WireQueueItemPayload {
    fn from(payload: session::QueueItemPayload) -> Self {
        match payload {
            session::QueueItemPayload::Message { content } => Self::Message { content },
            session::QueueItemPayload::Execute(execute) => Self::Execute {
                workspace: execute.workspace().to_owned(),
                revision: execute.revision().to_owned(),
                program: execute.program().to_owned(),
                arguments: execute.arguments().to_vec(),
                directory: execute.directory().map(ToOwned::to_owned),
                environment: execute.environment().clone(),
                timeout_ms: execute.timeout_ms(),
                output_limit: execute.output_limit(),
            },
            session::QueueItemPayload::CreateCheckpoint { label } => {
                Self::CreateCheckpoint { label }
            }
            session::QueueItemPayload::CompleteSession => Self::CompleteSession,
            session::QueueItemPayload::SelectModelProfile { profile } => {
                Self::SelectModelProfile { profile }
            }
        }
    }
}

/// A cheap-to-materialize projection of one queue item, for bounded listings
/// and change notifications. Mirrors [`session::QueueItemSummary`].
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct WireQueueItemSummary {
    pub item_id: Id,
    pub session_id: Id,
    pub request_id: Id,
    pub kind: WireQueueItemKind,
    pub state: WireQueueItemState,
    pub position: u64,
    pub item_revision: u64,
    pub queue_revision: u64,
    pub created_at: WireTimestamp,
    pub updated_at: WireTimestamp,
    pub terminal_event_sequence: Option<u64>,
}

/// One committed queue change, as delivered by [`Message::QueueChanged`] or
/// paged by [`QueueSyncResponse`].
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct WireQueueChange {
    pub sequence: u64,
    pub item: WireQueueItemSummary,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub enum Command {
    ListToolApprovals {
        request_id: Id,
        session_id: Id,
    },
    RespondToolApproval {
        request_id: Id,
        session_id: Id,
        approval_id: Id,
        tool_call_id: String,
        decision: ToolApprovalResponse,
    },
    InspectWorkspace {
        request_id: Id,
        session_id: Id,
    },
    CommitWorkspace {
        request_id: Id,
        session_id: Id,
        message: String,
    },
    ApplyWorkspace {
        request_id: Id,
        session_id: Id,
    },
    ReadWorkspaceArtifact {
        request_id: Id,
        session_id: Id,
        path: String,
    },
    CleanupWorkspace {
        request_id: Id,
        session_id: Id,
    },
    Pair {
        request_id: Id,
        code: String,
    },
    CreateSession {
        request_id: Id,
    },
    ListSessions {
        request_id: Id,
        /// The identifier of the last session already seen by the caller, or
        /// [`Id::nil`] to start from the oldest session.
        after: Id,
        page_sessions: u32,
    },
    ListModelProfiles {
        request_id: Id,
        session_id: Id,
    },
    SelectModelProfile {
        request_id: Id,
        session_id: Id,
        profile: String,
    },
    AddOpenRouterModelProfile {
        request_id: Id,
        session_id: Id,
        profile: String,
        model: String,
        api_key: ModelProfileApiKey,
    },
    /// Adds a provider-tagged model profile.
    ///
    /// [`Command::AddOpenRouterModelProfile`] remains available so older Tau
    /// clients can continue their OpenRouter-only setup flow.
    AddModelProfile {
        request_id: Id,
        session_id: Id,
        profile: String,
        configuration: ModelProfileConfiguration,
        api_key: ModelProfileApiKey,
    },
    AppendMessage {
        request_id: Id,
        session_id: Id,
        content: String,
    },
    CreateCheckpoint {
        request_id: Id,
        session_id: Id,
        label: String,
    },
    CompleteSession {
        request_id: Id,
        session_id: Id,
    },
    Execute {
        request_id: Id,
        session_id: Id,
        workspace: String,
        revision: String,
        program: String,
        arguments: Vec<String>,
        directory: Option<String>,
        environment: BTreeMap<String, String>,
        timeout_ms: u64,
        output_limit: usize,
    },
    /// Idempotently enqueues a message for eventual assistant response
    /// generation.
    EnqueueMessage {
        request_id: Id,
        session_id: Id,
        content: String,
    },
    /// Idempotently enqueues a validated direct execution command.
    EnqueueExecute {
        request_id: Id,
        session_id: Id,
        workspace: String,
        revision: String,
        program: String,
        arguments: Vec<String>,
        directory: Option<String>,
        environment: BTreeMap<String, String>,
        timeout_ms: u64,
        output_limit: usize,
    },
    ListQueue {
        request_id: Id,
        /// The identifier of the last queue item already seen by the caller,
        /// or `None` to start from the queue head.
        after: Option<Id>,
        page_items: u32,
    },
    /// Loads the bounded payload-bearing detail for one queue item.
    GetQueueItem {
        request_id: Id,
        item_id: Id,
    },
    /// Repositions a queued item. Only a currently queued item can move.
    MoveQueueItem {
        request_id: Id,
        item_id: Id,
        expected_queue_revision: u64,
        expected_item_revision: u64,
        position: u64,
    },
    /// Repositions a queued item relative to the current queue order.
    MoveQueueItemRelative {
        request_id: Id,
        item_id: Id,
        expected_queue_revision: u64,
        expected_item_revision: u64,
        anchor: WireQueueMoveAnchor,
    },
    /// Replaces a queued item's payload. Only a currently queued item can be
    /// replaced; the replacement's kind may differ from the original.
    ReplaceQueueItem {
        request_id: Id,
        item_id: Id,
        expected_queue_revision: u64,
        expected_item_revision: u64,
        payload: WireQueueItemPayload,
    },
    /// Cancels a queued item. Only a currently queued item can be cancelled.
    CancelQueueItem {
        request_id: Id,
        item_id: Id,
        expected_queue_revision: u64,
        expected_item_revision: u64,
    },
    Resume(ResumeRequest),
    ResumeQueue(ResumeQueueRequest),
}

impl Command {
    pub fn identity(&self) -> CommandIdentity {
        let mut bytes = Vec::with_capacity(64);
        bytes.extend_from_slice(b"tau:command-identity:v1");
        match self {
            Self::ListToolApprovals { session_id, .. }
            | Self::InspectWorkspace { session_id, .. }
            | Self::ApplyWorkspace { session_id, .. }
            | Self::CleanupWorkspace { session_id, .. } => {
                let tag = match self {
                    Self::ListToolApprovals { .. } => "list-tool-approvals",
                    Self::InspectWorkspace { .. } => "inspect-workspace",
                    Self::ApplyWorkspace { .. } => "apply-workspace",
                    _ => "cleanup-workspace",
                };
                put_identity_tag(&mut bytes, tag.as_bytes());
                put_identity_id(&mut bytes, *session_id);
            }
            Self::RespondToolApproval {
                session_id,
                approval_id,
                tool_call_id,
                decision,
                ..
            } => {
                put_identity_tag(&mut bytes, b"respond-tool-approval");
                put_identity_id(&mut bytes, *session_id);
                put_identity_id(&mut bytes, *approval_id);
                put_identity_string(&mut bytes, tool_call_id);
                bytes.push(match decision {
                    ToolApprovalResponse::Approve => 1,
                    ToolApprovalResponse::Deny => 0,
                });
            }
            Self::CommitWorkspace {
                session_id,
                message,
                ..
            } => {
                put_identity_tag(&mut bytes, b"commit-workspace");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, message);
            }
            Self::ReadWorkspaceArtifact {
                session_id, path, ..
            } => {
                put_identity_tag(&mut bytes, b"read-workspace-artifact");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, path);
            }
            Self::Pair { code, .. } => {
                put_identity_tag(&mut bytes, b"pair");
                put_identity_string(&mut bytes, code);
            }
            Self::CreateSession { .. } => {
                put_identity_tag(&mut bytes, b"create-session");
            }
            Self::ListSessions {
                after,
                page_sessions,
                ..
            } => {
                put_identity_tag(&mut bytes, b"list-sessions");
                put_identity_id(&mut bytes, *after);
                bytes.extend_from_slice(&page_sessions.to_le_bytes());
            }
            Self::ListModelProfiles { session_id, .. } => {
                put_identity_tag(&mut bytes, b"list-model-profiles");
                put_identity_id(&mut bytes, *session_id);
            }
            Self::SelectModelProfile {
                session_id,
                profile,
                ..
            } => {
                put_identity_tag(&mut bytes, b"select-model-profile");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, profile);
            }
            Self::AddOpenRouterModelProfile {
                session_id,
                profile,
                model,
                ..
            } => {
                put_identity_tag(&mut bytes, b"add-openrouter-model-profile");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, profile);
                put_identity_string(&mut bytes, model);
            }
            Self::AddModelProfile {
                session_id,
                profile,
                configuration,
                ..
            } => {
                put_identity_tag(&mut bytes, b"add-model-profile");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, profile);
                match configuration {
                    ModelProfileConfiguration::OpenRouter { model } => {
                        put_identity_tag(&mut bytes, b"openrouter");
                        put_identity_string(&mut bytes, model);
                    }
                    ModelProfileConfiguration::OpenAiCompatible { model, base_url } => {
                        put_identity_tag(&mut bytes, b"openai-compatible");
                        put_identity_string(&mut bytes, model);
                        put_identity_string(&mut bytes, base_url);
                    }
                }
            }
            Self::AppendMessage {
                session_id,
                content,
                ..
            } => {
                put_identity_tag(&mut bytes, b"append-message");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, content);
            }
            Self::CreateCheckpoint {
                session_id, label, ..
            } => {
                put_identity_tag(&mut bytes, b"create-checkpoint");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, label);
            }
            Self::CompleteSession { session_id, .. } => {
                put_identity_tag(&mut bytes, b"complete-session");
                put_identity_id(&mut bytes, *session_id);
            }
            Self::Execute {
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
                ..
            } => {
                put_identity_tag(&mut bytes, b"execute");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, workspace);
                put_identity_string(&mut bytes, revision);
                put_identity_string(&mut bytes, program);
                bytes.extend_from_slice(&(arguments.len() as u64).to_le_bytes());
                for argument in arguments {
                    put_identity_string(&mut bytes, argument);
                }
                match directory {
                    Some(directory) => {
                        bytes.push(1);
                        put_identity_string(&mut bytes, directory);
                    }
                    None => bytes.push(0),
                }
                bytes.extend_from_slice(&(environment.len() as u64).to_le_bytes());
                for (key, value) in environment {
                    put_identity_string(&mut bytes, key);
                    put_identity_string(&mut bytes, value);
                }
                bytes.extend_from_slice(&timeout_ms.to_le_bytes());
                bytes.extend_from_slice(&(*output_limit as u64).to_le_bytes());
            }
            Self::EnqueueMessage {
                session_id,
                content,
                ..
            } => {
                put_identity_tag(&mut bytes, b"enqueue-message");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, content);
            }
            Self::EnqueueExecute {
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
                ..
            } => {
                put_identity_tag(&mut bytes, b"enqueue-execute");
                put_identity_id(&mut bytes, *session_id);
                put_identity_string(&mut bytes, workspace);
                put_identity_string(&mut bytes, revision);
                put_identity_string(&mut bytes, program);
                bytes.extend_from_slice(&(arguments.len() as u64).to_le_bytes());
                for argument in arguments {
                    put_identity_string(&mut bytes, argument);
                }
                match directory {
                    Some(directory) => {
                        bytes.push(1);
                        put_identity_string(&mut bytes, directory);
                    }
                    None => bytes.push(0),
                }
                bytes.extend_from_slice(&(environment.len() as u64).to_le_bytes());
                for (key, value) in environment {
                    put_identity_string(&mut bytes, key);
                    put_identity_string(&mut bytes, value);
                }
                bytes.extend_from_slice(&timeout_ms.to_le_bytes());
                bytes.extend_from_slice(&(*output_limit as u64).to_le_bytes());
            }
            Self::ListQueue {
                after, page_items, ..
            } => {
                put_identity_tag(&mut bytes, b"list-queue");
                match after {
                    Some(after) => {
                        bytes.push(1);
                        put_identity_id(&mut bytes, *after);
                    }
                    None => bytes.push(0),
                }
                bytes.extend_from_slice(&page_items.to_le_bytes());
            }
            Self::GetQueueItem { item_id, .. } => {
                put_identity_tag(&mut bytes, b"get-queue-item");
                put_identity_id(&mut bytes, *item_id);
            }
            Self::MoveQueueItem {
                item_id,
                expected_queue_revision,
                expected_item_revision,
                position,
                ..
            } => {
                put_identity_tag(&mut bytes, b"move-queue-item");
                put_identity_id(&mut bytes, *item_id);
                bytes.extend_from_slice(&expected_queue_revision.to_le_bytes());
                bytes.extend_from_slice(&expected_item_revision.to_le_bytes());
                bytes.extend_from_slice(&position.to_le_bytes());
            }
            Self::MoveQueueItemRelative {
                item_id,
                expected_queue_revision,
                expected_item_revision,
                anchor,
                ..
            } => {
                put_identity_tag(&mut bytes, b"move-queue-item-relative");
                put_identity_id(&mut bytes, *item_id);
                bytes.extend_from_slice(&expected_queue_revision.to_le_bytes());
                bytes.extend_from_slice(&expected_item_revision.to_le_bytes());
                match anchor {
                    WireQueueMoveAnchor::Head => bytes.push(0),
                    WireQueueMoveAnchor::Tail => bytes.push(1),
                    WireQueueMoveAnchor::Before { item_id } => {
                        bytes.push(2);
                        put_identity_id(&mut bytes, *item_id);
                    }
                    WireQueueMoveAnchor::After { item_id } => {
                        bytes.push(3);
                        put_identity_id(&mut bytes, *item_id);
                    }
                }
            }
            Self::ReplaceQueueItem {
                item_id,
                expected_queue_revision,
                expected_item_revision,
                payload,
                ..
            } => {
                put_identity_tag(&mut bytes, b"replace-queue-item");
                put_identity_id(&mut bytes, *item_id);
                bytes.extend_from_slice(&expected_queue_revision.to_le_bytes());
                bytes.extend_from_slice(&expected_item_revision.to_le_bytes());
                put_identity_queue_payload(&mut bytes, payload);
            }
            Self::CancelQueueItem {
                item_id,
                expected_queue_revision,
                expected_item_revision,
                ..
            } => {
                put_identity_tag(&mut bytes, b"cancel-queue-item");
                put_identity_id(&mut bytes, *item_id);
                bytes.extend_from_slice(&expected_queue_revision.to_le_bytes());
                bytes.extend_from_slice(&expected_item_revision.to_le_bytes());
            }
            Self::Resume(request) => {
                put_identity_tag(&mut bytes, b"resume");
                put_identity_id(&mut bytes, request.session_id);
                bytes.extend_from_slice(&request.cursor.next_sequence.to_le_bytes());
                match request.cursor.last_hash {
                    Some(hash) => {
                        bytes.push(1);
                        bytes.extend_from_slice(&hash);
                    }
                    None => bytes.push(0),
                }
            }
            Self::ResumeQueue(request) => {
                put_identity_tag(&mut bytes, b"resume-queue");
                bytes.extend_from_slice(&request.after.to_le_bytes());
                bytes.extend_from_slice(&request.page_items.to_le_bytes());
            }
        }
        CommandIdentity::from_bytes(Sha256::digest(bytes).into())
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn identity_excludes_request_id_but_includes_command_payload() {
        let session_id = Id::new_v4().unwrap();
        let first = Command::AppendMessage {
            request_id: Id::new_v4().unwrap(),
            session_id,
            content: "same".into(),
        };
        let retry_request_id = Id::new_v4().unwrap();
        let retry = Command::AppendMessage {
            request_id: retry_request_id,
            session_id,
            content: "same".into(),
        };
        let different = Command::AppendMessage {
            request_id: retry_request_id,
            session_id,
            content: "different".into(),
        };
        assert_eq!(first.identity(), retry.identity());
        assert_ne!(first.identity(), different.identity());
    }

    #[test]
    fn execute_identity_covers_every_semantic_input() {
        let session_id = Id::new_v4().unwrap();
        let command = Command::Execute {
            request_id: Id::new_v4().unwrap(),
            session_id,
            workspace: "main".into(),
            revision: "HEAD".into(),
            program: "printf".into(),
            arguments: vec!["tau".into()],
            directory: Some("crates".into()),
            environment: BTreeMap::from([("LANG".into(), "C".into())]),
            timeout_ms: 1000,
            output_limit: 1024,
        };
        let mut changed = command.clone();
        if let Command::Execute { output_limit, .. } = &mut changed {
            *output_limit += 1;
        }
        assert_ne!(command.identity(), changed.identity());
        Frame::new(Message::Command(command)).validate().unwrap();
    }

    #[test]
    fn move_queue_item_identity_excludes_request_id_but_covers_target_and_revisions() {
        let item_id = Id::new_v4().unwrap();
        let base = Command::MoveQueueItem {
            request_id: Id::new_v4().unwrap(),
            item_id,
            expected_queue_revision: 1,
            expected_item_revision: 1,
            position: 3,
        };
        let retry = Command::MoveQueueItem {
            request_id: Id::new_v4().unwrap(),
            item_id,
            expected_queue_revision: 1,
            expected_item_revision: 1,
            position: 3,
        };
        assert_eq!(base.identity(), retry.identity());

        let mut different_position = base.clone();
        if let Command::MoveQueueItem { position, .. } = &mut different_position {
            *position += 1;
        }
        assert_ne!(base.identity(), different_position.identity());

        let mut different_queue_revision = base.clone();
        if let Command::MoveQueueItem {
            expected_queue_revision,
            ..
        } = &mut different_queue_revision
        {
            *expected_queue_revision += 1;
        }
        assert_ne!(base.identity(), different_queue_revision.identity());

        let mut different_item_revision = base.clone();
        if let Command::MoveQueueItem {
            expected_item_revision,
            ..
        } = &mut different_item_revision
        {
            *expected_item_revision += 1;
        }
        assert_ne!(base.identity(), different_item_revision.identity());

        let mut different_item = base;
        if let Command::MoveQueueItem { item_id, .. } = &mut different_item {
            *item_id = Id::new_v4().unwrap();
        }
        assert_ne!(
            Command::MoveQueueItem {
                request_id: Id::new_v4().unwrap(),
                item_id,
                expected_queue_revision: 1,
                expected_item_revision: 1,
                position: 3,
            }
            .identity(),
            different_item.identity()
        );
    }

    #[test]
    fn replace_queue_item_identity_covers_the_replacement_payload() {
        let base = Command::ReplaceQueueItem {
            request_id: Id::new_v4().unwrap(),
            item_id: Id::new_v4().unwrap(),
            expected_queue_revision: 1,
            expected_item_revision: 1,
            payload: WireQueueItemPayload::Message {
                content: "hello".into(),
            },
        };
        let mut different_payload = base.clone();
        if let Command::ReplaceQueueItem { payload, .. } = &mut different_payload {
            *payload = WireQueueItemPayload::Execute {
                workspace: "main".into(),
                revision: "HEAD".into(),
                program: "true".into(),
                arguments: Vec::new(),
                directory: None,
                environment: BTreeMap::new(),
                timeout_ms: 1000,
                output_limit: 1024,
            };
        }
        assert_ne!(base.identity(), different_payload.identity());
    }

    #[test]
    fn enqueue_execute_identity_covers_every_semantic_input() {
        let command = Command::EnqueueExecute {
            request_id: Id::new_v4().unwrap(),
            session_id: Id::new_v4().unwrap(),
            workspace: "main".into(),
            revision: "HEAD".into(),
            program: "printf".into(),
            arguments: vec!["tau".into()],
            directory: Some("crates".into()),
            environment: BTreeMap::from([("LANG".into(), "C".into())]),
            timeout_ms: 1000,
            output_limit: 1024,
        };
        let mut changed = command.clone();
        if let Command::EnqueueExecute { output_limit, .. } = &mut changed {
            *output_limit += 1;
        }
        assert_ne!(command.identity(), changed.identity());
        Frame::new(Message::Command(command)).validate().unwrap();
    }

    #[test]
    fn command_identity_uses_the_shared_semantic_type() {
        fn accepts_shared_identity(_: id_base::CommandIdentity) {}

        accepts_shared_identity(
            Command::Pair {
                request_id: Id::new_v4().unwrap(),
                code: "123456".into(),
            }
            .identity(),
        );
    }
}

#[cfg(test)]
mod wire_validation_tests {
    use super::*;

    #[test]
    fn unit_event_payloads_allow_missing_or_null_data() {
        for event_type in ["SessionStarted", "SessionCompleted"] {
            for data in ["", ",\"data\":null"] {
                let json = format!(r#"{{"type":"{event_type}"{data}}}"#);
                assert!(
                    serde_json::from_str::<WireEventPayload>(&json).is_ok(),
                    "{json}"
                );
            }
        }
    }

    #[test]
    fn unit_event_payloads_reject_unexpected_data() {
        for event_type in ["SessionStarted", "SessionCompleted"] {
            for data in ["{}", "[]", "0", "\"unexpected\""] {
                let json = format!(r#"{{"type":"{event_type}","data":{data}}}"#);
                let error = serde_json::from_str::<WireEventPayload>(&json).unwrap_err();
                assert!(error.to_string().contains("must not contain data"));
            }
        }
    }

    #[test]
    fn data_event_variants_require_their_expected_object_payload() {
        for event_type in ["Message", "Checkpoint"] {
            for data in ["", ",\"data\":null", ",\"data\":{}", ",\"data\":1"] {
                let json = format!(r#"{{"type":"{event_type}"{data}}}"#);
                serde_json::from_str::<WireEventPayload>(&json).unwrap_err();
            }
        }
    }

    #[test]
    fn frame_validation_rejects_invalid_event_timestamps() {
        let event = WireEvent {
            session_id: Id::nil(),
            sequence: 1,
            event_id: Id::from_u128(1),
            occurred_at: WireTimestamp {
                seconds: 0,
                nanoseconds: 1_000_000_000,
            },
            previous_hash: None,
            hash: [0; 32],
            payload: WireEventPayload::SessionStarted,
        };
        let frame = Frame::new(Message::Event(event));
        assert_eq!(
            frame.validate().unwrap_err().kind(),
            ErrorKind::InvalidTimestamp
        );
    }

    #[test]
    fn pairing_frames_reject_weak_codes_and_malformed_credentials() {
        let weak = Frame::new(Message::Command(Command::Pair {
            request_id: Id::new_v4().unwrap(),
            code: "123456".to_owned(),
        }));
        assert_eq!(
            weak.validate().unwrap_err().kind(),
            ErrorKind::InvalidPairingCode
        );

        let malformed = Frame::new(Message::Pairing(PairingResponse {
            request_id: Id::new_v4().unwrap(),
            device_static_key: vec![0; NOISE_STATIC_KEY_LENGTH - 1],
            master_static_key: vec![0; NOISE_STATIC_KEY_LENGTH],
        }));
        assert_eq!(
            malformed.validate().unwrap_err().kind(),
            ErrorKind::InvalidPairingCredential
        );

        let valid = Frame::new(Message::Command(Command::Pair {
            request_id: Id::new_v4().unwrap(),
            code: "a1".repeat(PAIRING_CODE_LENGTH / 2),
        }));
        valid.validate().unwrap();
    }

    #[test]
    fn wire_error_uses_protocol_vocabulary() {
        let error = WireError::new(WireErrorCode::InvalidRequest, "request is invalid");
        let json = serde_json::to_vec(&error).unwrap();
        assert_eq!(
            json,
            br#"{"code":"invalid_request","message":"request is invalid"}"#
        );
        assert!(!String::from_utf8(json).unwrap().contains("ErrorKind"));
    }

    #[test]
    fn protocol_errors_map_to_safe_wire_categories() {
        let errors = [
            (
                protocol_err!(InvalidTimestamp, "internal timestamp detail"),
                WireErrorCode::InvalidEvent,
                "event timestamp is invalid",
            ),
            (
                protocol_err!(InvalidChatResponse, "internal response detail"),
                WireErrorCode::InvalidRequest,
                "chat response is invalid",
            ),
            (
                protocol_err!(InvalidCorrelation, "internal correlation detail"),
                WireErrorCode::InvalidRequest,
                "request correlation is invalid",
            ),
            (
                protocol_err!(InvalidPairingCode, "internal pairing detail"),
                WireErrorCode::InvalidRequest,
                "pairing data is invalid",
            ),
            (
                protocol_err!(InvalidPairingCredential, "internal credential detail"),
                WireErrorCode::InvalidRequest,
                "pairing data is invalid",
            ),
            (
                protocol_err!(UnsupportedVersion { version: 9 }, "internal version detail"),
                WireErrorCode::UnsupportedVersion,
                "protocol version is unsupported",
            ),
        ];
        for (error, code, message) in errors {
            let wire = WireError::from_protocol_error(&error);
            assert_eq!(wire.code, code);
            assert_eq!(wire.message, message);
            assert!(!wire.message.contains("internal"));
        }
    }

    #[test]
    fn pairing_keys_are_validated_at_the_protocol_boundary() {
        let response = PairingResponse {
            request_id: Id::nil(),
            device_static_key: vec![0; NOISE_STATIC_KEY_BYTES - 1],
            master_static_key: vec![0; NOISE_STATIC_KEY_BYTES],
        };
        let error = Frame::new(Message::Pairing(response))
            .validate()
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidCorrelation);
    }

    #[test]
    fn client_request_ids_are_validated_at_the_protocol_boundary() {
        let session_id = Id::new_v4().unwrap();
        let resume = ResumeRequest {
            request_id: Id::nil(),
            session_id,
            cursor: Cursor::beginning(),
        };
        let frames = [
            Frame::new(Message::Command(Command::Pair {
                request_id: Id::nil(),
                code: "a1".repeat(PAIRING_CODE_LENGTH / 2),
            })),
            Frame::new(Message::Command(Command::CreateSession {
                request_id: Id::nil(),
            })),
            Frame::new(Message::Command(Command::ListSessions {
                request_id: Id::nil(),
                after: Id::nil(),
                page_sessions: 32,
            })),
            Frame::new(Message::Command(Command::AppendMessage {
                request_id: Id::nil(),
                session_id,
                content: "hello".into(),
            })),
            Frame::new(Message::Command(Command::CreateCheckpoint {
                request_id: Id::nil(),
                session_id,
                label: "checkpoint".into(),
            })),
            Frame::new(Message::Command(Command::CompleteSession {
                request_id: Id::nil(),
                session_id,
            })),
            Frame::new(Message::Command(Command::Resume(resume.clone()))),
            Frame::new(Message::Resume(resume)),
        ];

        for frame in frames {
            assert_eq!(
                frame.validate().unwrap_err().kind(),
                ErrorKind::InvalidCorrelation
            );
        }
    }

    #[test]
    fn valid_pair_request_id_and_code_pass_boundary_validation() {
        let frame = Frame::new(Message::Command(Command::Pair {
            request_id: Id::new_v4().unwrap(),
            code: "a1".repeat(PAIRING_CODE_LENGTH / 2),
        }));
        frame.validate().unwrap();
    }

    #[test]
    fn model_profile_frames_validate_safe_metadata_and_selection_identity() {
        let request_id = Id::new_v4().unwrap();
        let session_id = Id::new_v4().unwrap();
        let command = Command::SelectModelProfile {
            request_id,
            session_id,
            profile: "openrouter-main".into(),
        };
        Frame::new(Message::Command(command.clone()))
            .validate()
            .unwrap();
        let retry = Command::SelectModelProfile {
            request_id: Id::new_v4().unwrap(),
            session_id,
            profile: "openrouter-main".into(),
        };
        assert_eq!(command.identity(), retry.identity());
        let list = ModelProfileListResponse {
            request_id,
            session_id,
            profiles: vec![ModelProfile {
                alias: "openrouter-main".into(),
                provider: ModelProviderKind::OpenRouter,
                model: "openai/gpt-5".into(),
                active: true,
            }],
        };
        Frame::new(Message::ModelProfileList(list))
            .validate()
            .unwrap();
        let multiple_active = Frame::new(Message::ModelProfileList(ModelProfileListResponse {
            request_id,
            session_id,
            profiles: vec![
                ModelProfile {
                    alias: "openrouter-main".into(),
                    provider: ModelProviderKind::OpenRouter,
                    model: "openai/gpt-5".into(),
                    active: true,
                },
                ModelProfile {
                    alias: "openai-main".into(),
                    provider: ModelProviderKind::OpenAiCompatible,
                    model: "gpt-5".into(),
                    active: true,
                },
            ],
        }));
        assert_eq!(
            multiple_active.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
        let duplicate_alias = Frame::new(Message::ModelProfileList(ModelProfileListResponse {
            request_id,
            session_id,
            profiles: vec![
                ModelProfile {
                    alias: "openrouter-main".into(),
                    provider: ModelProviderKind::OpenRouter,
                    model: "openai/gpt-5".into(),
                    active: true,
                },
                ModelProfile {
                    alias: "openrouter-main".into(),
                    provider: ModelProviderKind::OpenAiCompatible,
                    model: "gpt-5".into(),
                    active: false,
                },
            ],
        }));
        assert_eq!(
            duplicate_alias.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
        let invalid = Frame::new(Message::Command(Command::SelectModelProfile {
            request_id,
            session_id,
            profile: "OpenRouter".into(),
        }));
        assert_eq!(
            invalid.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    #[test]
    fn openrouter_configuration_key_is_bounded_and_redacted() {
        let key = ModelProfileApiKey::try_from("sk-or-v1-example".to_owned()).unwrap();
        assert!(!format!("{key:?}").contains(key.as_str()));
        let frame = Frame::new(Message::Command(Command::AddOpenRouterModelProfile {
            request_id: Id::new_v4().unwrap(),
            session_id: Id::new_v4().unwrap(),
            profile: "router".into(),
            model: "openai/gpt-4.1".into(),
            api_key: key,
        }));
        frame.validate().unwrap();
        ModelProfileApiKey::try_from("bad key".to_owned()).unwrap_err();
    }

    #[test]
    fn provider_tagged_model_profile_configurations_validate_and_identify() {
        let request_id = Id::new_v4().unwrap();
        let session_id = Id::new_v4().unwrap();
        let api_key = ModelProfileApiKey::try_from("compatible-test-key".to_owned()).unwrap();
        let command = Command::AddModelProfile {
            request_id,
            session_id,
            profile: "compatible-main".into(),
            configuration: ModelProfileConfiguration::OpenAiCompatible {
                model: "local-model".into(),
                base_url: "https://gateway.example.test/openai".into(),
            },
            api_key,
        };
        Frame::new(Message::Command(command.clone()))
            .validate()
            .unwrap();
        assert_eq!(
            command.identity(),
            Command::AddModelProfile {
                request_id: Id::new_v4().unwrap(),
                session_id,
                profile: "compatible-main".into(),
                configuration: ModelProfileConfiguration::OpenAiCompatible {
                    model: "local-model".into(),
                    base_url: "https://gateway.example.test/openai".into(),
                },
                api_key: ModelProfileApiKey::try_from("compatible-test-key".to_owned()).unwrap(),
            }
            .identity()
        );
        assert!(matches!(
            command,
            Command::AddModelProfile {
                configuration: ModelProfileConfiguration::OpenAiCompatible { ref model, ref base_url },
                ..
            } if model == "local-model" && base_url == "https://gateway.example.test/openai"
        ));
    }

    #[test]
    fn compatible_model_profile_rejects_unsafe_or_full_completion_urls() {
        for base_url in [
            "http://gateway.example.test",
            "https://user@gateway.example.test",
            "https://gateway.example.test/openai?debug=true",
            "https://gateway.example.test/openai#fragment",
            "https://gateway.example.test/v1/chat/completions",
            "https://openrouter.ai/api/v1",
            "https://openrouter.ai:8443/api/v1",
        ] {
            let frame = Frame::new(Message::Command(Command::AddModelProfile {
                request_id: Id::new_v4().unwrap(),
                session_id: Id::new_v4().unwrap(),
                profile: "compatible".into(),
                configuration: ModelProfileConfiguration::OpenAiCompatible {
                    model: "model".into(),
                    base_url: base_url.into(),
                },
                api_key: ModelProfileApiKey::try_from("compatible-test-key".to_owned()).unwrap(),
            }));
            assert_eq!(
                frame.validate().unwrap_err().kind(),
                ErrorKind::InvalidCorrelation,
                "{base_url} should be rejected"
            );
        }
    }

    #[test]
    fn execute_boundary_rejects_oversized_and_unbounded_inputs() {
        let base = Command::Execute {
            request_id: Id::new_v4().unwrap(),
            session_id: Id::new_v4().unwrap(),
            workspace: "main".into(),
            revision: "HEAD".into(),
            program: "true".into(),
            arguments: Vec::new(),
            directory: None,
            environment: BTreeMap::new(),
            timeout_ms: 1000,
            output_limit: 1024,
        };
        let mut oversized = base.clone();
        if let Command::Execute { arguments, .. } = &mut oversized {
            arguments.resize(MAX_EXECUTE_ARGUMENTS + 1, "x".into());
        }
        assert!(Frame::new(Message::Command(oversized)).validate().is_err());
        let mut unbounded = base;
        if let Command::Execute { timeout_ms, .. } = &mut unbounded {
            *timeout_ms = MAX_EXECUTE_TIMEOUT_MS + 1;
        }
        assert!(Frame::new(Message::Command(unbounded)).validate().is_err());
    }

    #[test]
    fn command_event_response_requires_request_and_session_correlation() {
        let event = WireEvent {
            session_id: Id::from_u128(1),
            sequence: 1,
            event_id: Id::from_u128(2),
            occurred_at: WireTimestamp {
                seconds: 0,
                nanoseconds: 0,
            },
            previous_hash: None,
            hash: [0; 32],
            payload: WireEventPayload::SessionStarted,
        };
        let response = CommandEventResponse {
            request_id: Id::from_u128(3),
            session_id: Id::from_u128(4),
            event,
        };
        let error = Frame::new(Message::CommandEvent(response))
            .validate()
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidCorrelation);
    }

    #[test]
    fn chat_response_requires_matching_session_and_bounded_content() {
        let event = WireEvent {
            session_id: Id::from_u128(1),
            sequence: 1,
            event_id: Id::from_u128(2),
            occurred_at: WireTimestamp {
                seconds: 0,
                nanoseconds: 0,
            },
            previous_hash: None,
            hash: [0; 32],
            payload: WireEventPayload::SessionStarted,
        };
        let mismatched = Frame::new(Message::ChatResponse(ChatResponse {
            request_id: Id::from_u128(3),
            session_id: Id::from_u128(4),
            user_event: event.clone(),
            content: "response".into(),
        }));
        assert_eq!(
            mismatched.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        let nil_request = ChatResponse {
            request_id: Id::nil(),
            session_id: event.session_id,
            user_event: event.clone(),
            content: "response".into(),
        };
        assert_eq!(
            Frame::new(Message::ChatResponse(nil_request))
                .validate()
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidCorrelation
        );

        let nil_session = ChatResponse {
            request_id: Id::from_u128(3),
            session_id: Id::nil(),
            user_event: WireEvent {
                session_id: Id::nil(),
                ..event.clone()
            },
            content: "response".into(),
        };
        assert_eq!(
            Frame::new(Message::ChatResponse(nil_session))
                .validate()
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidCorrelation
        );

        let oversized = ChatResponse {
            request_id: Id::from_u128(3),
            session_id: event.session_id,
            user_event: event,
            content: "x".repeat(MAX_CHAT_RESPONSE_CONTENT_BYTES + 1),
        };
        assert_eq!(
            Frame::new(Message::ChatResponse(oversized))
                .validate()
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidChatResponse
        );
    }

    #[test]
    fn sync_response_validation_is_structural_and_defers_history_admission() {
        let session_id = Id::from_u128(1);
        let event = WireEvent {
            session_id,
            sequence: 99,
            event_id: Id::from_u128(2),
            occurred_at: WireTimestamp {
                seconds: 0,
                nanoseconds: 0,
            },
            previous_hash: Some([9; 32]),
            hash: [8; 32],
            payload: WireEventPayload::SessionStarted,
        };
        let response = SyncResponse {
            session_id,
            events: vec![event.clone()],
            cursor: Cursor::beginning(),
            complete: false,
        };
        Frame::new(Message::Sync(response.clone()))
            .validate()
            .unwrap();

        let nil_session = Frame::new(Message::Sync(SyncResponse {
            session_id: Id::nil(),
            ..response.clone()
        }));
        assert_eq!(
            nil_session.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        let zero_cursor = Frame::new(Message::Sync(SyncResponse {
            cursor: Cursor {
                next_sequence: 0,
                last_hash: None,
            },
            ..response.clone()
        }));
        assert_eq!(
            zero_cursor.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        let wrong_session_event = Frame::new(Message::Sync(SyncResponse {
            events: vec![WireEvent {
                session_id: Id::from_u128(3),
                ..event
            }],
            ..response
        }));
        assert_eq!(
            wrong_session_event.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    #[test]
    fn direct_chat_response_deserialization_rejects_empty_content() {
        let json = r#"{"request_id":"00000000-0000-0000-0000-000000000003","session_id":"00000000-0000-0000-0000-000000000001","user_event":{"session_id":"00000000-0000-0000-0000-000000000001","sequence":1,"event_id":"00000000-0000-0000-0000-000000000002","occurred_at":{"seconds":0,"nanoseconds":0},"previous_hash":null,"hash":[0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],"payload":{"type":"SessionStarted"}},"content":""}"#;
        serde_json::from_str::<ChatResponse>(json).unwrap_err();
    }

    #[test]
    fn chat_response_chunk_round_trips_through_json() {
        let chunk = ChatResponseChunk {
            request_id: Id::new_v4().unwrap(),
            session_id: Id::new_v4().unwrap(),
            sequence: 3,
            delta: "some text".into(),
        };
        let frame = Frame::new(Message::ChatResponseChunk(chunk.clone()));
        frame.validate().unwrap();
        let encoded = serde_json::to_vec(&frame).unwrap();
        let decoded: Frame = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, frame);
        match decoded.message {
            Message::ChatResponseChunk(decoded_chunk) => assert_eq!(decoded_chunk, chunk),
            other => panic!("unexpected message variant: {other:?}"),
        }
    }

    #[test]
    fn chat_response_chunk_rejects_empty_or_oversized_delta_and_bad_correlation() {
        let base = ChatResponseChunk {
            request_id: Id::new_v4().unwrap(),
            session_id: Id::new_v4().unwrap(),
            sequence: 0,
            delta: "hi".into(),
        };

        let mut empty = base.clone();
        empty.delta = String::new();
        assert_eq!(
            Frame::new(Message::ChatResponseChunk(empty))
                .validate()
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidChatResponse
        );

        let mut oversized = base.clone();
        oversized.delta = "x".repeat(MAX_CHAT_CHUNK_DELTA_BYTES + 1);
        assert_eq!(
            Frame::new(Message::ChatResponseChunk(oversized))
                .validate()
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidChatResponse
        );

        let mut nil_request = base.clone();
        nil_request.request_id = Id::nil();
        assert_eq!(
            Frame::new(Message::ChatResponseChunk(nil_request))
                .validate()
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidCorrelation
        );

        let mut nil_session = base;
        nil_session.session_id = Id::nil();
        assert_eq!(
            Frame::new(Message::ChatResponseChunk(nil_session))
                .validate()
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    #[test]
    fn list_sessions_round_trips_and_a_nil_cursor_validates() {
        let command = Command::ListSessions {
            request_id: Id::new_v4().unwrap(),
            after: Id::nil(),
            page_sessions: 64,
        };
        let frame = Frame::new(Message::Command(command.clone()));
        frame.validate().unwrap();
        let json = serde_json::to_vec(&frame).unwrap();
        let decoded: Frame = serde_json::from_slice(&json).unwrap();
        assert_eq!(decoded, frame);
    }

    #[test]
    fn list_sessions_rejects_a_zero_page_size() {
        let frame = Frame::new(Message::Command(Command::ListSessions {
            request_id: Id::new_v4().unwrap(),
            after: Id::nil(),
            page_sessions: 0,
        }));
        assert_eq!(
            frame.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    #[test]
    fn session_list_response_round_trips_and_validates_its_request_id() {
        let response = SessionListResponse {
            request_id: Id::new_v4().unwrap(),
            sessions: vec![WireSessionSummary {
                session_id: Id::new_v4().unwrap(),
                project_id: Id::new_v4().unwrap(),
                created_at: WireTimestamp {
                    seconds: 10,
                    nanoseconds: 0,
                },
                status: "active".into(),
            }],
            has_more: false,
        };
        let frame = Frame::new(Message::SessionList(response.clone()));
        frame.validate().unwrap();
        let json = serde_json::to_vec(&frame).unwrap();
        let decoded: Frame = serde_json::from_slice(&json).unwrap();
        assert_eq!(decoded, frame);

        let invalid = Frame::new(Message::SessionList(SessionListResponse {
            request_id: Id::nil(),
            ..response
        }));
        assert_eq!(
            invalid.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    fn sample_queue_item_summary(session_id: Id, request_id: Id) -> WireQueueItemSummary {
        WireQueueItemSummary {
            item_id: Id::new_v4().unwrap(),
            session_id,
            request_id,
            kind: WireQueueItemKind::Message,
            state: WireQueueItemState::Queued,
            position: 1,
            item_revision: 1,
            queue_revision: 1,
            created_at: WireTimestamp {
                seconds: 0,
                nanoseconds: 0,
            },
            updated_at: WireTimestamp {
                seconds: 0,
                nanoseconds: 0,
            },
            terminal_event_sequence: None,
        }
    }

    #[test]
    fn queue_commands_round_trip_and_validate() {
        let session_id = Id::new_v4().unwrap();
        let item_id = Id::new_v4().unwrap();
        let commands = [
            Command::EnqueueMessage {
                request_id: Id::new_v4().unwrap(),
                session_id,
                content: "do the thing".into(),
            },
            Command::EnqueueExecute {
                request_id: Id::new_v4().unwrap(),
                session_id,
                workspace: "main".into(),
                revision: "HEAD".into(),
                program: "true".into(),
                arguments: Vec::new(),
                directory: None,
                environment: BTreeMap::new(),
                timeout_ms: 1000,
                output_limit: 1024,
            },
            Command::ListQueue {
                request_id: Id::new_v4().unwrap(),
                after: None,
                page_items: 32,
            },
            Command::ListQueue {
                request_id: Id::new_v4().unwrap(),
                after: Some(item_id),
                page_items: 32,
            },
            Command::MoveQueueItem {
                request_id: Id::new_v4().unwrap(),
                item_id,
                expected_queue_revision: 1,
                expected_item_revision: 1,
                position: 2,
            },
            Command::ReplaceQueueItem {
                request_id: Id::new_v4().unwrap(),
                item_id,
                expected_queue_revision: 1,
                expected_item_revision: 1,
                payload: WireQueueItemPayload::Message {
                    content: "replacement".into(),
                },
            },
            Command::CancelQueueItem {
                request_id: Id::new_v4().unwrap(),
                item_id,
                expected_queue_revision: 1,
                expected_item_revision: 1,
            },
            Command::ResumeQueue(ResumeQueueRequest {
                request_id: Id::new_v4().unwrap(),
                after: 0,
                page_items: 32,
            }),
        ];
        for command in commands {
            let frame = Frame::new(Message::Command(command.clone()));
            frame.validate().unwrap();
            let json = serde_json::to_vec(&frame).unwrap();
            let decoded: Frame = serde_json::from_slice(&json).unwrap();
            assert_eq!(decoded, frame);
        }
    }

    #[test]
    fn queue_responses_round_trip_and_validate() {
        let session_id = Id::new_v4().unwrap();
        let request_id = Id::new_v4().unwrap();
        let summary = sample_queue_item_summary(session_id, request_id);
        let frames = [
            Frame::new(Message::QueueAccepted(QueueAcceptedResponse {
                request_id: Some(request_id),
                item: summary.clone(),
                replayed: false,
            })),
            Frame::new(Message::QueueAccepted(QueueAcceptedResponse {
                request_id: None,
                item: summary.clone(),
                replayed: false,
            })),
            Frame::new(Message::QueueSnapshot(QueueSnapshotResponse {
                request_id,
                items: vec![summary.clone()],
                queue_revision: 1,
                has_more: false,
                cursor: 0,
            })),
            Frame::new(Message::QueueChanged(QueueChangedResponse {
                request_id: Some(request_id),
                sequence: 1,
                item: summary.clone(),
            })),
            Frame::new(Message::QueueChanged(QueueChangedResponse {
                request_id: None,
                sequence: 1,
                item: summary.clone(),
            })),
            Frame::new(Message::ResumeQueue(ResumeQueueRequest {
                request_id,
                after: 0,
                page_items: 32,
            })),
            Frame::new(Message::QueueSync(QueueSyncResponse {
                request_id,
                changes: vec![WireQueueChange {
                    sequence: 1,
                    item: summary.clone(),
                }],
                cursor: 1,
                has_more: false,
                snapshot_required: false,
            })),
            Frame::new(Message::QueueSync(QueueSyncResponse {
                request_id,
                changes: Vec::new(),
                cursor: 0,
                has_more: false,
                snapshot_required: true,
            })),
        ];
        for frame in frames {
            frame.validate().unwrap();
            let json = serde_json::to_vec(&frame).unwrap();
            let decoded: Frame = serde_json::from_slice(&json).unwrap();
            assert_eq!(decoded, frame);
        }
    }

    #[test]
    fn queue_commands_reject_malformed_payloads() {
        let session_id = Id::new_v4().unwrap();
        let item_id = Id::new_v4().unwrap();

        // Empty message content.
        let empty_message = Frame::new(Message::Command(Command::EnqueueMessage {
            request_id: Id::new_v4().unwrap(),
            session_id,
            content: String::new(),
        }));
        assert_eq!(
            empty_message.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        // Oversized message content.
        let oversized_message = Frame::new(Message::Command(Command::EnqueueMessage {
            request_id: Id::new_v4().unwrap(),
            session_id,
            content: "x".repeat(session::MAX_QUEUE_MESSAGE_BYTES + 1),
        }));
        assert_eq!(
            oversized_message.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        // Empty program in a replacement execute payload.
        let empty_program = Frame::new(Message::Command(Command::ReplaceQueueItem {
            request_id: Id::new_v4().unwrap(),
            item_id,
            expected_queue_revision: 1,
            expected_item_revision: 1,
            payload: WireQueueItemPayload::Execute {
                workspace: "main".into(),
                revision: "HEAD".into(),
                program: String::new(),
                arguments: Vec::new(),
                directory: None,
                environment: BTreeMap::new(),
                timeout_ms: 1000,
                output_limit: 1024,
            },
        }));
        assert_eq!(
            empty_program.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        // Unbounded execute argument count.
        let mut oversized_arguments = Command::EnqueueExecute {
            request_id: Id::new_v4().unwrap(),
            session_id,
            workspace: "main".into(),
            revision: "HEAD".into(),
            program: "true".into(),
            arguments: Vec::new(),
            directory: None,
            environment: BTreeMap::new(),
            timeout_ms: 1000,
            output_limit: 1024,
        };
        if let Command::EnqueueExecute { arguments, .. } = &mut oversized_arguments {
            arguments.resize(session::MAX_QUEUE_EXECUTE_ARGUMENTS + 1, "x".into());
        }
        assert_eq!(
            Frame::new(Message::Command(oversized_arguments))
                .validate()
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    #[test]
    fn queue_snapshot_rejects_oversized_listings() {
        let session_id = Id::new_v4().unwrap();
        let request_id = Id::new_v4().unwrap();
        let items = (0..=session::MAX_QUEUE_LIST_PAGE_ITEMS)
            .map(|_| sample_queue_item_summary(session_id, request_id))
            .collect();
        let frame = Frame::new(Message::QueueSnapshot(QueueSnapshotResponse {
            request_id,
            items,
            queue_revision: 1,
            has_more: false,
            cursor: 0,
        }));
        assert_eq!(
            frame.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    #[test]
    fn queue_sync_rejects_oversized_and_unordered_change_pages() {
        let session_id = Id::new_v4().unwrap();
        let request_id = Id::new_v4().unwrap();

        let oversized_changes = (0..=session::MAX_QUEUE_CHANGE_PAGE_ITEMS)
            .map(|index| WireQueueChange {
                sequence: index as u64 + 1,
                item: sample_queue_item_summary(session_id, request_id),
            })
            .collect();
        let oversized = Frame::new(Message::QueueSync(QueueSyncResponse {
            request_id,
            changes: oversized_changes,
            cursor: 1,
            has_more: true,
            snapshot_required: false,
        }));
        assert_eq!(
            oversized.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        let unordered = Frame::new(Message::QueueSync(QueueSyncResponse {
            request_id,
            changes: vec![
                WireQueueChange {
                    sequence: 2,
                    item: sample_queue_item_summary(session_id, request_id),
                },
                WireQueueChange {
                    sequence: 1,
                    item: sample_queue_item_summary(session_id, request_id),
                },
            ],
            cursor: 2,
            has_more: false,
            snapshot_required: false,
        }));
        assert_eq!(
            unordered.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        let inconsistent_snapshot_required = Frame::new(Message::QueueSync(QueueSyncResponse {
            request_id,
            changes: vec![WireQueueChange {
                sequence: 1,
                item: sample_queue_item_summary(session_id, request_id),
            }],
            cursor: 1,
            has_more: false,
            snapshot_required: true,
        }));
        assert_eq!(
            inconsistent_snapshot_required
                .validate()
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    #[test]
    fn list_queue_rejects_a_nil_cursor_and_a_zero_page_size() {
        let nil_cursor = Frame::new(Message::Command(Command::ListQueue {
            request_id: Id::new_v4().unwrap(),
            after: Some(Id::nil()),
            page_items: 32,
        }));
        assert_eq!(
            nil_cursor.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        let zero_page = Frame::new(Message::Command(Command::ListQueue {
            request_id: Id::new_v4().unwrap(),
            after: None,
            page_items: 0,
        }));
        assert_eq!(
            zero_page.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    #[test]
    fn queue_edits_reject_zero_revisions_as_structurally_stale() {
        let item_id = Id::new_v4().unwrap();

        let zero_queue_revision = Frame::new(Message::Command(Command::MoveQueueItem {
            request_id: Id::new_v4().unwrap(),
            item_id,
            expected_queue_revision: 0,
            expected_item_revision: 1,
            position: 1,
        }));
        assert_eq!(
            zero_queue_revision.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        let zero_item_revision = Frame::new(Message::Command(Command::CancelQueueItem {
            request_id: Id::new_v4().unwrap(),
            item_id,
            expected_queue_revision: 1,
            expected_item_revision: 0,
        }));
        assert_eq!(
            zero_item_revision.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        let zero_position = Frame::new(Message::Command(Command::MoveQueueItem {
            request_id: Id::new_v4().unwrap(),
            item_id,
            expected_queue_revision: 1,
            expected_item_revision: 1,
            position: 0,
        }));
        assert_eq!(
            zero_position.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
    }

    #[test]
    fn queue_edit_request_ids_are_validated_at_the_protocol_boundary() {
        let item_id = Id::new_v4().unwrap();
        let frames = [
            Frame::new(Message::Command(Command::EnqueueMessage {
                request_id: Id::nil(),
                session_id: Id::new_v4().unwrap(),
                content: "hi".into(),
            })),
            Frame::new(Message::Command(Command::ListQueue {
                request_id: Id::nil(),
                after: None,
                page_items: 32,
            })),
            Frame::new(Message::Command(Command::MoveQueueItem {
                request_id: Id::nil(),
                item_id,
                expected_queue_revision: 1,
                expected_item_revision: 1,
                position: 1,
            })),
            Frame::new(Message::Command(Command::CancelQueueItem {
                request_id: Id::nil(),
                item_id,
                expected_queue_revision: 1,
                expected_item_revision: 1,
            })),
            Frame::new(Message::Command(Command::ResumeQueue(ResumeQueueRequest {
                request_id: Id::nil(),
                after: 0,
                page_items: 32,
            }))),
            Frame::new(Message::ResumeQueue(ResumeQueueRequest {
                request_id: Id::nil(),
                after: 0,
                page_items: 32,
            })),
        ];
        for frame in frames {
            assert_eq!(
                frame.validate().unwrap_err().kind(),
                ErrorKind::InvalidCorrelation
            );
        }
    }

    #[test]
    fn queue_changed_and_accepted_reject_a_nil_correlated_request_id() {
        let session_id = Id::new_v4().unwrap();
        let request_id = Id::new_v4().unwrap();
        let summary = sample_queue_item_summary(session_id, request_id);

        let accepted = Frame::new(Message::QueueAccepted(QueueAcceptedResponse {
            request_id: Some(Id::nil()),
            item: summary.clone(),
            replayed: false,
        }));
        assert_eq!(
            accepted.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );

        let changed = Frame::new(Message::QueueChanged(QueueChangedResponse {
            request_id: Some(Id::nil()),
            sequence: 1,
            item: summary,
        }));
        assert_eq!(
            changed.validate().unwrap_err().kind(),
            ErrorKind::InvalidCorrelation
        );
    }
}

fn put_identity_tag(output: &mut Vec<u8>, tag: &[u8]) {
    put_identity_string(output, tag);
}

fn put_identity_id(output: &mut Vec<u8>, id: Id) {
    output.extend_from_slice(id.as_bytes());
}

fn put_identity_string(output: &mut Vec<u8>, value: impl AsRef<[u8]>) {
    let value = value.as_ref();
    output.extend_from_slice(&(value.len() as u64).to_le_bytes());
    output.extend_from_slice(value);
}

fn put_identity_queue_payload(output: &mut Vec<u8>, payload: &WireQueueItemPayload) {
    match payload {
        WireQueueItemPayload::Message { content } => {
            put_identity_tag(output, b"message");
            put_identity_string(output, content);
        }
        WireQueueItemPayload::Execute {
            workspace,
            revision,
            program,
            arguments,
            directory,
            environment,
            timeout_ms,
            output_limit,
        } => {
            put_identity_tag(output, b"execute");
            put_identity_string(output, workspace);
            put_identity_string(output, revision);
            put_identity_string(output, program);
            output.extend_from_slice(&(arguments.len() as u64).to_le_bytes());
            for argument in arguments {
                put_identity_string(output, argument);
            }
            match directory {
                Some(directory) => {
                    output.push(1);
                    put_identity_string(output, directory);
                }
                None => output.push(0),
            }
            output.extend_from_slice(&(environment.len() as u64).to_le_bytes());
            for (key, value) in environment {
                put_identity_string(output, key);
                put_identity_string(output, value);
            }
            output.extend_from_slice(&timeout_ms.to_le_bytes());
            output.extend_from_slice(&(*output_limit as u64).to_le_bytes());
        }
        WireQueueItemPayload::CreateCheckpoint { label } => {
            put_identity_tag(output, b"create-checkpoint");
            put_identity_string(output, label);
        }
        WireQueueItemPayload::CompleteSession => {
            put_identity_tag(output, b"complete-session");
        }
        WireQueueItemPayload::SelectModelProfile { profile } => {
            put_identity_tag(output, b"select-model-profile");
            put_identity_string(output, profile);
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct ResumeRequest {
    pub request_id: Id,
    pub session_id: Id,
    pub cursor: Cursor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct Cursor {
    pub next_sequence: u64,
    pub last_hash: Option<[u8; 32]>,
}

impl Cursor {
    pub const fn beginning() -> Self {
        Self {
            next_sequence: 1,
            last_hash: None,
        }
    }
}

/// A request to resume the durable queue change feed after `after`.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct ResumeQueueRequest {
    pub request_id: Id,
    /// The last queue change sequence already observed by the caller, or `0`
    /// to resume from the beginning of the retained feed.
    pub after: u64,
    pub page_items: u32,
}

/// A cheap-to-materialize summary of one session, for listing purposes.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct WireSessionSummary {
    pub session_id: Id,
    pub project_id: Id,
    pub created_at: WireTimestamp,
    /// The session's lifecycle status: `"active"` or `"completed"`.
    pub status: String,
}

/// A bounded, ordered page of session summaries returned by
/// [`Command::ListSessions`].
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct SessionListResponse {
    pub request_id: Id,
    pub sessions: Vec<WireSessionSummary>,
    pub has_more: bool,
}

/// Correlated safe metadata returned by [`Command::ListModelProfiles`].
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct ModelProfileListResponse {
    pub request_id: Id,
    pub session_id: Id,
    pub profiles: Vec<ModelProfile>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct SyncResponse {
    pub session_id: Id,
    pub events: Vec<WireEvent>,
    pub cursor: Cursor,
    pub complete: bool,
}

/// Correlated result of [`Command::EnqueueMessage`] or
/// [`Command::EnqueueExecute`]: the created or idempotently replayed item.
///
/// `request_id` is `None` when this notifies a peer that did not submit the
/// enqueue, mirroring [`Message::Error`]'s optional correlation.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct QueueAcceptedResponse {
    pub request_id: Option<Id>,
    pub item: WireQueueItemSummary,
    pub replayed: bool,
}

/// A bounded, ordered page of queue item summaries returned by
/// [`Command::ListQueue`].
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct QueueSnapshotResponse {
    pub request_id: Id,
    pub items: Vec<WireQueueItemSummary>,
    pub queue_revision: u64,
    pub has_more: bool,
    #[serde(default)]
    pub cursor: u64,
}

/// Payload-bearing detail for one queue item.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct QueueItemDetailResponse {
    pub request_id: Id,
    pub item: WireQueueItemSummary,
    pub payload: WireQueueItemPayload,
}

/// One committed queue change: a correlated reply to
/// [`Command::MoveQueueItem`], [`Command::ReplaceQueueItem`], or
/// [`Command::CancelQueueItem`], or an unsolicited notification to any other
/// connected trusted peer.
///
/// `request_id` is `None` for an unsolicited notification, mirroring
/// [`Message::Error`]'s optional correlation.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct QueueChangedResponse {
    pub request_id: Option<Id>,
    pub sequence: u64,
    pub item: WireQueueItemSummary,
}

/// Bounded, ordered queue changes after a resumed cursor, or a report that
/// the cursor fell outside the retained change feed.
///
/// When `snapshot_required` is `true`, `changes` is empty and the caller
/// must fall back to [`Command::ListQueue`] instead of replaying history.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct QueueSyncResponse {
    pub request_id: Id,
    pub changes: Vec<WireQueueChange>,
    pub cursor: u64,
    pub has_more: bool,
    pub snapshot_required: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct PairingResponse {
    pub request_id: Id,
    pub device_static_key: Vec<u8>,
    pub master_static_key: Vec<u8>,
}

/// A correlated event produced by a durable command.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct CommandEventResponse {
    pub request_id: Id,
    pub session_id: Id,
    pub event: WireEvent,
}

/// Correlated terminal local-execution result. Artifact identities are SHA-256
/// digests; host paths and captured output are intentionally absent.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct ExecutionResponse {
    pub request_id: Id,
    pub session_id: Id,
    pub event: WireEvent,
    pub outcome: ExecutionOutcome,
    pub stdout_artifact: Option<[u8; 32]>,
    pub stderr_artifact: Option<[u8; 32]>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde", rename_all = "snake_case")]
pub enum ExecutionOutcome {
    Exited { code: Option<i32> },
    TimedOut,
    Cancelled,
}

impl PairingResponse {
    fn validate_keys(&self) -> Result<(), Error> {
        if self.request_id == Id::nil() {
            return Err(protocol_err!(
                InvalidCorrelation,
                "pairing response request id is invalid",
            ));
        }
        validate_pairing_response(self)
    }
}

/// Correlated model output returned after both user and assistant events commit.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(crate = "serde")]
pub struct ChatResponse {
    pub request_id: Id,
    pub session_id: Id,
    pub user_event: WireEvent,
    pub content: String,
}

#[derive(serde::Deserialize)]
#[serde(crate = "serde")]
struct RawChatResponse {
    request_id: Id,
    session_id: Id,
    user_event: WireEvent,
    content: String,
}

impl<'de> Deserialize<'de> for ChatResponse {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let response = RawChatResponse::deserialize(deserializer)?;
        validate_chat_response_content(&response.content)
            .map_err(|error| serde::de::Error::custom(error.message()))?;
        Ok(Self {
            request_id: response.request_id,
            session_id: response.session_id,
            user_event: response.user_event,
            content: response.content,
        })
    }
}

/// One incremental fragment of an in-progress streamed chat response.
///
/// Chunks carry only incremental text, no completion signal: the stream
/// always ends with an ordinary [`ChatResponse`] carrying the full
/// accumulated content and the correlated user event.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub struct ChatResponseChunk {
    pub request_id: Id,
    pub session_id: Id,
    pub sequence: u32,
    pub delta: String,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(crate = "serde")]
pub enum Message {
    ToolApprovalRequest(ToolApprovalRequest),
    ToolApprovalList(ToolApprovalList),
    ToolApprovalResolved(ToolApprovalResolved),
    WorkspaceInspection(WorkspaceInspection),
    WorkspaceResult(WorkspaceResult),
    WorkspaceArtifact(WorkspaceArtifact),
    Command(Command),
    Pairing(PairingResponse),
    Event(WireEvent),
    CommandEvent(CommandEventResponse),
    ChatResponse(ChatResponse),
    ChatResponseChunk(ChatResponseChunk),
    ExecutionResponse(ExecutionResponse),
    Resume(ResumeRequest),
    Sync(SyncResponse),
    SessionList(SessionListResponse),
    ModelProfileList(ModelProfileListResponse),
    /// A correlated reply to [`Command::EnqueueMessage`] or
    /// [`Command::EnqueueExecute`], or an unsolicited notification of an
    /// item another peer enqueued; see [`QueueAcceptedResponse`].
    QueueAccepted(QueueAcceptedResponse),
    QueueSnapshot(QueueSnapshotResponse),
    QueueItemDetail(QueueItemDetailResponse),
    /// A correlated reply to a queue edit command, or an unsolicited change
    /// notification; see [`QueueChangedResponse`].
    QueueChanged(QueueChangedResponse),
    ResumeQueue(ResumeQueueRequest),
    QueueSync(QueueSyncResponse),
    Error {
        request_id: Option<Id>,
        error: WireError,
    },
}

/// A versioned protocol frame.
///
/// The derived/direct Serde representation is a trusted format adapter: it
/// checks the wire version during deserialization but does not perform all
/// semantic validation. Untrusted input must be passed through the owning
/// codec, such as `tau_codec_json::JsonCodec::decode_frame`, which also calls
/// [`Frame::validate`].
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(crate = "serde")]
pub struct Frame {
    pub version: u16,
    pub message: Message,
}

impl Frame {
    /// Creates a frame at the current protocol version.
    pub fn new(message: Message) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            message,
        }
    }

    /// Validates the protocol version and message-specific wire invariants.
    ///
    /// Sync validation is intentionally structural: it validates the response
    /// session, cursor shape, and each event's session and timestamp. Ordered
    /// event admission, hash continuity, lifecycle, and cursor-to-history
    /// equivalence remain the responsibility of the owning sync state.
    ///
    /// # Errors
    ///
    /// Returns a protocol error when the version is unsupported, a request
    /// identifier or pairing credential is invalid, an event timestamp is
    /// malformed, or a message-specific wire invariant fails. This method does
    /// not mutate the frame, so callers retain the original value after an error.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed DTO values.
    pub fn validate(&self) -> Result<(), Error> {
        if self.version != PROTOCOL_VERSION {
            return Err(protocol_err!(
                UnsupportedVersion {
                    version: self.version
                },
                format!("unsupported protocol version {}", self.version),
            ));
        }

        match &self.message {
            Message::ToolApprovalRequest(_)
            | Message::ToolApprovalList(_)
            | Message::ToolApprovalResolved(_)
            | Message::WorkspaceInspection(_)
            | Message::WorkspaceResult(_)
            | Message::WorkspaceArtifact(_) => workflow::validate_workflow_message(&self.message),
            Message::Event(event) => validate_event_timestamp(event),
            Message::CommandEvent(response) => validate_command_event(response),
            Message::ChatResponse(response) => validate_chat_response(response),
            Message::ChatResponseChunk(chunk) => validate_chat_response_chunk(chunk),
            Message::ExecutionResponse(response) => validate_execution_response(response),
            Message::Command(command) => validate_command(command),
            Message::Sync(response) => validate_sync_response(response),
            Message::SessionList(response) => {
                validate_request_id(response.request_id, "session list")
            }
            Message::ModelProfileList(response) => validate_model_profile_list(response),
            Message::Pairing(response) => response.validate_keys(),
            Message::Resume(request) => validate_request_id(request.request_id, "resume request"),
            Message::QueueAccepted(response) => validate_queue_accepted(response),
            Message::QueueSnapshot(response) => validate_queue_snapshot(response),
            Message::QueueItemDetail(response) => validate_queue_item_detail(response),
            Message::QueueChanged(response) => validate_queue_changed(response),
            Message::ResumeQueue(request) => {
                validate_request_id(request.request_id, "resume queue request")
            }
            Message::QueueSync(response) => validate_queue_sync(response),
            Message::Error { .. } => Ok(()),
        }
    }
}

fn validate_command(command: &Command) -> Result<(), Error> {
    let request_id = match command {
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
        | Command::EnqueueMessage { request_id, .. }
        | Command::EnqueueExecute { request_id, .. }
        | Command::ListQueue { request_id, .. }
        | Command::GetQueueItem { request_id, .. }
        | Command::MoveQueueItem { request_id, .. }
        | Command::MoveQueueItemRelative { request_id, .. }
        | Command::ReplaceQueueItem { request_id, .. }
        | Command::CancelQueueItem { request_id, .. } => *request_id,
        Command::Execute { request_id, .. } => *request_id,
        Command::Resume(request) => request.request_id,
        Command::ResumeQueue(request) => request.request_id,
    };
    validate_request_id(request_id, "command")?;
    workflow::validate_workflow_command(command)?;
    if let Command::ListSessions { page_sessions, .. } = command
        && *page_sessions == 0
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "list sessions page size must be positive"
        ));
    }
    if let Command::ListModelProfiles { session_id, .. }
    | Command::SelectModelProfile { session_id, .. }
    | Command::AddOpenRouterModelProfile { session_id, .. }
    | Command::AddModelProfile { session_id, .. } = command
        && *session_id == Id::nil()
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "model profile session id is invalid"
        ));
    }
    if let Command::SelectModelProfile { profile, .. } = command
        && !valid_model_profile_alias(profile)
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "model profile alias is invalid"
        ));
    }
    if let Command::AddOpenRouterModelProfile {
        profile,
        model,
        api_key,
        ..
    } = command
        && (!valid_model_profile_alias(profile)
            || model.is_empty()
            || model.len() > MAX_TEXT_RESOURCE_BYTES
            || !valid_model_profile_api_key(api_key.as_str()))
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "OpenRouter model profile is invalid"
        ));
    }
    if let Command::AddModelProfile {
        profile,
        configuration,
        api_key,
        ..
    } = command
        && (!valid_model_profile_alias(profile)
            || !valid_model_profile_configuration(configuration)
            || !valid_model_profile_api_key(api_key.as_str()))
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "model profile configuration is invalid"
        ));
    }
    if let Command::Execute {
        session_id,
        workspace,
        revision,
        program,
        arguments,
        directory,
        environment,
        timeout_ms,
        output_limit,
        ..
    } = command
    {
        let valid = *session_id != Id::nil()
            && !workspace.is_empty()
            && !revision.is_empty()
            && !program.is_empty()
            && arguments.len() <= MAX_EXECUTE_ARGUMENTS
            && environment.len() <= MAX_EXECUTE_ENVIRONMENT
            && *timeout_ms > 0
            && *timeout_ms <= MAX_EXECUTE_TIMEOUT_MS
            && *output_limit > 0
            && *output_limit <= MAX_EXECUTE_OUTPUT_BYTES
            && [workspace.as_str(), revision.as_str(), program.as_str()]
                .into_iter()
                .all(valid_execute_item)
            && arguments.iter().all(|value| valid_execute_item(value))
            && directory.as_deref().is_none_or(valid_execute_item)
            && environment.iter().all(|(key, value)| {
                !key.is_empty()
                    && !key.contains('=')
                    && valid_execute_item(key)
                    && valid_execute_item(value)
            });
        if !valid {
            return Err(protocol_err!(
                InvalidCorrelation,
                "execute command is invalid"
            ));
        }
    }

    if let Command::Pair { code, .. } = command {
        validate_pairing_code(code)?;
    }
    if let Command::EnqueueMessage {
        session_id,
        content,
        ..
    } = command
        && (*session_id == Id::nil()
            || content.is_empty()
            || content.len() > session::MAX_QUEUE_MESSAGE_BYTES)
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "enqueue message command is invalid"
        ));
    }
    if let Command::EnqueueExecute {
        session_id,
        workspace,
        revision,
        program,
        arguments,
        directory,
        environment,
        timeout_ms,
        output_limit,
        ..
    } = command
        && (*session_id == Id::nil()
            || !valid_queue_execute_fields(
                workspace,
                revision,
                program,
                arguments,
                directory.as_deref(),
                environment,
                *timeout_ms,
                *output_limit,
            ))
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "enqueue execute command is invalid"
        ));
    }
    if let Command::ListQueue {
        after, page_items, ..
    } = command
        && (*after == Some(Id::nil())
            || *page_items == 0
            || *page_items as usize > session::MAX_QUEUE_LIST_PAGE_ITEMS)
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "list queue command is invalid"
        ));
    }
    if let Command::GetQueueItem { item_id, .. } = command
        && *item_id == Id::nil()
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "get queue item command is invalid"
        ));
    }
    if let Command::MoveQueueItem {
        item_id,
        expected_queue_revision,
        expected_item_revision,
        position,
        ..
    } = command
        && (*item_id == Id::nil()
            || *expected_queue_revision == 0
            || *expected_item_revision == 0
            || *position == 0)
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "move queue item command is invalid"
        ));
    }
    if let Command::MoveQueueItemRelative {
        item_id,
        expected_queue_revision,
        expected_item_revision,
        anchor,
        ..
    } = command
        && (*item_id == Id::nil()
            || *expected_queue_revision == 0
            || *expected_item_revision == 0
            || matches!(anchor, WireQueueMoveAnchor::Before { item_id } | WireQueueMoveAnchor::After { item_id } if *item_id == Id::nil()))
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "relative move queue item command is invalid"
        ));
    }
    if let Command::ReplaceQueueItem {
        item_id,
        expected_queue_revision,
        expected_item_revision,
        payload,
        ..
    } = command
        && (*item_id == Id::nil()
            || *expected_queue_revision == 0
            || *expected_item_revision == 0
            || !valid_queue_item_payload(payload))
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "replace queue item command is invalid"
        ));
    }
    if let Command::CancelQueueItem {
        item_id,
        expected_queue_revision,
        expected_item_revision,
        ..
    } = command
        && (*item_id == Id::nil() || *expected_queue_revision == 0 || *expected_item_revision == 0)
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "cancel queue item command is invalid"
        ));
    }
    if let Command::ResumeQueue(request) = command
        && (request.page_items == 0
            || request.page_items as usize > session::MAX_QUEUE_CHANGE_PAGE_ITEMS)
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "resume queue command is invalid"
        ));
    }
    Ok(())
}

fn valid_queue_execute_item(value: &str) -> bool {
    !value.is_empty()
        && !value.contains('\0')
        && value.len() <= session::MAX_QUEUE_EXECUTE_ITEM_BYTES
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the validated wire shape exactly"
)]
fn valid_queue_execute_fields(
    workspace: &str,
    revision: &str,
    program: &str,
    arguments: &[String],
    directory: Option<&str>,
    environment: &BTreeMap<String, String>,
    timeout_ms: u64,
    output_limit: usize,
) -> bool {
    valid_queue_execute_item(workspace)
        && valid_queue_execute_item(revision)
        && valid_queue_execute_item(program)
        && arguments.len() <= session::MAX_QUEUE_EXECUTE_ARGUMENTS
        && environment.len() <= session::MAX_QUEUE_EXECUTE_ENVIRONMENT
        && timeout_ms > 0
        && timeout_ms <= session::MAX_QUEUE_EXECUTE_TIMEOUT_MS
        && output_limit > 0
        && output_limit <= session::MAX_QUEUE_EXECUTE_OUTPUT_BYTES
        && arguments
            .iter()
            .all(|value| valid_queue_execute_item(value))
        && directory.is_none_or(valid_queue_execute_item)
        && environment.iter().all(|(key, value)| {
            !key.contains('=') && valid_queue_execute_item(key) && valid_queue_execute_item(value)
        })
}

fn valid_queue_item_payload(payload: &WireQueueItemPayload) -> bool {
    match payload {
        WireQueueItemPayload::Message { content } => {
            !content.is_empty() && content.len() <= session::MAX_QUEUE_MESSAGE_BYTES
        }
        WireQueueItemPayload::Execute {
            workspace,
            revision,
            program,
            arguments,
            directory,
            environment,
            timeout_ms,
            output_limit,
        } => valid_queue_execute_fields(
            workspace,
            revision,
            program,
            arguments,
            directory.as_deref(),
            environment,
            *timeout_ms,
            *output_limit,
        ),
        WireQueueItemPayload::CreateCheckpoint { label } => {
            !label.is_empty() && label.len() <= session::MAX_QUEUE_CONTROL_TEXT_BYTES
        }
        WireQueueItemPayload::CompleteSession => true,
        WireQueueItemPayload::SelectModelProfile { profile } => {
            !profile.is_empty()
                && profile.len() <= session::MAX_QUEUE_CONTROL_TEXT_BYTES
                && profile.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'-' | b'_')
                })
        }
    }
}

fn validate_queue_item_summary(summary: &WireQueueItemSummary) -> Result<(), Error> {
    if summary.item_id == Id::nil()
        || summary.session_id == Id::nil()
        || summary.request_id == Id::nil()
        || summary.position == 0
        || summary.item_revision == 0
        || summary.queue_revision == 0
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "queue item summary is invalid"
        ));
    }
    Ok(())
}

fn validate_queue_accepted(response: &QueueAcceptedResponse) -> Result<(), Error> {
    if response.request_id == Some(Id::nil()) {
        return Err(protocol_err!(
            InvalidCorrelation,
            "queue accepted response request id is invalid"
        ));
    }
    validate_queue_item_summary(&response.item)
}

fn validate_queue_snapshot(response: &QueueSnapshotResponse) -> Result<(), Error> {
    validate_request_id(response.request_id, "queue snapshot")?;
    if response.queue_revision == 0 || response.items.len() > session::MAX_QUEUE_LIST_PAGE_ITEMS {
        return Err(protocol_err!(
            InvalidCorrelation,
            "queue snapshot is invalid"
        ));
    }
    response
        .items
        .iter()
        .try_for_each(validate_queue_item_summary)
}

fn validate_queue_item_detail(response: &QueueItemDetailResponse) -> Result<(), Error> {
    validate_request_id(response.request_id, "queue item detail")?;
    validate_queue_item_summary(&response.item)?;
    if !valid_queue_item_payload(&response.payload) || response.item.kind != response.payload.kind()
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "queue item detail is invalid"
        ));
    }
    Ok(())
}

fn validate_queue_changed(response: &QueueChangedResponse) -> Result<(), Error> {
    if response.request_id == Some(Id::nil()) || response.sequence == 0 {
        return Err(protocol_err!(
            InvalidCorrelation,
            "queue changed response is invalid"
        ));
    }
    validate_queue_item_summary(&response.item)
}

fn validate_queue_sync(response: &QueueSyncResponse) -> Result<(), Error> {
    validate_request_id(response.request_id, "queue sync")?;
    if response.changes.len() > session::MAX_QUEUE_CHANGE_PAGE_ITEMS
        || (response.snapshot_required && !response.changes.is_empty())
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "queue sync response is invalid"
        ));
    }
    for pair in response.changes.windows(2) {
        if let [previous, current] = pair
            && current.sequence <= previous.sequence
        {
            return Err(protocol_err!(
                InvalidCorrelation,
                "queue sync response is not ordered"
            ));
        }
    }
    response
        .changes
        .iter()
        .try_for_each(|change| validate_queue_item_summary(&change.item))
}

fn validate_sync_response(response: &SyncResponse) -> Result<(), Error> {
    if response.session_id == Id::nil() || response.cursor.next_sequence == 0 {
        return Err(protocol_err!(
            InvalidCorrelation,
            "sync response metadata is invalid"
        ));
    }
    response.events.iter().try_for_each(|event| {
        if event.session_id != response.session_id {
            return Err(protocol_err!(
                InvalidCorrelation,
                "sync response event belongs to another session"
            ));
        }
        validate_event_timestamp(event)
    })
}

fn validate_command_event(response: &CommandEventResponse) -> Result<(), Error> {
    validate_request_id(response.request_id, "command response")?;
    if response.session_id == Id::nil() || response.session_id != response.event.session_id {
        return Err(protocol_err!(
            InvalidCorrelation,
            "command response session does not match its event",
        ));
    }
    validate_event_timestamp(&response.event)
}

fn validate_model_profile_list(response: &ModelProfileListResponse) -> Result<(), Error> {
    validate_request_id(response.request_id, "model profile list")?;
    if response.session_id == Id::nil()
        || response
            .profiles
            .iter()
            .filter(|profile| profile.active)
            .count()
            > 1
        || response.profiles.iter().any(|profile| {
            !valid_model_profile_alias(&profile.alias)
                || profile.model.is_empty()
                || profile.model.len() > MAX_TEXT_RESOURCE_BYTES
        })
        || response
            .profiles
            .iter()
            .map(|profile| profile.alias.as_str())
            .collect::<BTreeSet<_>>()
            .len()
            != response.profiles.len()
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "model profile list is invalid"
        ));
    }
    Ok(())
}

fn valid_model_profile_alias(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_MODEL_PROFILE_ALIAS_BYTES
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn valid_model_profile_api_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_MODEL_PROFILE_API_KEY_BYTES
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

fn valid_model_profile_configuration(configuration: &ModelProfileConfiguration) -> bool {
    match configuration {
        ModelProfileConfiguration::OpenRouter { model } => valid_model_identifier(model),
        ModelProfileConfiguration::OpenAiCompatible { model, base_url } => {
            valid_model_identifier(model) && valid_openai_compatible_base_url(base_url)
        }
    }
}

fn valid_model_identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_TEXT_RESOURCE_BYTES
}

fn valid_openai_compatible_base_url(value: &str) -> bool {
    if value.len() > MAX_MODEL_PROFILE_BASE_URL_BYTES
        || !value.starts_with("https://")
        || value
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return false;
    }

    let Some(authority_and_path) = value.strip_prefix("https://") else {
        return false;
    };
    let Some((authority, path)) = authority_and_path
        .split_once('/')
        .or(Some((authority_and_path, "")))
    else {
        return false;
    };
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('?')
        || authority.contains('#')
        || path.contains('?')
        || path.contains('#')
        || authority
            .split_once(':')
            .map_or(authority, |(host, _)| host)
            .trim_end_matches('.')
            .eq_ignore_ascii_case("openrouter.ai")
    {
        return false;
    }

    let normalized_path = path.trim_end_matches('/');
    !normalized_path.eq_ignore_ascii_case("chat/completions")
        && !normalized_path
            .to_ascii_lowercase()
            .ends_with("/chat/completions")
}

fn validate_execution_response(response: &ExecutionResponse) -> Result<(), Error> {
    validate_request_id(response.request_id, "execution response")?;
    if response.session_id == Id::nil()
        || response.session_id != response.event.session_id
        || !matches!(response.event.payload, WireEventPayload::ExecutionResult {
            request_id, outcome, stdout_artifact, stderr_artifact, stdout_truncated, stderr_truncated, ..
        } if request_id == response.request_id
            && outcome == response.outcome
            && stdout_artifact == response.stdout_artifact
            && stderr_artifact == response.stderr_artifact
            && stdout_truncated == response.stdout_truncated
            && stderr_truncated == response.stderr_truncated)
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "execution response correlation is invalid"
        ));
    }
    validate_event_timestamp(&response.event)
}

fn valid_execute_item(value: &str) -> bool {
    !value.contains('\0') && value.len() <= MAX_EXECUTE_ITEM_BYTES
}

fn validate_request_id(request_id: Id, context: &str) -> Result<(), Error> {
    if request_id == Id::nil() {
        return Err(protocol_err!(
            InvalidCorrelation,
            format!("{context} request id is invalid"),
        ));
    }
    Ok(())
}

fn validate_pairing_code(code: &str) -> Result<(), Error> {
    if code.len() != PAIRING_CODE_LENGTH
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f' | b'A'..=b'F'))
    {
        return Err(protocol_err!(
            InvalidPairingCode,
            "pairing code must contain 64 hexadecimal characters"
        ));
    }
    Ok(())
}

fn validate_pairing_response(response: &PairingResponse) -> Result<(), Error> {
    if response.device_static_key.len() != NOISE_STATIC_KEY_LENGTH
        || response.master_static_key.len() != NOISE_STATIC_KEY_LENGTH
    {
        return Err(protocol_err!(
            InvalidPairingCredential,
            "pairing credential keys must contain 32 bytes"
        ));
    }
    Ok(())
}

fn validate_event_timestamp(event: &WireEvent) -> Result<(), Error> {
    event.occurred_at.to_timestamp()?;
    if let WireEventPayload::ToolApprovalDecision {
        approval_id,
        tool_call_id,
        tool_name,
        outcome,
    } = &event.payload
    {
        workflow::validate_approval_event(&workflow::ApprovalEventData {
            approval_id: *approval_id,
            tool_call_id: tool_call_id.clone(),
            tool_name: tool_name.clone(),
            outcome: *outcome,
        })?;
    }
    if let WireEventPayload::AssistantResponse {
        request_id,
        content,
    } = &event.payload
    {
        validate_request_id(*request_id, "assistant response event")?;
        validate_chat_response_content(content)?;
    }
    if let WireEventPayload::ExecutionResult { request_id, .. } = &event.payload {
        validate_request_id(*request_id, "execution result event")?;
    }
    if let WireEventPayload::ModelProfileSelected { profile } = &event.payload
        && !valid_model_profile_alias(profile)
    {
        return Err(protocol_err!(
            InvalidCorrelation,
            "model profile event is invalid"
        ));
    }
    Ok(())
}

fn validate_chat_response(response: &ChatResponse) -> Result<(), Error> {
    validate_chat_response_content(&response.content)?;
    validate_request_id(response.request_id, "chat response")?;
    if response.session_id == Id::nil() || response.session_id != response.user_event.session_id {
        return Err(protocol_err!(
            InvalidCorrelation,
            "chat response session does not match user event"
        ));
    }
    validate_event_timestamp(&response.user_event)
}

fn validate_chat_response_chunk(chunk: &ChatResponseChunk) -> Result<(), Error> {
    validate_request_id(chunk.request_id, "chat response chunk")?;
    if chunk.session_id == Id::nil() {
        return Err(protocol_err!(
            InvalidCorrelation,
            "chat response chunk session id is invalid"
        ));
    }
    if chunk.delta.is_empty() {
        return Err(protocol_err!(
            InvalidChatResponse,
            "chat response chunk delta is empty"
        ));
    }
    if chunk.delta.len() > MAX_CHAT_CHUNK_DELTA_BYTES {
        return Err(protocol_err!(
            InvalidChatResponse,
            "chat response chunk delta is too large"
        ));
    }
    Ok(())
}

fn validate_chat_response_content(content: &str) -> Result<(), Error> {
    if content.is_empty() {
        return Err(protocol_err!(
            InvalidChatResponse,
            "chat response content is empty"
        ));
    }
    if content.len() > MAX_CHAT_RESPONSE_CONTENT_BYTES {
        return Err(protocol_err!(
            InvalidChatResponse,
            "chat response content is too large"
        ));
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(crate = "serde")]
struct RawFrame {
    version: u16,
    message: Message,
}

impl<'de> Deserialize<'de> for Frame {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let frame = RawFrame::deserialize(deserializer)?;
        if frame.version != PROTOCOL_VERSION {
            return Err(serde::de::Error::custom(format!(
                "unsupported protocol version {}",
                frame.version
            )));
        }
        Ok(Self {
            version: frame.version,
            message: frame.message,
        })
    }
}

pub mod prelude;

pub mod re_exports;

mod workflow;
