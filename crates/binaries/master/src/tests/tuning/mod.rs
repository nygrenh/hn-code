//! The `[runtime]` and `[endpoint]` sections of `master.toml`: defaults, overrides and
//! refusals that name the key.
use crate::prelude::*;

use std::{path::PathBuf, time::Duration};

use catalog::{KeyStoreBackend, MasterDisplayName, ProviderKind};
use master_endpoint::EndpointConfigParts;
use master_runtime::{RuntimeConfig, RuntimeConfigParts};

use crate::config::{DEFAULT_NAME, FileConfig, Overrides, Settings};

fn resolve(text: &str) -> Result<Settings, Error> {
    let file = FileConfig::parse(text)?;
    Settings::resolve(PathBuf::from("/srv/hn-code"), Overrides::default(), file)
}

fn defaults() -> (RuntimeConfigParts, EndpointConfigParts) {
    let name = MasterDisplayName::try_from(DEFAULT_NAME).unwrap();
    (
        RuntimeConfigParts::new(name, KeyStoreBackend::File),
        EndpointConfigParts::new(DEFAULT_NAME, Vec::new()),
    )
}

#[test]
fn absent_sections_keep_the_compiled_defaults() {
    let settings = resolve("").unwrap();
    let (runtime, endpoint) = defaults();
    assert_eq!(settings.runtime().parts(), &runtime);
    let served = settings.endpoint(Vec::new(), Vec::new()).unwrap();
    assert_eq!(served.parts(), &endpoint);
    let empty = resolve("[runtime]\n[endpoint]\n").unwrap();
    assert_eq!(empty.runtime().parts(), &runtime);
}

#[test]
fn given_keys_override_only_their_values() {
    let settings = resolve(
        "[runtime]\nmax_open_sessions = 10\nmax_executing_sessions = 2\n\
         actor_idle_close_s = 7\nblob_gc_open_deadline_s = 5\nrestart_backoff_s = [1, 2, 3]\nnofile_reserved = 64\n\
         catalog_ttl_s = 600\ncatalog_fetch_timeout_s = 5\ncatalog_min_refresh_s = 20\n\
         [endpoint]\nmax_connections = 5\nmax_connections_per_device = 5\n\
         drain_deadline_s = 1\noutbound_bytes = 1024\nmin_idle_ms = 60000\n",
    )
    .unwrap();
    let (mut runtime, mut endpoint) = defaults();
    runtime.max_open_sessions = 10;
    runtime.max_executing_sessions = 2;
    runtime.actor_idle_close = Duration::from_secs(7);
    runtime.blob_gc_open_deadline = Duration::from_secs(5);
    runtime.restart_backoff = [1, 2, 3].map(Duration::from_secs);
    runtime.nofile_reserved = 64;
    runtime.catalog_ttl = Duration::from_secs(600);
    runtime.catalog_fetch_timeout = Duration::from_secs(5);
    runtime.catalog_min_refresh = Duration::from_secs(20);
    // Validation copies the blob collection keys into the actor config.
    let runtime = RuntimeConfig::try_new(runtime).unwrap();
    assert_eq!(settings.runtime(), &runtime);
    endpoint.max_connections = 5;
    endpoint.max_connections_per_device = 5;
    endpoint.drain_deadline = Duration::from_secs(1);
    endpoint.outbound_bytes = 1024;
    endpoint.min_idle_ms = 60_000;
    endpoint.endpoints = vec![String::from("ws://127.0.0.1:1")];
    endpoint.provider_kinds = vec![ProviderKind::OpenRouter];
    let served = settings
        .endpoint(endpoint.endpoints.clone(), endpoint.provider_kinds.clone())
        .unwrap();
    assert_eq!(served.parts(), &endpoint);
}

