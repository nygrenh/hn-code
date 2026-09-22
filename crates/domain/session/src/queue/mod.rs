//! Queue domain vocabulary and the [`QueueRepository`] persistence port.
//!
//! The command queue is a separate operational projection from the immutable
//! session event log: queue items are mutable, frequently changing, and
//! bounded, while [`crate::SessionRepository`] remains the durable home for
//! session history. A terminal queue outcome still yields the existing
//! session event; the queue item links to it by `terminal_event_sequence`
//! rather than duplicating its content.
use crate::prelude::*;
use base::BoxFuture;
use std::collections::BTreeMap;
use time_base::Timestamp;

/// The largest bounded queue listing page an implementation may materialize.
pub const MAX_QUEUE_LIST_PAGE_ITEMS: usize = 128;
/// Maximum number of waiting queue items retained at once.
pub const MAX_QUEUE_WAITING_ITEMS: usize = 1024;
/// Maximum aggregate UTF-8 payload bytes retained by waiting queue items.
pub const MAX_QUEUE_WAITING_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;

/// The largest bounded queue change-feed page an implementation may
/// materialize for [`QueueRepository::changes_after`].
pub const MAX_QUEUE_CHANGE_PAGE_ITEMS: usize = 128;

/// The largest allowed byte length of a queued message payload.
pub const MAX_QUEUE_MESSAGE_BYTES: usize = 256 * 1024;

/// The largest allowed checkpoint label or model-profile alias in a queued
/// payload.
pub const MAX_QUEUE_CONTROL_TEXT_BYTES: usize = 128;

/// The largest allowed argument count of a queued execution payload.
pub const MAX_QUEUE_EXECUTE_ARGUMENTS: usize = 128;

/// The largest allowed environment-variable count of a queued execution
/// payload.
pub const MAX_QUEUE_EXECUTE_ENVIRONMENT: usize = 64;

/// The largest allowed byte length of any single execution field (workspace,
/// revision, program, one argument, the working directory, or one
/// environment key/value).
pub const MAX_QUEUE_EXECUTE_ITEM_BYTES: usize = 4096;

/// The largest allowed captured-output byte budget for a queued execution.
pub const MAX_QUEUE_EXECUTE_OUTPUT_BYTES: usize = 1024 * 1024;

/// The largest allowed timeout, in milliseconds, for a queued execution.
pub const MAX_QUEUE_EXECUTE_TIMEOUT_MS: u64 = 5 * 60 * 1000;

/// Identifies one queue item, stable across its full lifecycle.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct QueueItemId(id_base::Id);

impl QueueItemId {
    /// Creates a fresh queue item identifier using operating-system entropy.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Entropy`] with the identifier-generation failure
    /// as its source when secure randomness is unavailable. No identifier is
    /// returned on error.
    ///
    /// # Panics
    ///
    /// This method does not panic when entropy is unavailable.
    pub fn new() -> Result<Self, Error> {
        id_base::Id::new_v4()
            .map(Self)
            .map_err(|error| session_err!(Entropy, "failed to generate queue item id", error))
    }

    /// Wraps a raw identifier at an explicit protocol or persistence
    /// boundary.
    pub const fn from_uuid(value: id_base::Id) -> Self {
        Self(value)
    }

    /// Returns the raw identifier for a protocol or persistence boundary.
    pub const fn into_uuid(self) -> id_base::Id {
        self.0
    }

    /// Borrows the raw identifier bytes in network order.
    pub const fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }
}

impl std::fmt::Display for QueueItemId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::fmt::Debug for QueueItemId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_tuple("QueueItemId").field(&self.0).finish()
    }
}

/// A monotonically increasing revision, either of one queue item or of the
/// whole queue. Revisions start at one; zero is never a valid revision.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct QueueRevision(u64);

impl QueueRevision {
    /// The revision of a freshly created item, or the freshly created queue.
    pub const INITIAL: Self = Self(1);

    /// Creates a revision from an already-known positive value.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] when `value` is zero. This is a
    /// pure in-memory check and performs no I/O.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input value.
    pub fn new(value: u64) -> Result<Self, Error> {
        if value == 0 {
            return Err(session_err!(
                InvalidQueue,
                "queue revision must be positive"
            ));
        }
        Ok(Self(value))
    }

    /// Returns the next revision.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] if the revision counter has
    /// overflowed `u64`. This is a pure in-memory check.
    ///
    /// # Panics
    ///
    /// This method does not panic; overflow is reported as an error.
    pub fn next(self) -> Result<Self, Error> {
        match self.0.checked_add(1) {
            Some(value) => Ok(Self(value)),
            None => Err(session_err!(InvalidQueue, "queue revision overflowed")),
        }
    }

    /// Returns the raw revision value.
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// A stable ordering key for a queue item, monotonically assigned in
/// insertion order. The total queue order is `(position, item_id)`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct QueuePosition(u64);

impl QueuePosition {
    /// The position assigned to the first item ever enqueued.
    pub const INITIAL: Self = Self(1);

    /// Creates a position from an already-known positive value.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] when `value` is zero. This is a
    /// pure in-memory check and performs no I/O.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input value.
    pub fn new(value: u64) -> Result<Self, Error> {
        if value == 0 {
            return Err(session_err!(
                InvalidQueue,
                "queue position must be positive"
            ));
        }
        Ok(Self(value))
    }

    /// Returns the next position.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] if the position counter has
    /// overflowed `u64`. This is a pure in-memory check.
    ///
    /// # Panics
    ///
    /// This method does not panic; overflow is reported as an error.
    pub fn next(self) -> Result<Self, Error> {
        match self.0.checked_add(1) {
            Some(value) => Ok(Self(value)),
            None => Err(session_err!(InvalidQueue, "queue position overflowed")),
        }
    }

