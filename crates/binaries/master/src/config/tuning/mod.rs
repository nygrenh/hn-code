//! The `[runtime]` and `[endpoint]` sections of `master.toml`: optional bounds and
//! deadlines over the compiled defaults. Durations are whole seconds in `*_s` keys.
use crate::prelude::*;

use std::time::Duration;

use master_endpoint::EndpointConfigParts;
use master_runtime::RuntimeConfigParts;
use serde::Deserialize;

use super::CONFIG_FILE;

/// Largest count accepted for a connection, session, slot or frame bound.
const MAX_COUNT: u64 = 1 << 24;
/// Largest byte or descriptor bound accepted.
const MAX_WIDE: u64 = 1 << 40;
/// Longest deadline or interval accepted, so deadline arithmetic cannot overflow.
const MAX_SECONDS: u64 = 365 * 24 * 60 * 60;

/// A `[table] key` refused for a value out of range.
fn out_of_range(table: &str, key: &str) -> Error {
    master_err!(
        Config,
        format!("{CONFIG_FILE} [{table}] {key} is out of range")
    )
}

/// Declares one section: its optional TOML keys and how they overwrite the parts.
/// `counts` convert to their field type below [`MAX_COUNT`]; `wide` are `u64` fields below
/// [`MAX_WIDE`]; `bytes` convert below [`MAX_WIDE`]; `seconds` keys set a `Duration` field
/// and `backoffs` an array of three.
macro_rules! section {
    (
        $(#[$meta:meta])*
        $name:ident => $parts:ty, $table:literal {
            counts { $($count:ident: $count_ty:ty),* $(,)? }
            wide { $($wide:ident),* $(,)? }
            bytes { $($byte:ident: $byte_ty:ty),* $(,)? }
            seconds { $($secs:ident => $secs_field:ident),* $(,)? }
            backoffs { $($waits:ident => $waits_field:ident),* $(,)? }
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
        #[serde(deny_unknown_fields)]
        pub(crate) struct $name {
            $($count: Option<u64>,)*
            $($wide: Option<u64>,)*
            $($byte: Option<u64>,)*
            $($secs: Option<u64>,)*
            $($waits: Option<[u64; 3]>,)*
        }

        impl $name {
            /// Overwrites the parts with the given keys.
            ///
            /// # Errors
            ///
            /// `Config` naming the first key out of range.
            pub(crate) fn apply(&self, parts: &mut $parts) -> Result<(), Error> {
                $(if let Some(value) = self.$count {
                    parts.$count = (value <= MAX_COUNT)
                        .then(|| <$count_ty>::try_from(value).ok())
                        .flatten()
                        .ok_or_else(|| out_of_range($table, stringify!($count)))?;
                })*
                $(if let Some(value) = self.$wide {
                    if value > MAX_WIDE {
                        return Err(out_of_range($table, stringify!($wide)));
                    }
                    parts.$wide = value;
                })*
                $(if let Some(value) = self.$byte {
                    parts.$byte = (value <= MAX_WIDE)
                        .then(|| <$byte_ty>::try_from(value).ok())
                        .flatten()
                        .ok_or_else(|| out_of_range($table, stringify!($byte)))?;
                })*
                $(if let Some(value) = self.$secs {
                    if value > MAX_SECONDS {
                        return Err(out_of_range($table, stringify!($secs)));
                    }
                    parts.$secs_field = Duration::from_secs(value);
                })*
                $(if let Some(values) = self.$waits {
                    if values.iter().any(|value| *value > MAX_SECONDS) {
                        return Err(out_of_range($table, stringify!($waits)));
                    }
                    parts.$waits_field = values.map(Duration::from_secs);
                })*
                Ok(())
            }

            /// The TOML key of a parts field, as validation errors name it.
            fn key(field: &str) -> String {
                $(if field == stringify!($secs_field) {
                    return String::from(stringify!($secs));
                })*
                $(if field == stringify!($waits_field) {
                    return String::from(stringify!($waits));
                })*
                field.to_owned()
            }
        }
    };
}

section! {
    /// `[runtime]`: the master runtime's bounds and deadlines.
    RuntimeSection => RuntimeConfigParts, "runtime" {
        counts {
            max_open_sessions: usize,
            max_executing_sessions: usize,
            model_calls_per_profile: usize,
            process_slots: usize,
            trash_purge_per_tick: usize,
            blob_gc_sessions_per_pass: usize,
            blob_gc_lookups_per_pass: usize,
            provider_cache: usize,
        }
        wide { nofile_per_session, nofile_reserved, blob_max_bytes }
        bytes {}
        seconds {
            actor_idle_close_s => actor_idle_close,
            idle_sweep_s => idle_sweep,
            restart_window_s => restart_window,
            actor_shutdown_deadline_s => actor_shutdown_deadline,
            store_op_deadline_s => store_op_deadline,
            janitor_interval_s => janitor_interval,
            blob_gc_interval_s => blob_gc_interval,
            blob_gc_grace_s => blob_gc_grace,
            blob_gc_open_deadline_s => blob_gc_open_deadline,
            workspace_remove_deadline_s => workspace_remove_deadline,
            catalog_ttl_s => catalog_ttl,
            catalog_fetch_timeout_s => catalog_fetch_timeout,
            catalog_min_refresh_s => catalog_min_refresh,
        }
        backoffs { restart_backoff_s => restart_backoff }
    }
}

section! {
    /// `[endpoint]`: the protocol endpoint's bounds and deadlines.
    EndpointSection => EndpointConfigParts, "endpoint" {
        counts {
            max_connections: usize,
            max_unpaired: usize,
            max_connections_per_device: usize,
            min_idle_ms: u32,
            max_inflight: usize,
            max_subscriptions: usize,
            outbound_frames: usize,
            sub_backlog_frames: usize,
            pairing_attempts: u32,
            invalid_frame_limit: usize,
            max_staged_uploads: usize,
            max_staged_per_device: usize,
        }
        wide {}
        bytes { outbound_bytes: usize }
        seconds {
            handshake_deadline_s => handshake_deadline,
            hello_deadline_s => hello_deadline,
            unpaired_deadline_s => unpaired_deadline,
            request_deadline_s => request_deadline,
            write_deadline_s => write_deadline,
            drain_deadline_s => drain_deadline,
            pairing_window_s => pairing_window,
            invalid_frame_window_s => invalid_frame_window,
            upload_ttl_s => upload_ttl,
            upload_sweep_period_s => upload_sweep_period,
        }
        backoffs {}
    }
}

impl RuntimeSection {
    /// Checks the bounds that relate keys to each other, after the parts validated.
    ///
    /// # Errors
    ///
    /// `Config` naming the inconsistent key.
    pub(crate) fn check_consistent(parts: &RuntimeConfigParts) -> Result<(), Error> {
        if parts.max_executing_sessions > parts.max_open_sessions {
            return Err(master_err!(
                Config,
                format!("{CONFIG_FILE} [runtime] max_executing_sessions exceeds max_open_sessions")
            ));
        }
        Ok(())
    }

    /// The `[runtime]` error of a field `RuntimeConfig::try_new` refused.
    pub(crate) fn invalid(error: master_runtime::Error) -> Error {
        let key = match error.kind() {
            master_runtime::ErrorKind::Invalid { field } => Self::key(field),
            _ => return master_err!(Config, "runtime configuration is invalid", error),
        };
        master_err!(
            Config,
            format!("{CONFIG_FILE} [runtime] {key} is invalid"),
            error
        )
    }
}

impl EndpointSection {
    /// Checks the bounds that relate keys to each other, after the parts validated.
    ///
    /// # Errors
    ///
    /// `Config` naming the inconsistent key.
    pub(crate) fn check_consistent(parts: &EndpointConfigParts) -> Result<(), Error> {
        let inconsistent = |key: &str, other: &str| {
            master_err!(
                Config,
                format!("{CONFIG_FILE} [endpoint] {key} exceeds {other}")
            )
        };
        if parts.max_connections_per_device > parts.max_connections {
            return Err(inconsistent(
                "max_connections_per_device",
                "max_connections",
            ));
        }
        if parts.max_staged_per_device > parts.max_staged_uploads {
            return Err(inconsistent("max_staged_per_device", "max_staged_uploads"));
        }
        Ok(())
    }

    /// The `[endpoint]` error of a field `EndpointConfig::try_new` refused.
    pub(crate) fn invalid(error: master_endpoint::Error) -> Error {
        let key = match error.kind() {
            master_endpoint::ErrorKind::Invalid { field } => Self::key(field),
            _ => return master_err!(Config, "endpoint configuration is invalid", error),
        };
        master_err!(
            Config,
            format!("{CONFIG_FILE} [endpoint] {key} is invalid"),
            error
        )
    }
}
