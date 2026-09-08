#![expect(
    unused_imports,
    reason = "row conversions are selected by enabled database features"
)]
use crate::prelude::*;

use crate::{Error, ErrorKind};
use event_log::{EventHash, EventPayload, LogEvent};
use id_base::{CommandIdentity, EventId, Id, ProjectId, RequestId, SessionId};
use session::{
    QueueChange, QueueChangeSequence, QueueExecutePayload, QueueItemDetail, QueueItemId,
    QueueItemKind, QueueItemPayload, QueueItemState, QueueItemSummary, QueueLeaseFence,
    QueuePosition, QueueRevision, SessionStatus, SessionSummary,
};
use std::collections::BTreeMap;
use time_base::Timestamp;

#[derive(Debug)]
pub(crate) struct SessionSummaryRow {
    pub session_id: Vec<u8>,
    pub project_id: Vec<u8>,
    pub created_seconds: i64,
    pub created_nanos: i64,
    pub status: String,
}

pub(crate) fn row_to_session_summary(row: SessionSummaryRow) -> Result<SessionSummary, Error> {
    let session_id = session_id_from_bytes(&row.session_id)?;
    let project_id = project_id_from_bytes(&row.project_id)?;
    let created_at = timestamp_from_columns(row.created_seconds, row.created_nanos)?;
    let status = row.status.parse::<SessionStatus>().map_err(|error| {
        session_sqlite_err!(InvalidData, "persisted session status is invalid", error,)
    })?;
    Ok(SessionSummary::new(
        session_id, project_id, created_at, status,
    ))
}

#[derive(Debug)]
pub(crate) struct SessionEventRow {
    pub sequence: i64,
    pub event_id: Vec<u8>,
    pub occurred_seconds: i64,
    pub occurred_nanos: i64,
    pub previous_hash: Option<Vec<u8>>,
    pub event_hash: Vec<u8>,
    pub kind: String,
    pub body: String,
}

pub(crate) fn row_to_event(session_id: SessionId, row: SessionEventRow) -> Result<LogEvent, Error> {
    let sequence = row
        .sequence
        .try_into()
        .map_err(|error| session_sqlite_err!(InvalidData, "event sequence is negative", error,))?;
    let event_id = event_id_from_bytes(&row.event_id)?;
    let occurred_at = timestamp_from_columns(row.occurred_seconds, row.occurred_nanos)?;
    let previous_hash = row
        .previous_hash
        .as_deref()
        .map(EventHash::from_bytes)
        .transpose()
        .map_err(event_log_error)?;
    let hash = EventHash::from_bytes(&row.event_hash).map_err(event_log_error)?;
    let payload = EventPayload::from_storage(&row.kind, row.body).map_err(event_log_error)?;
    LogEvent::from_storage(
        session_id,
        sequence,
        event_id,
        occurred_at,
        previous_hash,
        hash,
        payload,
    )
    .map_err(event_log_error)
}

pub(crate) fn id_from_bytes(bytes: &[u8]) -> Result<Id, Error> {
    Id::from_slice(bytes)
        .map_err(|error| session_sqlite_err!(InvalidData, "identifier is not a UUID", error,))
}

pub(crate) fn event_id_from_bytes(bytes: &[u8]) -> Result<EventId, Error> {
    id_from_bytes(bytes).map(EventId::from_uuid)
}

pub(crate) fn project_id_from_bytes(bytes: &[u8]) -> Result<ProjectId, Error> {
    id_from_bytes(bytes).map(ProjectId::from_uuid)
}

pub(crate) fn session_id_from_bytes(bytes: &[u8]) -> Result<SessionId, Error> {
    id_from_bytes(bytes).map(SessionId::from_uuid)
}

pub(crate) fn timestamp_from_columns(seconds: i64, nanos: i64) -> Result<Timestamp, Error> {
    let nanos = u32::try_from(nanos).map_err(|error| {
        session_sqlite_err!(InvalidData, "timestamp nanoseconds are invalid", error,)
    })?;
    Timestamp::from_unix_timestamp(seconds)
        .and_then(|timestamp| timestamp.replace_nanosecond(nanos))
        .map_err(|error| session_sqlite_err!(InvalidData, "timestamp is invalid", error,))
}