    /// Returns the raw position value.
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// A monotonically increasing cursor into the bounded queue change feed.
/// Sequences start at one; zero means "before the first change."
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct QueueChangeSequence(u64);

impl QueueChangeSequence {
    /// The cursor value meaning "no changes observed yet."
    pub const START: Self = Self(0);

    /// Creates a change sequence from an already-known value. Zero is valid
    /// only as [`Self::START`], represented by the same constructor.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the next change sequence.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] if the sequence counter has
    /// overflowed `u64`. This is a pure in-memory check.
    ///
    /// # Panics
    ///
    /// This method does not panic; overflow is reported as an error.
    pub fn next(self) -> Result<Self, Error> {
        match self.0.checked_add(1) {
            Some(value) => Ok(Self(value)),
            None => Err(session_err!(
                InvalidQueue,
                "queue change sequence overflowed"
            )),
        }
    }

    /// Returns the raw sequence value.
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// A fence assigned to a claim, invalidating any earlier lease on the same
/// item once a newer claim exists.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct QueueLeaseFence(u64);

impl QueueLeaseFence {
    /// Creates a lease fence from an already-known positive value.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] when `value` is zero.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input value.
    pub fn new(value: u64) -> Result<Self, Error> {
        if value == 0 {
            return Err(session_err!(
                InvalidQueue,
                "queue lease fence must be positive"
            ));
        }
        Ok(Self(value))
    }

    /// Returns the next fence value.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] if the fence counter has
    /// overflowed `u64`.
    ///
    /// # Panics
    ///
    /// This method does not panic; overflow is reported as an error.
    pub fn next(self) -> Result<Self, Error> {
        match self.0.checked_add(1) {
            Some(value) => Ok(Self(value)),
            None => Err(session_err!(InvalidQueue, "queue lease fence overflowed")),
        }
    }

    /// Returns the raw fence value.
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// Identifies the single worker process/instance holding a claim.
///
/// Only one worker is active at a time in v1, but the identifier lets a
/// restarted worker distinguish its own claims from a predecessor's when
/// recovering after a crash.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct QueueWorkerId(String);

/// The largest allowed byte length of a worker identifier.
const MAX_QUEUE_WORKER_ID_BYTES: usize = 256;

impl QueueWorkerId {
    /// Creates a worker identifier after checking its bounds.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] when `value` is empty or exceeds
    /// [`MAX_QUEUE_WORKER_ID_BYTES`]. This is a pure in-memory check.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input string.
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        let value = value.into();
        if value.is_empty() || value.len() > MAX_QUEUE_WORKER_ID_BYTES {
            return Err(session_err!(InvalidQueue, "queue worker id is invalid"));
        }
        Ok(Self(value))
    }

    /// Borrows the worker identifier text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A durable lease proving ownership of the queue worker slot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueWorkerLease {
    worker_id: QueueWorkerId,
    fence: QueueLeaseFence,
    lease_until: Timestamp,
}

impl QueueWorkerLease {
    /// Creates a lease from persisted, validated values.
    pub const fn new(
        worker_id: QueueWorkerId,
        fence: QueueLeaseFence,
        lease_until: Timestamp,
    ) -> Self {
        Self {
            worker_id,
            fence,
            lease_until,
        }
    }

    pub fn worker_id(&self) -> &QueueWorkerId {
        &self.worker_id
    }

    pub const fn fence(&self) -> QueueLeaseFence {
        self.fence
    }

    pub const fn lease_until(&self) -> Timestamp {
        self.lease_until
    }
}

/// The kind of work a queue item performs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueItemKind {
    /// The item produces an assistant response for a message.
    Message,
    /// The item runs a validated argv execution request.
    Execute,
    /// The item creates a named checkpoint.
    CreateCheckpoint,
    /// The item completes the session.
    CompleteSession,
    /// The item selects the session's model profile.
    SelectModelProfile,
}

impl QueueItemKind {
    /// Returns the stable lowercase storage spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Execute => "execute",
            Self::CreateCheckpoint => "create_checkpoint",
            Self::CompleteSession => "complete_session",
            Self::SelectModelProfile => "select_model_profile",
        }
    }
}

impl std::fmt::Display for QueueItemKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::str::FromStr for QueueItemKind {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "message" => Ok(Self::Message),
            "execute" => Ok(Self::Execute),
            "create_checkpoint" => Ok(Self::CreateCheckpoint),
            "complete_session" => Ok(Self::CompleteSession),
            "select_model_profile" => Ok(Self::SelectModelProfile),
            _ => Err(session_err!(
                InvalidQueue,
                format!("unknown queue item kind: {value}"),
            )),
        }
    }
}

/// The lifecycle state of a queue item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueItemState {
    /// Waiting to be claimed. The only editable state.
    Queued,
    /// Claimed by the single worker and currently executing.
    Running,
    /// Completed with a durable successful terminal event.
    Succeeded,
    /// Completed with a durable failure terminal event.
    Failed,
    /// Cancelled before it was ever claimed.
    Cancelled,
    /// A claim expired mid-execution and the effect could not be ruled out;
    /// this item is never retried automatically.
    Unknown,
}

impl QueueItemState {
    /// Returns the stable lowercase storage spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }

    /// Reports whether this state accepts no further transition.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Unknown
        )
    }

    /// Validates and returns the transition from this state to `target`.
    ///
    /// Allowed transitions are `queued -> running`, `running -> {succeeded,
    /// failed, unknown}`, and `queued -> cancelled`. Every other pair,
    /// including any transition out of a terminal state or a self-transition,
    /// is rejected. A running item can neither be moved, replaced, nor
    /// cancelled; only [`Self::Queued`] is editable.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] for any transition not listed
    /// above. This is a pure in-memory check.
    ///
    /// # Panics
    ///
    /// This method does not panic for any state pair.
    pub fn transition(self, target: Self) -> Result<Self, Error> {
        match (self, target) {
            (Self::Queued, Self::Running)
            | (Self::Running, Self::Succeeded)
            | (Self::Running, Self::Failed)
            | (Self::Running, Self::Unknown)
            | (Self::Queued, Self::Cancelled) => Ok(target),
            _ => Err(session_err!(
                InvalidQueue,
                "invalid queue item state transition",
            )),
        }
    }
}

impl std::fmt::Display for QueueItemState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::str::FromStr for QueueItemState {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "unknown" => Ok(Self::Unknown),
            _ => Err(session_err!(
                InvalidQueue,
                format!("unknown queue item state: {value}"),
            )),
        }
    }
}

/// A validated argv execution payload. Mirrors the bounds enforced on
/// `Command::Execute` at the protocol boundary; carries no secrets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueExecutePayload {
    workspace: String,
    revision: String,
    program: String,
    arguments: Vec<String>,
    directory: Option<String>,
    environment: BTreeMap<String, String>,
    timeout_ms: u64,
    output_limit: usize,
}

fn valid_execute_item(value: &str) -> bool {
    !value.is_empty() && !value.contains('\0') && value.len() <= MAX_QUEUE_EXECUTE_ITEM_BYTES
}

impl QueueExecutePayload {
    /// Creates a validated execution payload.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] when `workspace`, `revision`, or
    /// `program` is empty or oversized; when any argument, the directory, or
    /// any environment key/value is empty, contains a NUL byte, or exceeds
    /// [`MAX_QUEUE_EXECUTE_ITEM_BYTES`]; when an environment key contains
    /// `=`; when `arguments` exceeds [`MAX_QUEUE_EXECUTE_ARGUMENTS`] or
    /// `environment` exceeds [`MAX_QUEUE_EXECUTE_ENVIRONMENT`]; or when
    /// `timeout_ms` or `output_limit` is zero or exceeds its bound. This is a
    /// pure in-memory check and performs no I/O.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the validated wire shape exactly"
    )]
    pub fn try_new(
        workspace: impl Into<String>,
        revision: impl Into<String>,
        program: impl Into<String>,
        arguments: Vec<String>,
        directory: Option<String>,
        environment: BTreeMap<String, String>,
        timeout_ms: u64,
        output_limit: usize,
    ) -> Result<Self, Error> {
        let workspace = workspace.into();
        let revision = revision.into();
        let program = program.into();
        let valid = valid_execute_item(&workspace)
            && valid_execute_item(&revision)
            && valid_execute_item(&program)
            && arguments.len() <= MAX_QUEUE_EXECUTE_ARGUMENTS
            && environment.len() <= MAX_QUEUE_EXECUTE_ENVIRONMENT
            && timeout_ms > 0
            && timeout_ms <= MAX_QUEUE_EXECUTE_TIMEOUT_MS
            && output_limit > 0
            && output_limit <= MAX_QUEUE_EXECUTE_OUTPUT_BYTES
            && arguments.iter().all(|value| valid_execute_item(value))
            && directory.as_deref().is_none_or(valid_execute_item)
            && environment.iter().all(|(key, value)| {
                !key.contains('=') && valid_execute_item(key) && valid_execute_item(value)
            });
        if !valid {
            return Err(session_err!(InvalidQueue, "execute payload is invalid"));
        }
        Ok(Self {
            workspace,
            revision,
            program,
            arguments,
            directory,
            environment,
            timeout_ms,
            output_limit,
        })
    }

    /// Returns the workspace name.
    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// Returns the source revision.
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// Returns the program to run.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// Borrows the argument vector.
    pub fn arguments(&self) -> &[String] {
        &self.arguments
    }

    /// Returns the working directory override, if any.
    pub fn directory(&self) -> Option<&str> {
        self.directory.as_deref()
    }

    /// Borrows the environment overrides.
    pub fn environment(&self) -> &BTreeMap<String, String> {
        &self.environment
    }

    /// Returns the execution timeout, in milliseconds.
    pub const fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    /// Returns the captured-output byte budget.
    pub const fn output_limit(&self) -> usize {
        self.output_limit
    }
}

/// The payload a queue item owns: message text or a validated execution
/// request. Never carries an API key or other secret.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueueItemPayload {
    /// Produces the associated assistant response.
    Message {
        /// The message content.
        content: String,
    },
    /// Runs a validated argv execution request.
    Execute(QueueExecutePayload),
    /// Creates a named checkpoint after the item is claimed.
    CreateCheckpoint { label: String },
    /// Completes the session after the item is claimed.
    CompleteSession,
    /// Selects the session model profile after the item is claimed.
    SelectModelProfile { profile: String },
}