#[test]
fn invalid_values_fail_naming_the_key() {
    let rows = [
        (
            "[runtime]\nmax_open_sessions = 0\n",
            "[runtime] max_open_sessions is invalid",
        ),
        (
            "[runtime]\nnofile_per_session = 0\n",
            "[runtime] nofile_per_session is invalid",
        ),
        (
            "[runtime]\nidle_sweep_s = 0\n",
            "[runtime] idle_sweep_s is invalid",
        ),
        (
            "[runtime]\nblob_gc_grace_s = 0\n",
            "[runtime] blob_gc_grace_s is invalid",
        ),
        (
            "[runtime]\nblob_gc_open_deadline_s = 0\n",
            "[runtime] blob_gc_open_deadline_s is invalid",
        ),
        (
            "[runtime]\nblob_gc_open_deadline_s = 99999999999\n",
            "[runtime] blob_gc_open_deadline_s is out of range",
        ),
        (
            "[runtime]\ncatalog_ttl_s = 0\n",
            "[runtime] catalog_ttl_s is invalid",
        ),
        (
            "[runtime]\ncatalog_fetch_timeout_s = 0\n",
            "[runtime] catalog_fetch_timeout_s is invalid",
        ),
        (
            "[runtime]\ncatalog_min_refresh_s = 0\n",
            "[runtime] catalog_min_refresh_s is invalid",
        ),
        (
            "[runtime]\ncatalog_ttl_s = 99999999999\n",
            "[runtime] catalog_ttl_s is out of range",
        ),
        (
            "[runtime]\nprocess_slots = 99999999999\n",
            "[runtime] process_slots is out of range",
        ),
        (
            "[runtime]\nrestart_backoff_s = [1, 2, 99999999999]\n",
            "[runtime] restart_backoff_s is out of range",
        ),
        (
            "[runtime]\nmax_open_sessions = 2\nmax_executing_sessions = 3\n",
            "[runtime] max_executing_sessions exceeds max_open_sessions",
        ),
        (
            "[endpoint]\nhello_deadline_s = 0\n",
            "[endpoint] hello_deadline_s is invalid",
        ),
        (
            "[endpoint]\nmin_idle_ms = 1000000\n",
            "[endpoint] min_idle_ms is invalid",
        ),
        (
            "[endpoint]\npairing_attempts = 0\n",
            "[endpoint] pairing_attempts is invalid",
        ),
        (
            "[endpoint]\nupload_ttl_s = 99999999999\n",
            "[endpoint] upload_ttl_s is out of range",
        ),
        (
            "[endpoint]\nmax_connections = 4\nmax_connections_per_device = 5\n",
            "[endpoint] max_connections_per_device exceeds max_connections",
        ),
        (
            "[endpoint]\nmax_staged_uploads = 1\nmax_staged_per_device = 2\n",
            "[endpoint] max_staged_per_device exceeds max_staged_uploads",
        ),
    ];
    for (text, expected) in rows {
        let error = resolve(text).map(drop).unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::Config), "{text}: {error}");
        assert!(error.to_string().contains(expected), "{text}: {error}");
    }
}

#[test]
fn unknown_keys_and_wrong_types_are_refused_by_name() {
    let rows = [
        ("[runtime]\nmax_open_session = 1\n", "max_open_session"),
        ("[runtime]\nactor_idle_close = 5\n", "actor_idle_close"),
        ("[runtime]\ncatalog_ttl = 5\n", "catalog_ttl"),
        ("[runtime]\ndisplay_name = \"x\"\n", "display_name"),
        ("[endpoint]\nmaster_name = \"x\"\n", "master_name"),
        ("[endpoint]\nendpoints = []\n", "endpoints"),
        ("[network]\nmax_connections = 1\n", "network"),
        ("[runtime]\nmax_open_sessions = -1\n", "invalid value"),
        ("[runtime]\nrestart_backoff_s = [1, 2]\n", "invalid length"),
    ];
    for (text, expected) in rows {
        let error = FileConfig::parse(text).unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::Config), "{text}: {error}");
        assert!(error.to_string().contains(expected), "{text}: {error}");
    }
}