pub(crate) fn event_log_error(error: event_log::Error) -> Error {
    session_sqlite_err!(InvalidData, "event log data is invalid", error,)
}

pub(crate) fn request_id_from_bytes(bytes: &[u8]) -> Result<RequestId, Error> {
    id_from_bytes(bytes).map(RequestId::from_uuid)
}

pub(crate) fn queue_item_id_from_bytes(bytes: &[u8]) -> Result<QueueItemId, Error> {
    id_from_bytes(bytes).map(QueueItemId::from_uuid)
}

pub(crate) fn command_identity_from_bytes(bytes: &[u8]) -> Result<CommandIdentity, Error> {
    let bytes: [u8; 32] = bytes.to_vec().try_into().map_err(|_bytes| {
        session_sqlite_err!(InvalidData, "command identity has invalid length")
    })?;
    Ok(CommandIdentity::from_bytes(bytes))
}

pub(crate) fn session_queue_error(error: session::Error) -> Error {
    session_sqlite_err!(InvalidData, "persisted queue data is invalid", error,)
}

/// The bounded projection columns shared by every queue item listing.
/// `queue_revision` is not stored per row; callers supply the queue-wide
/// revision current at read time.
#[derive(Debug)]
pub(crate) struct QueueItemSummaryRow {
    pub item_id: Vec<u8>,
    pub session_id: Vec<u8>,
    pub request_id: Vec<u8>,
    pub kind: String,
    pub state: String,
    pub position: i64,
    pub item_revision: i64,
    pub created_seconds: i64,
    pub created_nanos: i64,
    pub updated_seconds: i64,
    pub updated_nanos: i64,
    pub terminal_event_sequence: Option<i64>,
}

pub(crate) fn row_to_queue_item_summary(
    row: QueueItemSummaryRow,
    queue_revision: QueueRevision,
) -> Result<QueueItemSummary, Error> {
    let id = queue_item_id_from_bytes(&row.item_id)?;
    let session_id = session_id_from_bytes(&row.session_id)?;
    let request_id = request_id_from_bytes(&row.request_id)?;
    let kind = row
        .kind
        .parse::<QueueItemKind>()
        .map_err(session_queue_error)?;
    let state = row
        .state
        .parse::<QueueItemState>()
        .map_err(session_queue_error)?;
    let position = positive_u64(row.position, "queue item position")?;
    let position = QueuePosition::new(position).map_err(session_queue_error)?;
    let item_revision = positive_u64(row.item_revision, "queue item revision")?;
    let item_revision = QueueRevision::new(item_revision).map_err(session_queue_error)?;
    let created_at = timestamp_from_columns(row.created_seconds, row.created_nanos)?;
    let updated_at = timestamp_from_columns(row.updated_seconds, row.updated_nanos)?;
    let terminal_event_sequence = row
        .terminal_event_sequence
        .map(|sequence| positive_u64(sequence, "queue item terminal event sequence"))
        .transpose()?;
    Ok(QueueItemSummary::new(
        id,
        session_id,
        request_id,
        kind,
        state,
        position,
        item_revision,
        queue_revision,
        created_at,
        updated_at,
        terminal_event_sequence,
    ))
}

/// The payload columns of one queue item row.
#[derive(Debug)]
pub(crate) struct QueueItemPayloadRow {
    pub kind: String,
    pub message_content: Option<String>,
    pub execute_workspace: Option<String>,
    pub execute_revision: Option<String>,
    pub execute_program: Option<String>,
    pub execute_arguments: Option<String>,
    pub execute_directory: Option<String>,
    pub execute_environment: Option<String>,
    pub execute_timeout_ms: Option<i64>,
    pub execute_output_limit: Option<i64>,
    pub checkpoint_label: Option<String>,
    pub profile_name: Option<String>,
}

