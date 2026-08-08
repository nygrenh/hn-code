#![forbid(unsafe_code)]

use id_base::Id;
use integrity_base::{
    Digest,
    sha2::{Digest as Sha2Digest, Sha256},
};
use json_base::serde_json;
use serde_base::serde::{Deserialize, Deserializer, Serialize, Serializer};
use time_base::Timestamp;

pub const PROTOCOL_VERSION: u16 = 1;

error_base::define_error!(
    Error,
    ErrorKind,
    protocol_err {
        InvalidTimestamp,
        UnsupportedVersion { version: u16 },
    }
);

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde")]
pub struct WireTimestamp {
    pub seconds: i64,
    pub nanoseconds: u32,
}

impl WireTimestamp {
    pub fn from_timestamp(timestamp: Timestamp) -> Self {
        Self {
            seconds: timestamp.unix_timestamp(),
            nanoseconds: timestamp.nanosecond(),
        }
    }

    pub fn to_timestamp(self) -> Result<Timestamp, Error> {
        Timestamp::from_unix_timestamp(self.seconds)
            .and_then(|timestamp| timestamp.replace_nanosecond(self.nanoseconds))
            .map_err(|error| protocol_err!(InvalidTimestamp, "wire timestamp is invalid", error,))
    }
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde")]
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
    SessionStarted,
    Message {
        content: String,
    },
    Checkpoint {
        label: String,
    },
    SessionCompleted,
    Unknown {
        event_type: String,
        /// The exact JSON bytes of the unknown event's `data` value.
        data: String,
    },
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde", tag = "type", content = "data")]
enum KnownWireEventPayload {
    SessionStarted,
    Message { content: String },
    Checkpoint { label: String },
    SessionCompleted,
}

impl Serialize for WireEventPayload {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::SessionStarted => KnownWireEventPayload::SessionStarted.serialize(serializer),
            Self::Message { content } => KnownWireEventPayload::Message {
                content: content.clone(),
            }
            .serialize(serializer),
            Self::Checkpoint { label } => KnownWireEventPayload::Checkpoint {
                label: label.clone(),
            }
            .serialize(serializer),
            Self::SessionCompleted => KnownWireEventPayload::SessionCompleted.serialize(serializer),
            Self::Unknown { event_type, data } => {
                use serde_base::serde::ser::SerializeStruct;

                let raw_data = serde_json::value::RawValue::from_string(data.clone())
                    .map_err(serde_base::serde::ser::Error::custom)?;
                let mut payload = serializer.serialize_struct("WireEventPayload", 2)?;
                payload.serialize_field("type", event_type)?;
                payload.serialize_field("data", &raw_data)?;
                payload.end()
            }
        }
    }
}

#[derive(serde_base::serde::Deserialize)]
#[serde(crate = "serde_base::serde")]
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
            "SessionStarted" | "Message" | "Checkpoint" | "SessionCompleted" => {
                let data = payload.data;
                match event_type.as_str() {
                    "SessionStarted" => Ok(Self::SessionStarted),
                    "Message" => Ok(Self::Message {
                        content: decode_payload_string(
                            data.map(|data| data.get().to_owned()),
                            "Message",
                            serde_base::serde::de::Error::custom,
                        )?,
                    }),
                    "Checkpoint" => Ok(Self::Checkpoint {
                        label: decode_payload_string(
                            data.map(|data| data.get().to_owned()),
                            "Checkpoint",
                            serde_base::serde::de::Error::custom,
                        )?,
                    }),
                    "SessionCompleted" => Ok(Self::SessionCompleted),
                    _ => unreachable!(),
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
        _ => Err(error(format!(
            "unsupported string event payload: {event_type}"
        ))),
    }
}

#[derive(serde_base::serde::Deserialize)]
#[serde(crate = "serde_base::serde")]
struct MessagePayload {
    content: String,
}

#[derive(serde_base::serde::Deserialize)]
#[serde(crate = "serde_base::serde")]
struct CheckpointPayload {
    label: String,
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde")]
pub enum Command {
    Pair {
        request_id: Id,
        code: String,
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
    Resume(ResumeRequest),
}

/// Stable identity of a command's effect, excluding its retry request ID.
pub type CommandIdentity = Digest;

impl Command {
    pub fn identity(&self) -> CommandIdentity {
        let mut bytes = Vec::with_capacity(64);
        bytes.extend_from_slice(b"tau:command-identity:v1");
        match self {
            Self::Pair { code, .. } => {
                put_identity_tag(&mut bytes, b"pair");
                put_identity_string(&mut bytes, code);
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
        }
        Sha256::digest(bytes).into()
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn identity_excludes_request_id_but_includes_command_payload() {
        let session_id = Id::new_v4();
        let first = Command::AppendMessage {
            request_id: Id::new_v4(),
            session_id,
            content: "same".into(),
        };
        let retry = Command::AppendMessage {
            request_id: Id::new_v4(),
            session_id,
            content: "same".into(),
        };
        let different = Command::AppendMessage {
            request_id: retry_request_id(&retry),
            session_id,
            content: "different".into(),
        };
        assert_eq!(first.identity(), retry.identity());
        assert_ne!(first.identity(), different.identity());
    }

    fn retry_request_id(command: &Command) -> Id {
        match command {
            Command::AppendMessage { request_id, .. } => *request_id,
            _ => unreachable!(),
        }
    }
}

fn put_identity_tag(output: &mut Vec<u8>, tag: &[u8]) {
    put_identity_string(
        output,
        std::str::from_utf8(tag).expect("static identity tag is UTF-8"),
    );
}

fn put_identity_id(output: &mut Vec<u8>, id: Id) {
    output.extend_from_slice(id.as_bytes());
}

fn put_identity_string(output: &mut Vec<u8>, value: &str) {
    output.extend_from_slice(&(value.len() as u64).to_le_bytes());
    output.extend_from_slice(value.as_bytes());
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde")]
pub struct ResumeRequest {
    pub request_id: Id,
    pub session_id: Id,
    pub cursor: Cursor,
}

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde")]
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

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde")]
pub struct SyncResponse {
    pub session_id: Id,
    pub events: Vec<WireEvent>,
    pub cursor: Cursor,
    pub complete: bool,
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde")]
pub struct PairingResponse {
    pub request_id: Id,
    pub device_static_key: Vec<u8>,
    pub master_static_key: Vec<u8>,
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde")]
pub enum Message {
    Command(Command),
    Pairing(PairingResponse),
    Event(WireEvent),
    Resume(ResumeRequest),
    Sync(SyncResponse),
    Error {
        request_id: Option<Id>,
        message: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize)]
#[serde(crate = "serde_base::serde")]
pub struct Frame {
    pub version: u16,
    pub message: Message,
}

impl Frame {
    pub fn new(message: Message) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            message,
        }
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.version == PROTOCOL_VERSION {
            Ok(())
        } else {
            Err(protocol_err!(
                UnsupportedVersion {
                    version: self.version
                },
                format!("unsupported protocol version {}", self.version),
            ))
        }
    }
}

#[derive(serde_base::serde::Deserialize)]
#[serde(crate = "serde_base::serde")]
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
            return Err(serde_base::serde::de::Error::custom(format!(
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

pub mod prelude {
    pub use crate::{
        Command, Cursor, Error, ErrorKind, Frame, Message, PROTOCOL_VERSION, PairingResponse,
        ResumeRequest, SyncResponse, WireEvent, WireEventPayload, WireTimestamp,
    };
}

pub mod re_exports {
    pub use id_base::Id;
    pub use serde_base::serde;
    pub use serde_base::{Deserialize, Serialize};
    pub use time_base::Timestamp;
}