impl QueueItemPayload {
    /// Creates a validated message payload.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] when `content` is empty or exceeds
    /// [`MAX_QUEUE_MESSAGE_BYTES`]. This is a pure in-memory check.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub fn message(content: impl Into<String>) -> Result<Self, Error> {
        let content = content.into();
        if content.is_empty() || content.len() > MAX_QUEUE_MESSAGE_BYTES {
            return Err(session_err!(
                InvalidQueue,
                "queue message payload is invalid"
            ));
        }
        Ok(Self::Message { content })
    }

    /// Creates a validated checkpoint payload.
    pub fn create_checkpoint(label: impl Into<String>) -> Result<Self, Error> {
        let label = label.into();
        if label.is_empty() || label.len() > MAX_QUEUE_CONTROL_TEXT_BYTES {
            return Err(session_err!(
                InvalidQueue,
                "queue checkpoint label is invalid"
            ));
        }
        Ok(Self::CreateCheckpoint { label })
    }

    /// Creates a validated model-profile selection payload.
    pub fn select_model_profile(profile: impl Into<String>) -> Result<Self, Error> {
        let profile = profile.into();
        if profile.is_empty()
            || profile.len() > MAX_QUEUE_CONTROL_TEXT_BYTES
            || !profile.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            })
        {
            return Err(session_err!(InvalidQueue, "queue model profile is invalid"));
        }
        Ok(Self::SelectModelProfile { profile })
    }

    /// Creates a session-completion payload.
    pub const fn complete_session() -> Self {
        Self::CompleteSession
    }

    /// Returns the checkpoint label, when this is a checkpoint payload.
    pub fn checkpoint_label(&self) -> Option<&str> {
        match self {
            Self::CreateCheckpoint { label } => Some(label),
            _ => None,
        }
    }

    /// Returns the selected profile, when this is a profile-selection payload.
    pub fn selected_profile(&self) -> Option<&str> {
        match self {
            Self::SelectModelProfile { profile } => Some(profile),
            _ => None,
        }
    }

    /// Returns the bounded UTF-8 payload footprint used for admission.
    pub fn payload_bytes(&self) -> usize {
        match self {
            Self::Message { content } => content.len(),
            Self::Execute(execute) => {
                execute.workspace().len()
                    + execute.revision().len()
                    + execute.program().len()
                    + execute.arguments().iter().map(String::len).sum::<usize>()
                    + execute.directory().map_or(0, str::len)
                    + execute
                        .environment()
                        .iter()
                        .map(|(key, value)| key.len() + value.len())
                        .sum::<usize>()
            }
            Self::CreateCheckpoint { label } => label.len(),
            Self::CompleteSession => 0,
            Self::SelectModelProfile { profile } => profile.len(),
        }
    }

    /// Returns the kind of item this payload produces.
    pub const fn kind(&self) -> QueueItemKind {
        match self {
            Self::Message { .. } => QueueItemKind::Message,
            Self::Execute(_) => QueueItemKind::Execute,
            Self::CreateCheckpoint { .. } => QueueItemKind::CreateCheckpoint,
            Self::CompleteSession => QueueItemKind::CompleteSession,
            Self::SelectModelProfile { .. } => QueueItemKind::SelectModelProfile,
        }
    }
}

/// A cheap-to-materialize projection of one queue item, for bounded listings.
///
/// Unlike [`QueueItemDetail`], this type never carries the payload, so a
/// listing query stays bounded regardless of message or execution size.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueItemSummary {
    id: QueueItemId,
    session_id: SessionId,
    request_id: RequestId,
    kind: QueueItemKind,
    state: QueueItemState,
    position: QueuePosition,
    item_revision: QueueRevision,
    queue_revision: QueueRevision,
    created_at: Timestamp,
    updated_at: Timestamp,
    terminal_event_sequence: Option<u64>,
}

impl QueueItemSummary {
    /// Creates a queue item summary from its already-validated components.
    #[expect(
        clippy::too_many_arguments,
        reason = "assembles an already-validated persisted row"
    )]
    pub const fn new(
        id: QueueItemId,
        session_id: SessionId,
        request_id: RequestId,
        kind: QueueItemKind,
        state: QueueItemState,
        position: QueuePosition,
        item_revision: QueueRevision,
        queue_revision: QueueRevision,
        created_at: Timestamp,
        updated_at: Timestamp,
        terminal_event_sequence: Option<u64>,
    ) -> Self {
        Self {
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
        }
    }

    /// Returns the queue item identifier.
    pub const fn id(&self) -> QueueItemId {
        self.id
    }

    /// Returns the owning session identifier.
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the originating request identifier.
    pub const fn request_id(&self) -> RequestId {
        self.request_id
    }

    /// Returns the item kind.
    pub const fn kind(&self) -> QueueItemKind {
        self.kind
    }

    /// Returns the current lifecycle state.
    pub const fn state(&self) -> QueueItemState {
        self.state
    }

    /// Returns the item's ordering position.
    pub const fn position(&self) -> QueuePosition {
        self.position
    }

    /// Returns the item's own revision.
    pub const fn item_revision(&self) -> QueueRevision {
        self.item_revision
    }

    /// Returns the queue-wide revision current when this item was read.
    pub const fn queue_revision(&self) -> QueueRevision {
        self.queue_revision
    }

    /// Returns the creation timestamp.
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// Returns the last-update timestamp.
    pub const fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    /// Returns the linked session event sequence for a terminal item, if any.
    pub const fn terminal_event_sequence(&self) -> Option<u64> {
        self.terminal_event_sequence
    }
}

/// A payload-bearing projection of one queue item, for editing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueItemDetail {
    summary: QueueItemSummary,
    payload: QueueItemPayload,
}

impl QueueItemDetail {
    /// Creates a queue item detail from an already-validated summary and a
    /// payload matching the summary's kind.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] when `payload.kind()` does not
    /// match `summary.kind()`. This is a pure in-memory check.
    ///
    /// # Panics
    ///
    /// This method does not panic for any input.
    pub fn new(summary: QueueItemSummary, payload: QueueItemPayload) -> Result<Self, Error> {
        if summary.kind() != payload.kind() {
            return Err(session_err!(
                InvalidQueue,
                "queue item payload kind does not match its summary",
            ));
        }
        Ok(Self { summary, payload })
    }

    /// Borrows the bounded summary projection.
    pub const fn summary(&self) -> &QueueItemSummary {
        &self.summary
    }

    /// Borrows the payload.
    pub const fn payload(&self) -> &QueueItemPayload {
        &self.payload
    }

    /// Consumes this detail, returning its summary and payload.
    pub fn into_parts(self) -> (QueueItemSummary, QueueItemPayload) {
        (self.summary, self.payload)
    }
}

