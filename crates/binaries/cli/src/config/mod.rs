//! Where the CLI keeps its files and how long it waits.
use crate::prelude::*;

use std::path::{Path, PathBuf};
use std::time::Duration;

use client_runtime::re_exports::ClientConfig;
use client_runtime::re_exports::view::ConflictPolicy;
use client_runtime::{AttentionFeed, RuntimeConfig};
use client_state::re_exports::IdempotencyKey;

/// The client database inside the config directory, shared with the GUI.
const CLIENT_DB: &str = "client.db";
/// Key-store directory inside the config directory.
const KEYS_DIR: &str = "keys";

/// Resolved settings of one invocation.
#[derive(Clone, Debug)]
pub(crate) struct Settings {
    dir: PathBuf,
    timeout: Duration,
    attention: AttentionFeed,
    conflict: ConflictPolicy,
    idempotency_key: Option<IdempotencyKey>,
    json: bool,
    /// `--master`: only the master it names connects on start.
    master: Option<String>,
}

impl Settings {
    /// Settings from `--config-dir`/`HN_CODE_CONFIG_DIR`, else the platform default.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Config`] when no directory is given and none can be derived
    /// from the environment.
    pub(crate) fn resolve(dir: Option<PathBuf>, timeout: Duration) -> Result<Self, Error> {
        let dir = match dir {
            Some(dir) => dir,
            None => default_dir().ok_or_else(|| {
                cli_err!(
                    Config,
                    "no config directory: set HN_CODE_CONFIG_DIR or --config-dir"
                )
            })?,
        };
        Ok(Self {
            dir,
            timeout,
            attention: AttentionFeed::Off,
            conflict: ConflictPolicy::Discard,
            idempotency_key: None,
            json: false,
            master: None,
        })
    }

    /// Follows the attention feed, for the interactive UI's notifications.
    /// One-shot commands keep the default, [`AttentionFeed::Off`].
    #[must_use]
    pub(crate) const fn with_attention(mut self, attention: AttentionFeed) -> Self {
        self.attention = attention;
        self
    }

    /// How a revision conflict is handled: one-shot commands discard
    /// (exit 12) or, with `--rebase`, rebase; the inline UI asks.
    #[must_use]
    pub(crate) const fn with_conflict(mut self, conflict: ConflictPolicy) -> Self {
        self.conflict = conflict;
        self
    }

    /// The caller's key for the one change this invocation sends.
    #[must_use]
    pub(crate) const fn with_idempotency_key(mut self, key: Option<IdempotencyKey>) -> Self {
        self.idempotency_key = key;
        self
    }

    /// Prints warnings as JSON on stderr, as `--json` asks.
    #[must_use]
    pub(crate) const fn with_json(mut self, json: bool) -> Self {
        self.json = json;
        self
    }

    /// Connects only the master `wanted` names (a label or an id prefix) on start.
    #[must_use]
    pub(crate) fn with_master(mut self, wanted: Option<String>) -> Self {
        self.master = wanted;
        self
    }

    /// The `--master` selection, if any.
    pub(crate) fn master(&self) -> Option<&str> {
        self.master.as_deref()
    }

    /// Whether `--json` was given.
    pub(crate) const fn json(&self) -> bool {
        self.json
    }

    /// The caller's idempotency key, if any.
    pub(crate) const fn idempotency_key(&self) -> Option<IdempotencyKey> {
        self.idempotency_key
    }

    /// The config directory.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// `client.db`: master registry, durable outbox and offline cache.
    pub(crate) fn client_db_path(&self) -> PathBuf {
        self.dir.join(CLIENT_DB)
    }

    /// The device key store.
    pub(crate) fn keys_path(&self) -> PathBuf {
        self.dir.join(KEYS_DIR)
    }

    /// Deadline of connecting and of each request.
    pub(crate) const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Runtime settings for a CLI device.
    pub(crate) fn runtime(&self) -> RuntimeConfig {
        RuntimeConfig {
            client: ClientConfig {
                client_kind: String::from("cli"),
                client_name: String::from("hn-code"),
                client_build: String::from(env!("CARGO_PKG_VERSION")),
                request_deadline: self.timeout,
                connect_deadline: self.timeout,
                conflict_policy: self.conflict,
                ..ClientConfig::default()
            },
            attention: self.attention,
            ..RuntimeConfig::default()
        }
    }
}

/// `$XDG_CONFIG_HOME/hn-code`, `~/.config/hn-code`, or `%APPDATA%\hn-code` on Windows.
fn default_dir() -> Option<PathBuf> {
    let from = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        return from("APPDATA").map(|dir| dir.join("hn-code"));
    }
    from("XDG_CONFIG_HOME")
        .map(|dir| dir.join("hn-code"))
        .or_else(|| from("HOME").map(|home| home.join(".config").join("hn-code")))
}

/// The name this device pairs under when none is given: the machine's host name.
pub(crate) fn default_device_name() -> String {
    host_name()
        .map(|name| name.trim().chars().take(64).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| String::from("hn-code-cli"))
}

/// The host name from the operating system, not from an environment variable a
/// shell may not export.
fn host_name() -> Option<String> {
    if let Some(name) = std::env::var_os("COMPUTERNAME").and_then(|name| name.into_string().ok())
        && cfg!(windows)
    {
        return Some(name);
    }
    ["/proc/sys/kernel/hostname", "/etc/hostname"]
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            let output = std::process::Command::new("hostname").output().ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
        })
        .or_else(|| std::env::var("HOSTNAME").ok())
}
