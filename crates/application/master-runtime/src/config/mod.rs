//! Runtime bounds and deadlines (S3-1 §2.2, §5.2, §5.3).
use crate::prelude::*;

use std::time::Duration;

use catalog::{KeyStoreBackend, MasterDisplayName};
use folder::FileLimits;
use session_runtime::{ActorConfig, ActorConfigParts};

use crate::catalogue::CatalogTiming;

/// The capacities that the endpoint advertises for this runtime.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeCapacities {
    /// Most concurrently executing sessions.
    pub max_executing_sessions: usize,
    /// Most concurrent processes.
    pub process_slots: usize,
    /// Most queued items per session.
    pub max_queue_items: u32,
    /// Most stored payload bytes across queued items per session.
    pub max_queue_bytes: u64,
}

impl RuntimeCapacities {
    pub(crate) const fn from_parts(parts: &RuntimeConfigParts) -> Self {
        let queue = parts.actor.parts().queue_limits;
        Self {
            max_executing_sessions: parts.max_executing_sessions,
            process_slots: parts.process_slots,
            max_queue_items: queue.max_items,
            max_queue_bytes: queue.max_bytes,
        }
    }
}

/// The unvalidated values of a [`RuntimeConfig`]; [`Default`] holds the S3-1 defaults.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeConfigParts {
    /// Open session actors; idle ones are closed to make room.
    pub max_open_sessions: usize,
    /// Descriptors one open session may hold, for the `RLIMIT_NOFILE` check (S3-3 §8.7).
    pub nofile_per_session: u64,
    /// Descriptors the `RLIMIT_NOFILE` check keeps for everything but sessions.
    pub nofile_reserved: u64,
    /// Holders of a `session-active` permit.
    pub max_executing_sessions: usize,
    /// Concurrent provider calls per profile, the `model(profile)` permits.
    pub model_calls_per_profile: usize,
    /// Master process slots.
    pub process_slots: usize,
    /// An idle actor without subscribers is closed after this long.
    pub actor_idle_close: Duration,
    /// How often idle actors are looked for.
    pub idle_sweep: Duration,
    /// Waits before the first, second and third restart of a failed actor.
    pub restart_backoff: [Duration; 3],
    /// Failures counted for the restart limit are those within this window.
    pub restart_window: Duration,
    /// From a shutdown signal to the abort of actors still running.
    pub actor_shutdown_deadline: Duration,
    /// One catalog or session store call made by the runtime.
    pub store_op_deadline: Duration,
    /// Session actor configuration; its blob collection fields are replaced by
    /// `blob_gc_grace`, `blob_gc_lookups_per_pass` and `blob_gc_open_deadline`.
    pub actor: ActorConfig,
    /// How often the janitor purges `trash/` and prunes tombstones.
    pub janitor_interval: Duration,
    /// Trash entries the janitor removes per tick.
    pub trash_purge_per_tick: usize,
    /// How often the janitor collects unreferenced session blobs (S3-3 §7.4).
    pub blob_gc_interval: Duration,
    /// Unreferenced blobs younger than this are kept, in passes and at actor open.
    pub blob_gc_grace: Duration,
    /// Sessions one blob collection pass visits; later passes continue after them.
    pub blob_gc_sessions_per_pass: usize,
    /// Aged blobs one pass, or one actor open, checks against the session database;
    /// unchecked ones are kept.
    pub blob_gc_lookups_per_pass: usize,
    /// The whole blob collection when an actor opens; the rest waits for a later one.
    pub blob_gc_open_deadline: Duration,
    /// Providers kept built, one per profile.
    pub provider_cache: usize,
    /// A fetched model catalogue is fresh for this long.
    pub catalog_ttl: Duration,
    /// One model catalogue fetch.
    pub catalog_fetch_timeout: Duration,
    /// Fetches of one catalogue start at most this often, refreshes and retries included.
    pub catalog_min_refresh: Duration,
    /// One capture of a project environment, which may download and build.
    pub environment_capture_deadline: Duration,
    /// One check of a project environment's inputs; shorter than a client request.
    pub environment_check_deadline: Duration,
    /// Largest blob a session writes.
    pub blob_max_bytes: u64,
    /// Read and write bounds of the tools' file access.
    pub file_limits: FileLimits,
    /// Display name written at first start.
    pub display_name: MasterDisplayName,
    /// Which key-store backend the binary composed, recorded at first start.
    pub key_store_backend: KeyStoreBackend,
}

