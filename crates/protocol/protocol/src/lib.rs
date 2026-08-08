#![forbid(unsafe_code)]

use id_base::Id;
use time_base::Timestamp;

pub const PROTOCOL_VERSION: u16 = 1;

error_base::define_error!(Error, ErrorKind { InvalidTimestamp });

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
            .map_err(|error| {
                Error::new_with_source(
                    ErrorKind::InvalidTimestamp,
                    "wire timestamp is invalid",
                    Some(Box::new(error)),
                )
            })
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

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde", tag = "type", content = "data")]
pub enum WireEventPayload {
    SessionStarted,
    Message { content: String },
    Checkpoint { label: String },
    SessionCompleted,
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
#[serde(crate = "serde_base::serde")]
pub enum Command {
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
pub enum Message {
    Command(Command),
    Event(WireEvent),
    Resume(ResumeRequest),
    Sync(SyncResponse),
    Error {
        request_id: Option<Id>,
        message: String,
    },
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde_base::serde::Serialize, serde_base::serde::Deserialize,
)]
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
}

pub mod prelude {
    pub use crate::{
        Command, Cursor, Error, ErrorKind, Frame, Message, PROTOCOL_VERSION, ResumeRequest,
        SyncResponse, WireEvent, WireEventPayload, WireTimestamp,
    };
}

pub mod re_exports {
    pub use id_base::Id;
    pub use serde_base::re_exports::*;
    pub use time_base::Timestamp;
}