pub(crate) fn row_to_queue_item_payload(
    row: QueueItemPayloadRow,
) -> Result<QueueItemPayload, Error> {
    match row
        .kind
        .parse::<QueueItemKind>()
        .map_err(session_queue_error)?
    {
        QueueItemKind::Message => {
            let content = row.message_content.ok_or_else(|| {
                session_sqlite_err!(InvalidData, "queued message row is missing its content")
            })?;
            QueueItemPayload::message(content).map_err(session_queue_error)
        }
        QueueItemKind::Execute => {
            let missing = || {
                session_sqlite_err!(
                    InvalidData,
                    "queued execute row is missing a required field"
                )
            };
            let workspace = row.execute_workspace.ok_or_else(missing)?;
            let revision = row.execute_revision.ok_or_else(missing)?;
            let program = row.execute_program.ok_or_else(missing)?;
            let arguments: Vec<String> = serde_json::from_str(
                &row.execute_arguments.ok_or_else(missing)?,
            )
            .map_err(|error| {
                session_sqlite_err!(InvalidData, "queued execute arguments are invalid", error,)
            })?;
            let environment: BTreeMap<String, String> = serde_json::from_str(
                &row.execute_environment.ok_or_else(missing)?,
            )
            .map_err(|error| {
                session_sqlite_err!(InvalidData, "queued execute environment is invalid", error,)
            })?;
            let timeout_ms = row.execute_timeout_ms.ok_or_else(missing)?;
            let timeout_ms = u64::try_from(timeout_ms).map_err(|error| {
                session_sqlite_err!(InvalidData, "queued execute timeout is invalid", error,)
            })?;
            let output_limit = row.execute_output_limit.ok_or_else(missing)?;
            let output_limit = usize::try_from(output_limit).map_err(|error| {
                session_sqlite_err!(InvalidData, "queued execute output limit is invalid", error,)
            })?;
            let payload = QueueExecutePayload::try_new(
                workspace,
                revision,
                program,
                arguments,
                row.execute_directory,
                environment,
                timeout_ms,
                output_limit,
            )
            .map_err(session_queue_error)?;
            Ok(QueueItemPayload::Execute(payload))
        }
        QueueItemKind::CreateCheckpoint => {
            QueueItemPayload::create_checkpoint(row.checkpoint_label.ok_or_else(|| {
                session_sqlite_err!(InvalidData, "queued checkpoint row is missing its label")
            })?)
            .map_err(session_queue_error)
        }
        QueueItemKind::CompleteSession => Ok(QueueItemPayload::complete_session()),
        QueueItemKind::SelectModelProfile => {
            QueueItemPayload::select_model_profile(row.profile_name.ok_or_else(|| {
                session_sqlite_err!(InvalidData, "queued profile row is missing its name")
            })?)
            .map_err(session_queue_error)
        }
    }
}

/// Encodes a validated argument list for storage. Arguments never contain a
/// NUL byte (enforced by [`QueueExecutePayload::try_new`]), so this JSON
/// encoding round-trips exactly.
pub(crate) fn encode_queue_arguments(arguments: &[String]) -> Result<String, Error> {
    serde_json::to_string(arguments).map_err(|error| {
        session_sqlite_err!(InvalidData, "queue arguments could not be encoded", error,)
    })
}

/// Encodes a validated environment map for storage.
pub(crate) fn encode_queue_environment(
    environment: &BTreeMap<String, String>,
) -> Result<String, Error> {
    serde_json::to_string(environment).map_err(|error| {
        session_sqlite_err!(InvalidData, "queue environment could not be encoded", error,)
    })
}

/// One durable queue change row, sufficient to reconstruct the
/// [`QueueChange`] it recorded without joining back to `queue_items`.
#[derive(Debug)]
pub(crate) struct QueueChangeRow {
    pub change_sequence: i64,
    pub item_id: Vec<u8>,
    pub session_id: Vec<u8>,
    pub request_id: Vec<u8>,
    pub kind: String,
    pub state: String,
    pub position: i64,
    pub item_revision: i64,
    pub queue_revision: i64,
    pub created_seconds: i64,
    pub created_nanos: i64,
    pub updated_seconds: i64,
    pub updated_nanos: i64,
    pub terminal_event_sequence: Option<i64>,
}

pub(crate) fn row_to_queue_change(row: QueueChangeRow) -> Result<QueueChange, Error> {
    let sequence = positive_u64(row.change_sequence, "queue change sequence")?;
    let sequence = QueueChangeSequence::new(sequence);
    let queue_revision = positive_u64(row.queue_revision, "queue change queue revision")?;
    let queue_revision = QueueRevision::new(queue_revision).map_err(session_queue_error)?;
    let summary = row_to_queue_item_summary(
        QueueItemSummaryRow {
            item_id: row.item_id,
            session_id: row.session_id,
            request_id: row.request_id,
            kind: row.kind,
            state: row.state,
            position: row.position,
            item_revision: row.item_revision,
            created_seconds: row.created_seconds,
            created_nanos: row.created_nanos,
            updated_seconds: row.updated_seconds,
            updated_nanos: row.updated_nanos,
            terminal_event_sequence: row.terminal_event_sequence,
        },
        queue_revision,
    )?;
    Ok(QueueChange::new(sequence, summary))
}

