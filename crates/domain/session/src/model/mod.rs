use crate::{Error, ErrorKind};
use domain::ProjectId;
use event_log::{EventLog, EventPayload};
use id_base::Id;
use time_base::Timestamp;

pub type SessionId = Id;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionStatus {
    Active,
    Completed,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Completed => "completed",
        }
    }
}

impl std::str::FromStr for SessionStatus {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "active" => Ok(Self::Active),
            "completed" => Ok(Self::Completed),
            _ => Err(session_err!(
                InvalidLifecycle,
                format!("unknown session status: {value}"),
            )),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    pub sequence: u64,
    pub label: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSnapshot {
    pub id: SessionId,
    pub project_id: ProjectId,
    pub created_at: Timestamp,
    pub status: SessionStatus,
    pub event_count: usize,
    pub last_sequence: u64,
    pub messages: Vec<String>,
    pub checkpoints: Vec<Checkpoint>,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub(crate) id: SessionId,
    pub(crate) project_id: ProjectId,
    pub(crate) created_at: Timestamp,
    pub(crate) status: SessionStatus,
    pub(crate) log: EventLog,
    pub(crate) messages: Vec<String>,
    pub(crate) checkpoints: Vec<Checkpoint>,
}

#[derive(Clone, Debug)]
pub struct EventInput {
    pub event_id: Id,
    pub occurred_at: Timestamp,
    pub payload: EventPayload,
}

impl EventInput {
    pub fn new(occurred_at: Timestamp, payload: EventPayload) -> Self {
        Self {
            event_id: Id::new_v4(),
            occurred_at,
            payload,
        }
    }
}