/// A request to atomically enqueue one new item, or idempotently load a prior
/// one submitted with the same idempotency key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueEnqueueRequest {
    item_id: QueueItemId,
    session_id: SessionId,
    payload: QueueItemPayload,
}

impl QueueEnqueueRequest {
    /// Creates an enqueue request from its already-validated components.
    pub const fn new(
        item_id: QueueItemId,
        session_id: SessionId,
        payload: QueueItemPayload,
    ) -> Self {
        Self {
            item_id,
            session_id,
            payload,
        }
    }

    /// Returns the identifier to assign on first commit.
    pub const fn item_id(&self) -> QueueItemId {
        self.item_id
    }

    /// Returns the owning session identifier.
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Borrows the payload.
    pub const fn payload(&self) -> &QueueItemPayload {
        &self.payload
    }
}

/// The result of [`QueueRepository::enqueue_or_load`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueEnqueueResult {
    item: QueueItemDetail,
    replayed: bool,
}

impl QueueEnqueueResult {
    /// Creates an enqueue result for a newly committed or replayed item.
    pub const fn new(item: QueueItemDetail, replayed: bool) -> Self {
        Self { item, replayed }
    }

    /// Returns the enqueued or replayed item.
    pub const fn item(&self) -> &QueueItemDetail {
        &self.item
    }

    /// Reports whether this result was recovered from a prior commit.
    pub const fn replayed(&self) -> bool {
        self.replayed
    }
}

/// A relative destination for a queued item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueMoveAnchor {
    /// Place the item at the queue head.
    Head,
    /// Place the item at the queue tail.
    Tail,
    /// Place the item immediately before another queued item.
    Before(QueueItemId),
    /// Place the item immediately after another queued item.
    After(QueueItemId),
}

/// An edit applied to a queued item under optimistic revision preconditions.
/// Only [`QueueItemState::Queued`] items are editable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueueEditOperation {
    /// Repositions the item to a new ordering position (legacy).
    Move {
        /// The new ordering position.
        position: QueuePosition,
    },
    /// Repositions the item relative to the current queue order.
    MoveRelative { anchor: QueueMoveAnchor },
    /// Replaces the item's payload. The replacement's kind may differ from
    /// the original.
    Replace {
        /// The new payload.
        payload: QueueItemPayload,
    },
    /// Cancels the item before it is claimed.
    Cancel,
}

/// One committed, durable queue change, as returned by an edit, claim,
/// completion, or recovery operation and replayed by
/// [`QueueRepository::changes_after`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueChange {
    sequence: QueueChangeSequence,
    item: QueueItemSummary,
}

impl QueueChange {
    /// Creates a queue change from its already-validated components.
    pub const fn new(sequence: QueueChangeSequence, item: QueueItemSummary) -> Self {
        Self { sequence, item }
    }

    /// Returns the change-feed sequence of this change.
    pub const fn sequence(&self) -> QueueChangeSequence {
        self.sequence
    }

    /// Borrows the resulting item summary.
    pub const fn item(&self) -> &QueueItemSummary {
        &self.item
    }
}

/// A bounded, ordered page of queue item summaries, cursor-paginated by
/// `(position, item_id)`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueListPage {
    items: Vec<QueueItemSummary>,
    queue_revision: QueueRevision,
    cursor: QueueChangeSequence,
    has_more: bool,
}

impl QueueListPage {
    /// Creates a page after checking its resource-bound metadata.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] when `items` exceeds
    /// [`MAX_QUEUE_LIST_PAGE_ITEMS`]. This is a pure in-memory check and
    /// performs no I/O; the supplied items are not modified.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty or oversized page.
    pub fn new(
        items: Vec<QueueItemSummary>,
        queue_revision: QueueRevision,
        has_more: bool,
    ) -> Result<Self, Error> {
        if items.len() > MAX_QUEUE_LIST_PAGE_ITEMS {
            return Err(session_err!(
                InvalidQueue,
                "queue list page exceeds its configured limit",
            ));
        }
        Self::new_with_cursor(items, queue_revision, QueueChangeSequence::START, has_more)
    }

    /// Creates a snapshot page with the change-feed cursor observed atomically
    /// with the listed items.
    pub fn new_with_cursor(
        items: Vec<QueueItemSummary>,
        queue_revision: QueueRevision,
        cursor: QueueChangeSequence,
        has_more: bool,
    ) -> Result<Self, Error> {
        if items.len() > MAX_QUEUE_LIST_PAGE_ITEMS {
            return Err(session_err!(
                InvalidQueue,
                "queue list page exceeds its configured limit",
            ));
        }
        Ok(Self {
            items,
            queue_revision,
            cursor,
            has_more,
        })
    }

    /// Borrows the queue item summaries in ascending `(position, item_id)`
    /// order.
    pub fn items(&self) -> &[QueueItemSummary] {
        &self.items
    }

    /// Returns the queue-wide revision current when this page was read.
    pub const fn queue_revision(&self) -> QueueRevision {
        self.queue_revision
    }

    /// Returns the change-feed cursor observed for this snapshot page.
    pub const fn cursor(&self) -> QueueChangeSequence {
        self.cursor
    }

    /// Reports whether another bounded page follows this one.
    pub const fn has_more(&self) -> bool {
        self.has_more
    }
}

/// A bounded, ordered page of the queue change feed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueChangePage {
    changes: Vec<QueueChange>,
    has_more: bool,
}