impl RuntimeConfigParts {
    /// The S3-1 defaults with this display name and key-store backend.
    pub fn new(display_name: MasterDisplayName, key_store_backend: KeyStoreBackend) -> Self {
        Self {
            max_open_sessions: 256,
            nofile_per_session: 9,
            nofile_reserved: 512,
            max_executing_sessions: 16,
            model_calls_per_profile: 4,
            process_slots: 8,
            actor_idle_close: Duration::from_secs(300),
            idle_sweep: Duration::from_secs(30),
            restart_backoff: [
                Duration::from_secs(1),
                Duration::from_secs(5),
                Duration::from_secs(30),
            ],
            restart_window: Duration::from_secs(600),
            actor_shutdown_deadline: Duration::from_secs(15),
            store_op_deadline: Duration::from_secs(10),
            actor: ActorConfig::default(),
            janitor_interval: Duration::from_secs(60),
            trash_purge_per_tick: 16,
            blob_gc_interval: Duration::from_secs(3600),
            blob_gc_grace: Duration::from_secs(3600),
            blob_gc_sessions_per_pass: 16,
            blob_gc_lookups_per_pass: 4096,
            blob_gc_open_deadline: Duration::from_secs(2),
            provider_cache: 32,
            catalog_ttl: Duration::from_secs(3600),
            catalog_fetch_timeout: Duration::from_secs(30),
            catalog_min_refresh: Duration::from_secs(60),
            environment_capture_deadline: Duration::from_secs(1800),
            environment_check_deadline: Duration::from_secs(10),
            blob_max_bytes: 64 * 1024 * 1024,
            file_limits: FileLimits::DEFAULT,
            display_name,
            key_store_backend,
        }
    }
}

/// Validated runtime configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeConfig(RuntimeConfigParts);

impl RuntimeConfig {
    /// Validates the parts.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] naming the field for a zero bound or deadline. No side effects.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub fn try_new(mut parts: RuntimeConfigParts) -> Result<Self, Error> {
        let bounds = [
            ("max_open_sessions", parts.max_open_sessions),
            ("max_executing_sessions", parts.max_executing_sessions),
            ("model_calls_per_profile", parts.model_calls_per_profile),
            ("process_slots", parts.process_slots),
            ("provider_cache", parts.provider_cache),
            ("trash_purge_per_tick", parts.trash_purge_per_tick),
            ("blob_gc_sessions_per_pass", parts.blob_gc_sessions_per_pass),
            ("blob_gc_lookups_per_pass", parts.blob_gc_lookups_per_pass),
        ];
        if let Some((field, _)) = bounds.iter().find(|(_, value)| *value == 0) {
            return Err(invalid(field));
        }
        let deadlines = [
            ("actor_idle_close", parts.actor_idle_close),
            ("idle_sweep", parts.idle_sweep),
            ("restart_window", parts.restart_window),
            ("actor_shutdown_deadline", parts.actor_shutdown_deadline),
            ("store_op_deadline", parts.store_op_deadline),
            ("janitor_interval", parts.janitor_interval),
            ("blob_gc_interval", parts.blob_gc_interval),
            ("blob_gc_grace", parts.blob_gc_grace),
            ("blob_gc_open_deadline", parts.blob_gc_open_deadline),
            ("catalog_ttl", parts.catalog_ttl),
            ("catalog_fetch_timeout", parts.catalog_fetch_timeout),
            ("catalog_min_refresh", parts.catalog_min_refresh),
            (
                "environment_capture_deadline",
                parts.environment_capture_deadline,
            ),
            (
                "environment_check_deadline",
                parts.environment_check_deadline,
            ),
        ];
        if let Some((field, _)) = deadlines.iter().find(|(_, value)| value.is_zero()) {
            return Err(invalid(field));
        }
        if parts.nofile_per_session == 0 {
            return Err(invalid("nofile_per_session"));
        }
        if parts.blob_max_bytes == 0 {
            return Err(invalid("blob_max_bytes"));
        }
        parts.actor = ActorConfig::try_new(ActorConfigParts {
            blob_gc_grace: parts.blob_gc_grace,
            blob_gc_lookups_on_open: parts.blob_gc_lookups_per_pass,
            blob_gc_open_deadline: parts.blob_gc_open_deadline,
            ..*parts.actor.parts()
        })
        .map_err(|source| {
            master_runtime_err!(
                Invalid { field: "actor" },
                "runtime config value is invalid",
                source
            )
        })?;
        Ok(Self(parts))
    }

    /// Returns the validated values.
    pub const fn parts(&self) -> &RuntimeConfigParts {
        &self.0
    }

    /// Lowers `max_open_sessions` to `max`, as the open-file limit check does.
    pub(crate) fn with_max_open_sessions(mut self, max: usize) -> Self {
        self.0.max_open_sessions = max;
        self
    }

    /// Returns the model catalogue cache timing.
    pub(crate) const fn catalog_timing(&self) -> CatalogTiming {
        CatalogTiming {
            ttl: self.0.catalog_ttl,
            fetch_timeout: self.0.catalog_fetch_timeout,
            min_refresh: self.0.catalog_min_refresh,
        }
    }

    /// Returns the capacities exposed to the protocol endpoint.
    pub(crate) const fn capacities(&self) -> RuntimeCapacities {
        RuntimeCapacities::from_parts(&self.0)
    }
}

fn invalid(field: &'static str) -> Error {
    master_runtime_err!(Invalid { field }, "runtime config value is invalid")
}