pub(crate) fn positive_u64(value: i64, description: &'static str) -> Result<u64, Error> {
    let value = u64::try_from(value)
        .map_err(|error| session_sqlite_err!(InvalidData, description, error,))?;
    if value == 0 {
        return Err(session_sqlite_err!(InvalidData, description));
    }
    Ok(value)
}

pub(crate) fn queue_lease_fence_from_i64(value: i64) -> Result<QueueLeaseFence, Error> {
    let value = positive_u64(value, "queue lease fence")?;
    QueueLeaseFence::new(value).map_err(session_queue_error)
}

/// Every column of one `queue_items` row, used wherever an operation needs
/// both the item's identity/payload and its claim state in one query.
#[derive(Debug)]
pub(crate) struct QueueItemFullRow {
    pub item_id: Vec<u8>,
    pub session_id: Vec<u8>,
    pub request_id: Vec<u8>,
    pub command_identity: Vec<u8>,
    pub kind: String,
    pub message_content: Option<String>,
    pub execute_workspace: Option<String>,
    pub execute_revision: Option<String>,
    pub execute_program: Option<String>,
    pub execute_arguments: Option<String>,
    pub execute_directory: Option<String>,
    pub execute_environment: Option<String>,
    pub execute_timeout_ms: Option<i64>,
    pub execute_output_limit: Option<i64>,
    pub checkpoint_label: Option<String>,
    pub profile_name: Option<String>,
    pub position: i64,
    pub state: String,
    pub item_revision: i64,
    pub created_seconds: i64,
    pub created_nanos: i64,
    pub updated_seconds: i64,
    pub updated_nanos: i64,
    pub lease_fence: Option<i64>,
    pub terminal_event_sequence: Option<i64>,
}

impl QueueItemFullRow {
    fn summary_row(&self) -> QueueItemSummaryRow {
        QueueItemSummaryRow {
            item_id: self.item_id.clone(),
            session_id: self.session_id.clone(),
            request_id: self.request_id.clone(),
            kind: self.kind.clone(),
            state: self.state.clone(),
            position: self.position,
            item_revision: self.item_revision,
            created_seconds: self.created_seconds,
            created_nanos: self.created_nanos,
            updated_seconds: self.updated_seconds,
            updated_nanos: self.updated_nanos,
            terminal_event_sequence: self.terminal_event_sequence,
        }
    }

    fn payload_row(&self) -> QueueItemPayloadRow {
        QueueItemPayloadRow {
            kind: self.kind.clone(),
            message_content: self.message_content.clone(),
            execute_workspace: self.execute_workspace.clone(),
            execute_revision: self.execute_revision.clone(),
            execute_program: self.execute_program.clone(),
            execute_arguments: self.execute_arguments.clone(),
            execute_directory: self.execute_directory.clone(),
            execute_environment: self.execute_environment.clone(),
            execute_timeout_ms: self.execute_timeout_ms,
            execute_output_limit: self.execute_output_limit,
            checkpoint_label: self.checkpoint_label.clone(),
            profile_name: self.profile_name.clone(),
        }
    }

    pub(crate) fn state(&self) -> Result<QueueItemState, Error> {
        self.state
            .parse::<QueueItemState>()
            .map_err(session_queue_error)
    }

    pub(crate) fn lease_fence(&self) -> Result<Option<QueueLeaseFence>, Error> {
        self.lease_fence.map(queue_lease_fence_from_i64).transpose()
    }
}

pub(crate) fn queue_item_detail_from_full_row(
    row: &QueueItemFullRow,
    queue_revision: QueueRevision,
) -> Result<QueueItemDetail, Error> {
    let summary = row_to_queue_item_summary(row.summary_row(), queue_revision)?;
    let payload = row_to_queue_item_payload(row.payload_row())?;
    QueueItemDetail::new(summary, payload).map_err(session_queue_error)
}