impl QueueChangePage {
    /// Creates a page after checking its ordering and resource-bound
    /// metadata.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidQueue`] when the page exceeds
    /// [`MAX_QUEUE_CHANGE_PAGE_ITEMS`] or its changes are not in strictly
    /// ascending sequence order. The supplied changes are not modified.
    /// This is a pure in-memory validation and performs no I/O.
    ///
    /// # Panics
    ///
    /// This method does not panic for an empty, oversized, or unordered page.
    pub fn new(changes: Vec<QueueChange>, has_more: bool) -> Result<Self, Error> {
        if changes.len() > MAX_QUEUE_CHANGE_PAGE_ITEMS {
            return Err(session_err!(
                InvalidQueue,
                "queue change page exceeds its configured limit",
            ));
        }
        for pair in changes.windows(2) {
            if let (Some(previous), Some(current)) = (pair.first(), pair.get(1))
                && current.sequence().value() <= previous.sequence().value()
            {
                return Err(session_err!(
                    InvalidQueue,
                    "queue change page is not ordered"
                ));
            }
        }
        Ok(Self { changes, has_more })
    }

    /// Borrows the changes in ascending sequence order.
    pub fn changes(&self) -> &[QueueChange] {
        &self.changes
    }

    /// Reports whether another bounded page follows this one.
    pub const fn has_more(&self) -> bool {
        self.has_more
    }
}

/// The result of [`QueueRepository::changes_after`]: either a bounded page,
/// or a report that the cursor has fallen outside the retained change feed
/// and the caller must fall back to [`QueueRepository::list`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueueChangesResult {
    /// A bounded, ordered page of changes after the requested cursor.
    Page(QueueChangePage),
    /// The requested cursor is older than the retained change feed; the
    /// caller must fetch a fresh snapshot instead of replaying history.
    SnapshotRequired,
}

/// A durably held claim on one queue item, returned by
/// [`QueueRepository::claim_next`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueClaim {
    item: QueueItemDetail,
    worker_id: QueueWorkerId,
    fence: QueueLeaseFence,
    lease_until: Timestamp,
}

impl QueueClaim {
    /// Creates a claim from its already-validated components.
    pub const fn new(
        item: QueueItemDetail,
        worker_id: QueueWorkerId,
        fence: QueueLeaseFence,
        lease_until: Timestamp,
    ) -> Self {
        Self {
            item,
            worker_id,
            fence,
            lease_until,
        }
    }

    /// Borrows the claimed item, including its payload.
    pub const fn item(&self) -> &QueueItemDetail {
        &self.item
    }

    /// Borrows the claiming worker identifier.
    pub const fn worker_id(&self) -> &QueueWorkerId {
        &self.worker_id
    }

    /// Returns the fence that guards this claim from a stale completion.
    pub const fn fence(&self) -> QueueLeaseFence {
        self.fence
    }

    /// Returns the lease expiry after which the claim is recoverable.
    pub const fn lease_until(&self) -> Timestamp {
        self.lease_until
    }
}

/// The terminal outcome recorded by [`QueueRepository::complete_claim`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueueCompletionOutcome {
    /// The work completed successfully; links the durable session event that
    /// recorded the result.
    Succeeded {
        /// The session event sequence carrying the result.
        terminal_event_sequence: u64,
    },
    /// The work failed with a safely classified, known-absent effect. Links
    /// the durable session event when one was recorded.
    Failed {
        /// The session event sequence carrying the failure, if recorded.
        terminal_event_sequence: Option<u64>,
    },
    /// The effect could not be ruled out; the item is never retried
    /// automatically.
    Unknown,
}

/// Semantic classification for queue repository failures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueRepositoryErrorKind {
    /// Admission was rejected because bounded queue capacity was exhausted.
    Capacity,
    /// Any other repository failure.
    Other,
}

