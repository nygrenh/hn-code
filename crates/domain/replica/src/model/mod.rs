use base::BoxFuture;
use event_log::{EventLog, LogEvent};
use id_base::Id;

pub trait ReplicaStore: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    fn load<'a>(&'a self, session_id: Id) -> BoxFuture<'a, Result<Vec<LogEvent>, Self::Error>>;

    fn append<'a>(
        &'a self,
        session_id: Id,
        events: Vec<LogEvent>,
    ) -> BoxFuture<'a, Result<(), Self::Error>>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplicaStatus {
    Active,
    Completed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    pub sequence: u64,
    pub label: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplicaSnapshot {
    pub session_id: Id,
    pub status: ReplicaStatus,
    pub event_count: usize,
    pub last_sequence: u64,
    pub messages: Vec<String>,
    pub checkpoints: Vec<Checkpoint>,
}

#[derive(Clone, Debug)]
pub struct Replica {
    pub(crate) session_id: Id,
    pub(crate) log: EventLog,
    pub(crate) status: ReplicaStatus,
    pub(crate) messages: Vec<String>,
    pub(crate) checkpoints: Vec<Checkpoint>,
}
