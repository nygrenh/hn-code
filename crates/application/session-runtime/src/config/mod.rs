//! Actor bounds and deadlines (S3-1 §2.8, §5.2).
use crate::prelude::*;

use std::time::Duration;

use turn_engine::TurnConfig;
use work_queue::QueueLimits;

use crate::ScriptFileLimits;

/// The unvalidated values of an [`ActorConfig`]; [`Default`] holds the S3-1 defaults.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActorConfigParts {
    /// One store transaction or read; expiry is an actor failure.
    pub store_op_deadline: Duration,
    /// From a Stop or shutdown to the child's return; then it is aborted and joined.
    pub stop_drain_deadline: Duration,
    /// Wait for the folder lock or a master resource; expiry is `workspace_busy` or
    /// `resource_busy`.
    pub resource_wait_max: Duration,
    /// One folder snapshot or comparison.
    pub workspace_op_deadline: Duration,
    /// One title job, resolution to answer; expiry fails the item `provider_timeout`.
    pub title_deadline: Duration,
    /// Control inbox bound; a full inbox answers `Busy`.
    pub control_inbox: usize,
    /// Work inbox bound; a full inbox answers `Busy`.
    pub work_inbox: usize,
    /// Durable commit notices kept per subscriber before it is reset.
    pub notifier_capacity: usize,
    /// Ephemeral deltas kept per subscriber before a gap.
    pub delta_capacity: usize,
    /// Bytes per replay page read from the store.
    pub replay_page_bytes: u32,
    /// The per-session queue bounds.
    pub queue_limits: QueueLimits,
    /// The turn engine's deadlines.
    pub turn: TurnConfig,
    /// Blobs written or refreshed within this long are never collected.
    pub blob_gc_grace: Duration,
    /// Digests the collection at open checks at most; `0` skips it (S3-3 §7.4).
    pub blob_gc_lookups_on_open: usize,
    /// The whole collection at open; on expiry the rest stays unchecked and kept.
    pub blob_gc_open_deadline: Duration,
    /// The least time between two context usage values of one session.
    pub usage_interval: Duration,
    /// What scripts may read, list and keep in scratch.
    pub script_files: ScriptFileLimits,
}

impl Default for ActorConfigParts {
    fn default() -> Self {
        Self {
            store_op_deadline: Duration::from_secs(10),
            stop_drain_deadline: Duration::from_secs(10),
            resource_wait_max: Duration::from_secs(600),
            workspace_op_deadline: Duration::from_secs(120),
            title_deadline: Duration::from_secs(60),
            control_inbox: 64,
            work_inbox: 256,
            notifier_capacity: 256,
            delta_capacity: 1024,
            replay_page_bytes: 48 * 1024,
            queue_limits: QueueLimits::default(),
            turn: TurnConfig::default(),
            blob_gc_grace: Duration::from_secs(3600),
            blob_gc_lookups_on_open: 4096,
            blob_gc_open_deadline: Duration::from_secs(2),
            usage_interval: Duration::from_millis(250),
            script_files: ScriptFileLimits::default(),
        }
    }
}

/// Validated actor configuration. A cheap value.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ActorConfig(ActorConfigParts);

impl ActorConfig {
    /// Validates the parts.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidRequest`] naming the field for a zero deadline or bound;
    /// `blob_gc_lookups_on_open` may be zero.
    /// No side effects.
    pub fn try_new(parts: ActorConfigParts) -> Result<Self, Error> {
        let deadlines = [
            ("store_op_deadline", parts.store_op_deadline),
            ("stop_drain_deadline", parts.stop_drain_deadline),
            ("resource_wait_max", parts.resource_wait_max),
            ("workspace_op_deadline", parts.workspace_op_deadline),
            ("title_deadline", parts.title_deadline),
            ("blob_gc_grace", parts.blob_gc_grace),
            ("blob_gc_open_deadline", parts.blob_gc_open_deadline),
            ("usage_interval", parts.usage_interval),
            ("script_files", parts.script_files.deadline),
        ];
        if let Some((field, _)) = deadlines.iter().find(|(_, value)| value.is_zero()) {
            return Err(invalid(field));
        }
        let bounds = [
            ("control_inbox", parts.control_inbox),
            ("work_inbox", parts.work_inbox),
            ("notifier_capacity", parts.notifier_capacity),
            ("delta_capacity", parts.delta_capacity),
            ("script_files", parts.script_files.list_entries),
        ];
        if let Some((field, _)) = bounds.iter().find(|(_, value)| *value == 0) {
            return Err(invalid(field));
        }
        if parts.replay_page_bytes == 0 {
            return Err(invalid("replay_page_bytes"));
        }
        Ok(Self(parts))
    }

    /// Returns the validated values.
    pub const fn parts(&self) -> &ActorConfigParts {
        &self.0
    }
}

fn invalid(field: &'static str) -> Error {
    session_runtime_err!(InvalidRequest { field }, "actor config value is invalid")
}