/// An open, object-compatible persistence port for the durable command
/// queue.
///
/// Downstream crates may implement this trait. Implementations must be
/// thread-safe, keep each returned future tied to the borrow of `self`, and
/// preserve the queue invariants at their boundary: exactly one active
/// worker claim per item, monotonically increasing revisions, and ordering
/// stability under concurrent edits.
pub trait QueueRepository: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Classifies a repository failure without discarding its source chain.
    fn classify_error(_error: &Self::Error) -> QueueRepositoryErrorKind
    where
        Self: Sized,
    {
        QueueRepositoryErrorKind::Other
    }

    /// Atomically enqueues a new item, or idempotently returns a prior
    /// commit for the same idempotency key.
    ///
    /// A first use inserts the item at the tail of the queue, assigns its
    /// initial item and queue revisions, and emits exactly one queue change,
    /// all within one atomic commit. Reusing `key.request_id()` with the same
    /// `key.command_identity()` returns the original item without inserting
    /// another one or emitting another change; reusing the identifier with a
    /// different identity is a conflict.
    ///
    /// # Errors
    ///
    /// Returns the adapter's typed conflict for identity reuse, invalid-data
    /// error for an invalid payload, or source-preserving operational error.
    /// An error racing with commit does not prove that no item was inserted;
    /// callers retry with the same key.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or after
    /// commit may make the result uncertain, so callers must retry the same
    /// key rather than assume failure. Implementations must not block an
    /// async executor thread, detach work, or leave transaction/connection
    /// cleanup to the caller after the future is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for invalid payloads, key conflicts,
    /// persistence failure, deadline expiry, or cancellation.
    fn enqueue_or_load<'a>(
        &'a self,
        key: IdempotencyKey,
        request: QueueEnqueueRequest,
    ) -> BoxFuture<'a, Result<QueueEnqueueResult, Self::Error>>;

    /// Lists queue items ordered by ascending `(position, item_id)`, bounded
    /// and cursor-paginated.
    ///
    /// `after` is the identifier of the last item already seen by the
    /// caller, or `None` to start from the head. `page_items` must be
    /// positive and no larger than [`MAX_QUEUE_LIST_PAGE_ITEMS`].
    /// Implementations must not materialize the complete queue.
    ///
    /// # Errors
    ///
    /// Returns a semantic error for an invalid page request or a cursor that
    /// does not identify an existing item, and the adapter's
    /// source-preserving persistence error for operational failures or
    /// invalid persisted rows.
    ///
    /// The caller owns the deadline. Cancellation may be observed at any
    /// adapter await point; because this operation is read-only, it has no
    /// partial commit and leaves the queue unchanged. Implementations must
    /// not block an async executor thread, must not detach work, and must
    /// release any transaction or guard before the returned future is
    /// dropped or completes.
    ///
    /// # Panics
    ///
    /// This operation must not panic for an invalid page request, an unknown
    /// cursor, malformed persisted row, persistence failure, deadline expiry,
    /// or cancellation.
    fn list<'a>(
        &'a self,
        after: Option<QueueItemId>,
        page_items: usize,
    ) -> BoxFuture<'a, Result<QueueListPage, Self::Error>>;

    /// Atomically applies one edit to a queued item under revision
    /// preconditions.
    ///
    /// The edit commits only when `expected_queue_revision` matches the
    /// current queue-wide revision, `expected_item_revision` matches the
    /// item's current revision, and the item is currently
    /// [`QueueItemState::Queued`]. On success this increments the item and
    /// queue revisions and emits exactly one queue change, all within one
    /// `BEGIN IMMEDIATE`-equivalent transaction.
    ///
    /// # Errors
    ///
    /// Returns the adapter's typed conflict when either expected revision is
    /// stale (the conflict must carry the current queue revision and item
    /// state needed to refresh), a semantic error when the item is missing or
    /// not queued, an invalid-data error for a rejected replacement payload,
    /// and the adapter's source-preserving operational error otherwise. An
    /// error racing with commit does not prove that no edit was applied.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or after
    /// commit may make the result uncertain, so callers must re-list before
    /// retrying rather than assume failure. Implementations must not block an
    /// async executor thread, detach work, or leave transaction/connection
    /// cleanup to the caller after the future is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for a missing item, stale revisions, an
    /// invalid payload, persistence failure, deadline expiry, or
    /// cancellation.
    fn apply_edit<'a>(
        &'a self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>>;

    /// Applies an edit with a durable request identity. Implementations that
    /// support receipts replay the original change for an equivalent retry;
    /// the default preserves compatibility for lightweight repositories.
    fn apply_edit_idempotent<'a>(
        &'a self,
        key: IdempotencyKey,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>> {
        let _ = key;
        self.apply_edit(
            item_id,
            expected_queue_revision,
            expected_item_revision,
            operation,
        )
    }

    /// Loads one payload-bearing item detail for an authenticated collaborator.
    /// Returns `None` when the item does not exist.
    fn load_detail<'a>(
        &'a self,
        item_id: QueueItemId,
    ) -> BoxFuture<'a, Result<Option<QueueItemDetail>, Self::Error>>;

    /// Acquires or renews the singleton durable worker lease. `None` means
    /// another live worker owns the slot; no queue item may be claimed then.
    fn acquire_worker<'a>(
        &'a self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<QueueWorkerLease>, Self::Error>>;

    /// Reads the current worker lease without acquiring or renewing it.
    /// Diagnostic only (e.g. logging a stale-lease takeover); the read is
    /// unfenced and must never be used for synchronization. Returns `None`
    /// when no worker currently holds the lease.
    fn peek_worker_lease<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<Option<QueueWorkerLease>, Self::Error>>;

    /// Releases the worker lease if its fence still matches.
    fn release_worker<'a>(
        &'a self,
        lease: QueueWorkerLease,
    ) -> BoxFuture<'a, Result<(), Self::Error>>;

    /// Atomically claims exactly one queued head item for the single active
    /// worker.
    ///
    /// Selects the item with the smallest `(position, item_id)` among
    /// [`QueueItemState::Queued`] items, transitions it to
    /// [`QueueItemState::Running`], assigns a new [`QueueLeaseFence`] strictly
    /// greater than any fence previously assigned to that item, and records
    /// `worker_id` and `lease_until`, all within one transaction. Returns
    /// `None` when no queued item is available.
    ///
    /// # Errors
    ///
    /// Returns the adapter's source-preserving persistence error for an
    /// operational failure or invalid persisted row. This operation performs
    /// no semantic validation beyond queue-state invariants, which
    /// implementations must not violate.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or after
    /// commit may leave an uncertain claim, which is recovered by
    /// [`Self::recover_expired_claims`] once its lease expires.
    /// Implementations must not block an async executor thread, detach work,
    /// or leave transaction/connection cleanup to the caller after the future
    /// is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for an empty queue, persistence failure,
    /// deadline expiry, or cancellation.
    fn claim_next<'a>(
        &'a self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<QueueClaim>, Self::Error>>;

    /// Atomically records a terminal outcome for the active claim on
    /// `item_id`.
    ///
    /// Commits only when `fence` matches the item's currently active claim
    /// fence; a stale or unknown fence (from a superseded or already-expired
    /// claim) is rejected without changing queue state. On success this
    /// transitions the item per [`QueueItemState::transition`], records
    /// `outcome`'s terminal event linkage, increments the item and queue
    /// revisions, and emits exactly one queue change, all within one
    /// transaction.
    ///
    /// # Errors
    ///
    /// Returns the adapter's typed conflict for a stale or unrecognized
    /// fence, a semantic error when the item is not currently
    /// [`QueueItemState::Running`], and the adapter's source-preserving
    /// operational error otherwise. An error racing with commit does not
    /// prove that no completion was recorded.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// before commit leaves the queue unchanged; cancellation during or after
    /// commit makes the result uncertain, so callers must re-list before
    /// retrying. Implementations must not block an async executor thread,
    /// detach work, or leave transaction/connection cleanup to the caller
    /// after the future is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for a missing item, a stale fence,
    /// persistence failure, deadline expiry, or cancellation.
    fn complete_claim<'a>(
        &'a self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        outcome: QueueCompletionOutcome,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>>;

    /// Atomically recovers every claim whose lease has expired as of `now`.
    ///
    /// Applies the crash-recovery policy per item kind: a message claim
    /// returns to [`QueueItemState::Queued`] for another attempt; an
    /// execution claim moves to [`QueueItemState::Unknown`] and is never
    /// retried automatically, since a prior attempt may already have run.
    /// Each recovered item increments its item and queue revisions and emits
    /// exactly one queue change. Implementations must recover all eligible
    /// claims found in this call, but may do so as one transaction per item
    /// rather than a single transaction for the whole batch; a partial batch
    /// failure leaves already-recovered items durably recovered.
    ///
    /// # Errors
    ///
    /// Returns the adapter's source-preserving persistence error for an
    /// operational failure or invalid persisted row.
    ///
    /// The caller owns the deadline and cancellation policy. Cancellation
    /// leaves already-committed recoveries durable and abandons the rest;
    /// callers may call this method again to make further progress.
    /// Implementations must not block an async executor thread, detach work,
    /// or leave transaction/connection cleanup to the caller after the future
    /// is dropped.
    ///
    /// # Panics
    ///
    /// This operation must not panic for no expired claims, persistence
    /// failure, deadline expiry, or cancellation.
    fn recover_expired_claims<'a>(
        &'a self,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<Vec<QueueChange>, Self::Error>>;

    /// Loads a bounded, ordered page of the queue change feed after `after`.
    ///
    /// `after` is [`QueueChangeSequence::START`] to read from the beginning
    /// of the retained feed, or a previously observed sequence to resume.
    /// `page_items` must be positive and no larger than
    /// [`MAX_QUEUE_CHANGE_PAGE_ITEMS`]. When `after` is older than the
    /// retained feed, implementations return
    /// [`QueueChangesResult::SnapshotRequired`] rather than materializing
    /// full history; callers then fall back to [`Self::list`].
    ///
    /// # Errors
    ///
    /// Returns a semantic error for an invalid page request, and the
    /// adapter's source-preserving persistence error for operational
    /// failures or invalid persisted rows.
    ///
    /// The caller owns the deadline. Cancellation may be observed at any
    /// adapter await point; because this operation is read-only, it has no
    /// partial commit and leaves the queue unchanged. Implementations must
    /// not block an async executor thread, must not detach work, and must
    /// release any transaction or guard before the returned future is
    /// dropped or completes.
    ///
    /// # Panics
    ///
    /// This operation must not panic for an invalid page request, malformed
    /// persisted row, persistence failure, deadline expiry, or cancellation.
    fn changes_after<'a>(
        &'a self,
        after: QueueChangeSequence,
        page_items: usize,
    ) -> BoxFuture<'a, Result<QueueChangesResult, Self::Error>>;
}

/// Forwards to the wrapped repository, so `Arc<dyn QueueRepository<..>>`
/// satisfies the trait itself. Lets callers erase the concrete repository
/// type behind one shared trait object.
impl<T> QueueRepository for std::sync::Arc<T>
where
    T: QueueRepository + ?Sized,
{
    type Error = T::Error;

    fn enqueue_or_load<'a>(
        &'a self,
        key: IdempotencyKey,
        request: QueueEnqueueRequest,
    ) -> BoxFuture<'a, Result<QueueEnqueueResult, Self::Error>> {
        (**self).enqueue_or_load(key, request)
    }

    fn list<'a>(
        &'a self,
        after: Option<QueueItemId>,
        page_items: usize,
    ) -> BoxFuture<'a, Result<QueueListPage, Self::Error>> {
        (**self).list(after, page_items)
    }

    fn apply_edit<'a>(
        &'a self,
        item_id: QueueItemId,
        expected_queue_revision: QueueRevision,
        expected_item_revision: QueueRevision,
        operation: QueueEditOperation,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>> {
        (**self).apply_edit(
            item_id,
            expected_queue_revision,
            expected_item_revision,
            operation,
        )
    }

    fn load_detail<'a>(
        &'a self,
        item_id: QueueItemId,
    ) -> BoxFuture<'a, Result<Option<QueueItemDetail>, Self::Error>> {
        (**self).load_detail(item_id)
    }

    fn acquire_worker<'a>(
        &'a self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<QueueWorkerLease>, Self::Error>> {
        (**self).acquire_worker(worker_id, lease_until)
    }

    fn peek_worker_lease<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<Option<QueueWorkerLease>, Self::Error>> {
        (**self).peek_worker_lease()
    }

    fn release_worker<'a>(
        &'a self,
        lease: QueueWorkerLease,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        (**self).release_worker(lease)
    }

    fn claim_next<'a>(
        &'a self,
        worker_id: QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<QueueClaim>, Self::Error>> {
        (**self).claim_next(worker_id, lease_until)
    }

    fn complete_claim<'a>(
        &'a self,
        item_id: QueueItemId,
        fence: QueueLeaseFence,
        outcome: QueueCompletionOutcome,
    ) -> BoxFuture<'a, Result<QueueChange, Self::Error>> {
        (**self).complete_claim(item_id, fence, outcome)
    }

    fn recover_expired_claims<'a>(
        &'a self,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<Vec<QueueChange>, Self::Error>> {
        (**self).recover_expired_claims(now)
    }

    fn changes_after<'a>(
        &'a self,
        after: QueueChangeSequence,
        page_items: usize,
    ) -> BoxFuture<'a, Result<QueueChangesResult, Self::Error>> {
        (**self).changes_after(after, page_items)
    }
}

#[cfg(test)]
mod tests;
