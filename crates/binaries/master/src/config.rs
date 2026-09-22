#![allow(
    unused_imports,
    reason = "this module defines PairingCode, open_master, and run_master, the items the prelude re-exports"
)]
use crate::prelude::*;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::BTreeMap,
    env::VarError,
    fmt,
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use agent::ModelProvider;
use agent_openai::{OpenAiConfig, model_provider};
use key_store::{FileKeyStore, KeyStore, OsKeyStore};
use master_services::MasterService;
use observe_base::tracing::{error, info};
use protocol::{ModelProfile, ModelProfileConfiguration, ModelProviderKind};
use session_sqlite::SqliteSessionRepository;
use transport_server::{ServerTransport, TransportConfig};

use crate::connection::*;
use crate::{Error, ErrorKind};

/// Default maximum number of simultaneously handled client connections.
pub const DEFAULT_MAX_CONNECTIONS: usize = 64;

pub(crate) const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const DEFAULT_MODEL_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const TOOL_CANCELLATION_CLEANUP_TIMEOUT: Duration = Duration::from_secs(35);
pub(crate) const HANDLER_CLEANUP_SUPERVISOR_TIMEOUT: Duration = Duration::from_secs(70);
pub(crate) const RESUME_PAGE_EVENTS: usize = 32;
pub(crate) const HISTORY_WINDOW_EVENTS: usize = 40;
/// A worker wakes promptly after acceptance while still polling finite
/// intervals so a missed notification cannot strand durable work.
pub(crate) const QUEUE_WORKER_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Lease duration for one claimed queue item. Must exceed
/// `MAX_QUEUE_EXECUTE_TIMEOUT_MS` so an active claim cannot outlive its
/// owner between polling turns.
pub(crate) const QUEUE_ITEM_CLAIM_LEASE: Duration = Duration::from_secs(10 * 60);
/// Cadence of the worker-ownership heartbeat, both between idle polling
/// turns and (via a concurrent renewal) during a long-running claim.
pub(crate) const QUEUE_WORKER_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
/// Staleness threshold for the singleton worker-ownership lease. A live
/// master renews well within this window, so this only ever elapses when a
/// prior master died without releasing the lease, at which point a new
/// master safely reclaims it instead of failing forever.
pub(crate) const QUEUE_WORKER_HEARTBEAT_LEASE: Duration = Duration::from_secs(30);
pub(crate) const QUEUE_SUBSCRIBER_CAPACITY: usize = 32;
pub(crate) const DEFAULT_FILE_KEY_STORE_PATH: &str = ".tau/keys";
pub(crate) const KEY_STORE_BACKEND_ENV: &str = "TAU_KEY_STORE_BACKEND";
pub(crate) const KEY_STORE_PATH_ENV: &str = "TAU_KEY_STORE";

#[cfg(test)]
pub(crate) static FAIL_MODEL_PROFILE_CONFIG_APPLY: AtomicBool = AtomicBool::new(false);

/// Resource and deadline limits for a [`MasterEndpoint`].
///
/// The connection limit applies to handshakes and active handlers together:
/// an accepted connection owns one permit until its supervised task exits.
/// Shutdown first stops accepting, then asks handlers to close and waits for
/// them for `shutdown_timeout`. Remaining handlers are aborted when that
/// deadline expires.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MasterConfig {
    pub(crate) max_connections: usize,
    pub(crate) io_timeout: Duration,
    pub(crate) shutdown_timeout: Duration,
    pub(crate) model_timeout: Duration,
}

impl MasterConfig {
    /// Creates a configuration with the default finite I/O and drain limits.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Lifecycle`] when `max_connections` is zero.
    /// No state is constructed and no external work is performed on error.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for any `max_connections` value.
    pub fn new(max_connections: usize) -> Result<Self, Error> {
        if max_connections == 0 {
            return Err(master_err!(
                Lifecycle,
                "master connection limit must be positive"
            ));
        }
        Ok(Self {
            max_connections,
            io_timeout: DEFAULT_IO_TIMEOUT,
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
            model_timeout: DEFAULT_MODEL_TIMEOUT,
        })
    }

    /// Sets the finite per-operation transport deadline.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Lifecycle`] when `timeout` is zero. The existing
    /// configuration is returned unchanged on error.
    ///
    /// # Panics
    ///
    /// This builder does not panic for any duration.
    pub fn with_io_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(master_err!(
                Lifecycle,
                "master I/O timeout must be positive"
            ));
        }
        self.io_timeout = timeout;
        Ok(self)
    }

    /// Sets the finite shutdown drain deadline.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Lifecycle`] when `timeout` is zero. The existing
    /// configuration is returned unchanged on error.
    ///
    /// # Panics
    ///
    /// This builder does not panic for any duration.
    pub fn with_shutdown_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(master_err!(
                Lifecycle,
                "master shutdown timeout must be positive"
            ));
        }
        self.shutdown_timeout = timeout;
        Ok(self)
    }

    /// Sets the finite model completion deadline.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Lifecycle`] when `timeout` is zero. The existing
    /// configuration is returned unchanged on error.
    ///
    /// # Panics
    ///
    /// This builder does not panic for any duration.
    pub fn with_model_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(master_err!(
                Lifecycle,
                "master model timeout must be positive"
            ));
        }
        self.model_timeout = timeout;
        Ok(self)
    }

    pub const fn max_connections(self) -> usize {
        self.max_connections
    }

    pub const fn io_timeout(self) -> Duration {
        self.io_timeout
    }

    pub const fn shutdown_timeout(self) -> Duration {
        self.shutdown_timeout
    }

    pub const fn model_timeout(self) -> Duration {
        self.model_timeout
    }
}

impl Default for MasterConfig {
    fn default() -> Self {
        Self {
            max_connections: DEFAULT_MAX_CONNECTIONS,
            io_timeout: DEFAULT_IO_TIMEOUT,
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
            model_timeout: DEFAULT_MODEL_TIMEOUT,
        }
    }
}

/// Opens the master session service and initializes its SQLite repository.
///
/// The caller owns the deadline for this operation; the repository connection
/// setup may perform blocking database work through its async adapter. Dropping
/// the future cancels startup before a service is returned and does not commit a
/// session mutation. No background task is retained by this function.
///
/// # Errors
///
/// Returns [`ErrorKind::Startup`] when the repository cannot be initialized.
///
/// # Cancellation
///
/// Cancellation is observed at the repository's async I/O points. No service
/// is returned after cancellation, and no session write is partially committed
/// by this function.
pub async fn open_master(
    database_url: &str,
) -> Result<MasterService<SqliteSessionRepository>, Error> {
    let repository = SqliteSessionRepository::connect(database_url)
        .await
        .map_err(|error| {
            master_err!(
                Startup,
                "failed to initialize the session repository",
                error,
            )
        })?;
    Ok(MasterService::new(repository))
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelConfigFile {
    default_profile: String,
    profiles: BTreeMap<String, ModelConfigProfile>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelConfigProfile {
    provider: ConfiguredProviderKind,
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credential: Option<String>,
    base_url: Option<String>,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ConfiguredProviderKind {
    OpenAiCompatible,
    OpenRouter,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelCredentialsFile {
    #[serde(default)]
    credentials: BTreeMap<String, ModelCredential>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelCredential {
    api_key: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelProfileTransactionJournal {
    config_path: PathBuf,
    credentials_path: PathBuf,
    config: String,
    credentials: String,
}

impl fmt::Debug for ModelProfileTransactionJournal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModelProfileTransactionJournal")
            .field("config_path", &self.config_path)
            .field("credentials_path", &self.credentials_path)
            .field("config", &"[REDACTED]")
            .field("credentials", &"[REDACTED]")
            .finish()
    }
}

impl fmt::Debug for ModelCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ModelCredential { api_key: [REDACTED] }")
    }
}

impl ConfiguredProviderKind {
    const fn wire_kind(self) -> ModelProviderKind {
        match self {
            Self::OpenAiCompatible => ModelProviderKind::OpenAiCompatible,
            Self::OpenRouter => ModelProviderKind::OpenRouter,
        }
    }
}

pub(crate) struct ConfiguredModelProfile {
    provider: ModelProviderKind,
    model: String,
    model_provider: Arc<dyn ModelProvider>,
}

pub(crate) struct ModelProfileRegistry {
    pub(crate) default_profile: String,
    pub(crate) profiles: BTreeMap<String, ConfiguredModelProfile>,
}

impl ModelProfileRegistry {
    pub(crate) fn provider(&self, alias: &str) -> Option<&Arc<dyn ModelProvider>> {
        self.profiles
            .get(alias)
            .map(|profile| &profile.model_provider)
    }

    pub(crate) fn contains(&self, alias: &str) -> bool {
        self.profiles.contains_key(alias)
    }

    pub(crate) fn default_provider(&self) -> Result<Arc<dyn ModelProvider>, Error> {
        self.provider(&self.default_profile)
            .cloned()
            .ok_or_else(|| master_err!(Startup, "configured default model profile is unavailable"))
    }

    /// A registry with no configured profiles. Startup uses this when neither
    /// `TAU_MODEL_CONFIG` nor `TAU_OPENAI_API_KEY` is set; profiles are then
    /// added live via `AddModelProfile`/`AddOpenRouterModelProfile`.
    pub(crate) fn empty() -> Self {
        Self {
            default_profile: String::new(),
            profiles: BTreeMap::new(),
        }
    }

    pub(crate) fn wire_profiles(&self, active: Option<&str>) -> Vec<ModelProfile> {
        self.profiles
            .iter()
            .map(|(alias, profile)| ModelProfile {
                alias: alias.clone(),
                provider: profile.provider,
                model: profile.model.clone(),
                active: active == Some(alias.as_str()),
            })
            .collect()
    }

    pub(crate) fn implicit(provider: Arc<dyn ModelProvider>) -> Self {
        Self {
            default_profile: "default".to_owned(),
            profiles: BTreeMap::from([(
                "default".to_owned(),
                ConfiguredModelProfile {
                    provider: ModelProviderKind::OpenAiCompatible,
                    model: "configured".to_owned(),
                    model_provider: provider,
                },
            )]),
        }
    }
}

pub(crate) async fn model_profile_registry_from_env(
    task_owner: &MasterTaskOwner,
) -> Result<ModelProfileRegistry, Error> {
    match optional_environment_value("TAU_MODEL_CONFIG")? {
        Some(path) => {
            let credentials =
                optional_environment_value("TAU_MODEL_CREDENTIALS")?.map(PathBuf::from);
            run_owned_profile_task(task_owner, move || {
                model_profile_registry_from_file(PathBuf::from(path), credentials)
            })
            .await
        }
        None => match openai_provider_from_env()? {
            Some(provider) => Ok(ModelProfileRegistry::implicit(provider)),
            None => Ok(ModelProfileRegistry::empty()),
        },
    }
}

pub(crate) fn model_profile_registry_from_file(
    path: PathBuf,
    credentials_path: Option<PathBuf>,
) -> Result<ModelProfileRegistry, Error> {
    if let Some(credentials_path) = credentials_path.as_deref() {
        return with_model_profile_lock(&path.clone(), || {
            recover_model_profile_transaction(&path, credentials_path)?;
            model_profile_registry_from_file_unlocked(path, Some(credentials_path.to_owned()))
        });
    }
    model_profile_registry_from_file_unlocked(path, None)
}

pub(crate) fn model_profile_registry_from_file_unlocked(
    path: PathBuf,
    credentials_path: Option<PathBuf>,
) -> Result<ModelProfileRegistry, Error> {
    let content = std::fs::read_to_string(&path).map_err(|error| {
        master_err!(Startup, "failed to read model profile configuration", error,)
    })?;
    let file: ModelConfigFile = toml::from_str(&content)
        .map_err(|error| master_err!(Startup, "model profile configuration is invalid", error,))?;
    if file.default_profile.is_empty() || !file.profiles.contains_key(&file.default_profile) {
        return Err(master_err!(
            Startup,
            "model profile default is not configured"
        ));
    }
    let credentials = match credentials_path {
        Some(path) => read_model_credentials(&path)?,
        None => ModelCredentialsFile::default(),
    };
    let mut profiles = BTreeMap::new();
    for (alias, profile) in file.profiles {
        validate_profile_alias(&alias)?;
        let api_key = match (
            profile.credential.as_deref(),
            profile.api_key_env.as_deref(),
        ) {
            (Some(alias), None) => credentials
                .credentials
                .get(alias)
                .map(|value| value.api_key.clone())
                .ok_or_else(|| {
                    master_err!(Startup, "configured model profile API key is unavailable")
                })?,
            (None, Some(name)) => optional_environment_value(name)?.ok_or_else(|| {
                master_err!(Startup, "configured model profile API key is unavailable")
            })?,
            _ => {
                return Err(master_err!(
                    Startup,
                    "configured model profile credential is invalid"
                ));
            }
        };
        let config = openai_config(
            profile.provider,
            api_key,
            profile.model.clone(),
            profile.base_url,
        )?;
        let provider = model_provider(config)
            .map_err(|error| master_err!(Startup, "failed to initialize model provider", error,))?;
        let old = profiles.insert(
            alias,
            ConfiguredModelProfile {
                provider: profile.provider.wire_kind(),
                model: profile.model,
                model_provider: provider,
            },
        );
        debug_assert!(old.is_none(), "BTreeMap profile aliases are unique");
    }
    Ok(ModelProfileRegistry {
        default_profile: file.default_profile,
        profiles,
    })
}

pub(crate) fn read_model_credentials(
    path: &std::path::Path,
) -> Result<ModelCredentialsFile, Error> {
    ensure_private_credentials_file(path)?;
    let content = std::fs::read_to_string(path)
        .map_err(|error| master_err!(Startup, "failed to read model credentials", error,))?;
    toml::from_str(&content)
        .map_err(|error| master_err!(Startup, "model credentials are invalid", error,))
}

pub(crate) fn ensure_private_credentials_file(path: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .map_err(|error| master_err!(Startup, "failed to inspect model credentials", error,))?
            .permissions()
            .mode()
            & 0o777;
        if mode != 0o600 {
            return Err(master_err!(
                Startup,
                "model credentials file permissions are insecure"
            ));
        }
    }
    Ok(())
}

pub(crate) fn configured_model_paths() -> Result<(PathBuf, PathBuf), Error> {
    let config = optional_environment_value("TAU_MODEL_CONFIG")?.ok_or_else(|| {
        master_err!(
            Unavailable,
            "TAU_MODEL_CONFIG is required to add a model profile"
        )
    })?;
    let credentials = optional_environment_value("TAU_MODEL_CREDENTIALS")?.ok_or_else(|| {
        master_err!(
            Unavailable,
            "TAU_MODEL_CREDENTIALS is required to add a model profile"
        )
    })?;
    Ok((PathBuf::from(config), PathBuf::from(credentials)))
}

#[cfg(test)]
pub(crate) fn add_openrouter_model_profile(
    config_path: PathBuf,
    credentials_path: PathBuf,
    alias: String,
    model: String,
    api_key: String,
) -> Result<ModelProfileRegistry, Error> {
    with_model_profile_lock(&config_path.clone(), || {
        recover_model_profile_transaction(&config_path, &credentials_path)?;
        add_openrouter_model_profile_unlocked(config_path, credentials_path, alias, model, api_key)
    })
}

pub(crate) fn add_openrouter_model_profile_unlocked(
    config_path: PathBuf,
    credentials_path: PathBuf,
    alias: String,
    model: String,
    api_key: String,
) -> Result<ModelProfileRegistry, Error> {
    add_model_profile_unlocked(
        config_path,
        credentials_path,
        alias,
        ModelProfileConfiguration::OpenRouter { model },
        api_key,
    )
}

pub(crate) fn add_model_profile_unlocked(
    config_path: PathBuf,
    credentials_path: PathBuf,
    alias: String,
    configuration: ModelProfileConfiguration,
    api_key: String,
) -> Result<ModelProfileRegistry, Error> {
    validate_profile_alias(&alias)?;
    let config_text = std::fs::read_to_string(&config_path).map_err(|error| {
        master_err!(Startup, "failed to read model profile configuration", error,)
    })?;
    let mut config: ModelConfigFile = toml::from_str(&config_text)
        .map_err(|error| master_err!(Startup, "model profile configuration is invalid", error,))?;
    let mut credentials = if credentials_path.exists() {
        read_model_credentials(&credentials_path)?
    } else {
        ModelCredentialsFile::default()
    };
    if config.profiles.contains_key(&alias) || credentials.credentials.contains_key(&alias) {
        return Err(master_err!(
            Unavailable,
            "model profile alias is already configured"
        ));
    }
    let credential = alias.clone();
    let (provider, model, base_url) = match configuration {
        ModelProfileConfiguration::OpenRouter { model } => {
            (ConfiguredProviderKind::OpenRouter, model, None)
        }
        ModelProfileConfiguration::OpenAiCompatible { model, base_url } => (
            ConfiguredProviderKind::OpenAiCompatible,
            model,
            Some(base_url.trim_end_matches('/').to_owned()),
        ),
    };
    config.profiles.insert(
        alias.clone(),
        ModelConfigProfile {
            provider,
            model,
            api_key_env: None,
            credential: Some(credential.clone()),
            base_url,
        },
    );
    if config.default_profile.is_empty() {
        config.default_profile = alias.clone();
    }
    credentials
        .credentials
        .insert(credential, ModelCredential { api_key });
    // Validate provider initialization before changing either durable file.
    let staged_config = toml::to_string_pretty(&config).map_err(|error| {
        master_err!(
            Startup,
            "failed to encode model profile configuration",
            error,
        )
    })?;
    let staged_credentials = toml::to_string_pretty(&credentials)
        .map_err(|error| master_err!(Startup, "failed to encode model credentials", error,))?;
    let staged_registry = model_profile_registry_from_data(&staged_config, &staged_credentials)?;
    write_model_profile_transaction(
        &config_path,
        &credentials_path,
        &staged_config,
        &staged_credentials,
    )?;
    Ok(staged_registry)
}

pub(crate) fn model_profile_journal_path(config_path: &Path) -> PathBuf {
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = config_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tau");
    parent.join(format!(".{file_name}.model-profile.journal"))
}

pub(crate) fn model_profile_lock_path(config_path: &Path) -> PathBuf {
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = config_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tau");
    parent.join(format!(".{file_name}.model-profile.lock"))
}

/// Holds an advisory lock for the profile configuration transaction.
///
/// The lock file is intentionally retained. Advisory locks belong to the
/// opened file description and the operating system releases them when the
/// process exits, so a crash cannot strand a PID file or race another process
/// by unlinking the lock path.
pub(crate) struct ModelProfileLock(std::fs::File);

impl Drop for ModelProfileLock {
    fn drop(&mut self) {
        let _unlock_result = self.0.unlock();
    }
}

pub(crate) fn with_model_profile_lock<T>(
    config_path: &Path,
    action: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let lock_path = model_profile_lock_path(config_path);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| {
            master_err!(
                Startup,
                "failed to open model profile configuration lock",
                error,
            )
        })?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match file.try_lock() {
            Ok(()) => {
                let _lock = ModelProfileLock(file);
                return action();
            }
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(master_err!(
                    Resource,
                    "timed out waiting for model profile configuration lock"
                ));
            }
            Err(std::fs::TryLockError::Error(error)) => {
                return Err(master_err!(
                    Startup,
                    "failed to acquire model profile configuration lock",
                    error,
                ));
            }
        }
    }
}

/// Durable bridge between profile-file publication and session selection.
///
/// The intent contains only retry correlation and the public profile alias;
/// API keys remain exclusively in the private credentials file. It is written
/// before profile mutation and retained until the matching selection event is
/// committed. Startup may replay the two-file journal without a session
/// repository; a matching command retry completes this session-bound intent.
#[derive(serde::Deserialize, serde::Serialize)]
pub(crate) struct ModelProfileSelectionIntent {
    session_id: id_base::Id,
    request_id: id_base::Id,
    command_identity: [u8; 32],
    profile: String,
}

pub(crate) fn model_profile_selection_intent_path(config_path: &Path) -> PathBuf {
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = config_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tau");
    parent.join(format!(".{file_name}.model-profile-selection.intent"))
}

pub(crate) fn begin_model_profile_selection_intent(
    config_path: &Path,
    session_id: id_base::Id,
    request_id: id_base::Id,
    command_identity: id_base::CommandIdentity,
    profile: &str,
) -> Result<(), Error> {
    let path = model_profile_selection_intent_path(config_path);
    let expected = ModelProfileSelectionIntent {
        session_id,
        request_id,
        command_identity: command_identity.into_bytes(),
        profile: profile.to_owned(),
    };
    match std::fs::read_to_string(&path) {
        Ok(content) => {
            let existing: ModelProfileSelectionIntent =
                toml::from_str(&content).map_err(|error| {
                    master_err!(Startup, "model profile selection intent is invalid", error)
                })?;
            if existing.session_id == expected.session_id
                && existing.request_id == expected.request_id
                && existing.command_identity == expected.command_identity
                && existing.profile == expected.profile
            {
                Ok(())
            } else {
                Err(master_err!(
                    Resource,
                    "another model profile selection is awaiting recovery"
                ))
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let contents = toml::to_string(&expected).map_err(|error| {
                master_err!(
                    Startup,
                    "failed to encode model profile selection intent",
                    error
                )
            })?;
            atomic_write(&path, contents.as_bytes(), false)
        }
        Err(error) => Err(master_err!(
            Startup,
            "failed to read model profile selection intent",
            error
        )),
    }
}

pub(crate) fn clear_model_profile_selection_intent(
    config_path: &Path,
    session_id: id_base::Id,
    request_id: id_base::Id,
    command_identity: id_base::CommandIdentity,
    profile: &str,
) -> Result<(), Error> {
    with_model_profile_lock(config_path, || {
        let path = model_profile_selection_intent_path(config_path);
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                let existing: ModelProfileSelectionIntent =
                    toml::from_str(&content).map_err(|error| {
                        master_err!(Startup, "model profile selection intent is invalid", error)
                    })?;
                if existing.session_id != session_id
                    || existing.request_id != request_id
                    || existing.command_identity != command_identity.into_bytes()
                    || existing.profile != profile
                {
                    return Err(master_err!(
                        Resource,
                        "another model profile selection is awaiting recovery"
                    ));
                }
                std::fs::remove_file(&path).map_err(|error| {
                    master_err!(Startup, "failed to finalize model profile selection", error)
                })?;
                sync_parent_directory(&path)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(master_err!(
                Startup,
                "failed to read model profile selection intent",
                error
            )),
        }
    })
}

pub(crate) fn prepared_model_profile_registry(
    config_path: &Path,
    credentials_path: &Path,
    profile: &str,
) -> Result<Option<ModelProfileRegistry>, Error> {
    let config_text = std::fs::read_to_string(config_path).map_err(|error| {
        master_err!(Startup, "failed to read model profile configuration", error)
    })?;
    let config: ModelConfigFile = toml::from_str(&config_text)
        .map_err(|error| master_err!(Startup, "model profile configuration is invalid", error))?;
    if !config.profiles.contains_key(profile) {
        return Ok(None);
    }
    model_profile_registry_from_file_unlocked(
        config_path.to_owned(),
        Some(credentials_path.to_owned()),
    )
    .map(Some)
}

pub(crate) struct ProfileSelectionRequest {
    pub(crate) config_path: PathBuf,
    pub(crate) credentials_path: PathBuf,
    pub(crate) session_id: id_base::Id,
    pub(crate) request_id: id_base::Id,
    pub(crate) command_identity: id_base::CommandIdentity,
    pub(crate) alias: String,
}

pub(crate) fn prepare_openrouter_model_profile_selection(
    request: ProfileSelectionRequest,
    model: String,
    api_key: String,
) -> Result<ModelProfileRegistry, Error> {
    let ProfileSelectionRequest {
        config_path,
        credentials_path,
        session_id,
        request_id,
        command_identity,
        alias,
    } = request;
    with_model_profile_lock(&config_path.clone(), || {
        recover_model_profile_transaction(&config_path, &credentials_path)?;
        begin_model_profile_selection_intent(
            &config_path,
            session_id,
            request_id,
            command_identity,
            &alias,
        )?;
        if let Some(registry) =
            prepared_model_profile_registry(&config_path, &credentials_path, &alias)?
        {
            return Ok(registry);
        }
        add_openrouter_model_profile_unlocked(config_path, credentials_path, alias, model, api_key)
    })
}

pub(crate) fn prepare_model_profile_selection(
    request: ProfileSelectionRequest,
    configuration: ModelProfileConfiguration,
    api_key: String,
) -> Result<ModelProfileRegistry, Error> {
    let ProfileSelectionRequest {
        config_path,
        credentials_path,
        session_id,
        request_id,
        command_identity,
        alias,
    } = request;
    with_model_profile_lock(&config_path.clone(), || {
        recover_model_profile_transaction(&config_path, &credentials_path)?;
        begin_model_profile_selection_intent(
            &config_path,
            session_id,
            request_id,
            command_identity,
            &alias,
        )?;
        if let Some(registry) =
            prepared_model_profile_registry(&config_path, &credentials_path, &alias)?
        {
            return Ok(registry);
        }
        add_model_profile_unlocked(config_path, credentials_path, alias, configuration, api_key)
    })
}

pub(crate) fn write_model_profile_transaction(
    config_path: &Path,
    credentials_path: &Path,
    config: &str,
    credentials: &str,
) -> Result<(), Error> {
    let journal_path = model_profile_journal_path(config_path);
    let journal = ModelProfileTransactionJournal {
        config_path: config_path.to_owned(),
        credentials_path: credentials_path.to_owned(),
        config: config.to_owned(),
        credentials: credentials.to_owned(),
    };
    let journal_contents = toml::to_string(&journal).map_err(|error| {
        master_err!(Startup, "failed to encode model profile transaction", error,)
    })?;
    atomic_write(&journal_path, journal_contents.as_bytes(), true)?;
    apply_model_profile_transaction(config_path, credentials_path, config, credentials)?;
    std::fs::remove_file(&journal_path).map_err(|error| {
        master_err!(
            Startup,
            "failed to finalize model profile transaction",
            error,
        )
    })?;
    sync_parent_directory(&journal_path)
}

pub(crate) fn recover_model_profile_transaction(
    config_path: &Path,
    credentials_path: &Path,
) -> Result<(), Error> {
    let journal_path = model_profile_journal_path(config_path);
    if !journal_path.exists() {
        return Ok(());
    }
    ensure_private_credentials_file(&journal_path)?;
    let content = std::fs::read_to_string(&journal_path).map_err(|error| {
        master_err!(Startup, "failed to read model profile transaction", error,)
    })?;
    let journal: ModelProfileTransactionJournal = toml::from_str(&content)
        .map_err(|error| master_err!(Startup, "model profile transaction is invalid", error,))?;
    if journal.config_path != config_path || journal.credentials_path != credentials_path {
        return Err(master_err!(
            Startup,
            "model profile transaction targets are invalid"
        ));
    }
    apply_model_profile_transaction(
        config_path,
        credentials_path,
        &journal.config,
        &journal.credentials,
    )?;
    std::fs::remove_file(&journal_path).map_err(|error| {
        master_err!(
            Startup,
            "failed to finalize model profile transaction",
            error,
        )
    })?;
    sync_parent_directory(&journal_path)
}

pub(crate) fn apply_model_profile_transaction(
    config_path: &Path,
    credentials_path: &Path,
    config: &str,
    credentials: &str,
) -> Result<(), Error> {
    atomic_write(credentials_path, credentials.as_bytes(), true)?;
    #[cfg(test)]
    if FAIL_MODEL_PROFILE_CONFIG_APPLY.swap(false, Ordering::SeqCst) {
        return Err(master_err!(
            Startup,
            "injected model profile configuration write failure"
        ));
    }
    atomic_write(config_path, config.as_bytes(), false)
}

pub(crate) fn model_profile_registry_from_data(
    config: &str,
    credentials: &str,
) -> Result<ModelProfileRegistry, Error> {
    let config_file: ModelConfigFile = toml::from_str(config)
        .map_err(|error| master_err!(Startup, "model profile configuration is invalid", error,))?;
    let credential_file: ModelCredentialsFile = toml::from_str(credentials)
        .map_err(|error| master_err!(Startup, "model credentials are invalid", error,))?;
    // Avoid filesystem staging: build equivalent registry directly from the parsed data.
    let mut profiles = BTreeMap::new();
    if config_file.default_profile.is_empty()
        || !config_file
            .profiles
            .contains_key(&config_file.default_profile)
    {
        return Err(master_err!(
            Startup,
            "model profile default is not configured"
        ));
    }
    for (alias, profile) in config_file.profiles {
        validate_profile_alias(&alias)?;
        let api_key = match (
            profile.credential.as_deref(),
            profile.api_key_env.as_deref(),
        ) {
            (Some(alias), None) => credential_file
                .credentials
                .get(alias)
                .map(|c| c.api_key.clone())
                .ok_or_else(|| {
                    master_err!(Startup, "configured model profile API key is unavailable")
                })?,
            (None, Some(name)) => optional_environment_value(name)?.ok_or_else(|| {
                master_err!(Startup, "configured model profile API key is unavailable")
            })?,
            _ => {
                return Err(master_err!(
                    Startup,
                    "configured model profile credential is invalid"
                ));
            }
        };
        let provider = model_provider(openai_config(
            profile.provider,
            api_key,
            profile.model.clone(),
            profile.base_url,
        )?)
        .map_err(|error| master_err!(Startup, "failed to initialize model provider", error,))?;
        profiles.insert(
            alias,
            ConfiguredModelProfile {
                provider: profile.provider.wire_kind(),
                model: profile.model,
                model_provider: provider,
            },
        );
    }
    Ok(ModelProfileRegistry {
        default_profile: config_file.default_profile,
        profiles,
    })
}

/// Deletes an owned unpublished temporary file on every error path.
pub(crate) struct AtomicWriteTemporary {
    path: PathBuf,
    published: bool,
}

impl AtomicWriteTemporary {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            published: false,
        }
    }

    fn publish(&mut self) {
        self.published = true;
    }
}

impl Drop for AtomicWriteTemporary {
    fn drop(&mut self) {
        if !self.published {
            let _remove_result = std::fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn atomic_write(
    path: &std::path::Path,
    content: &[u8],
    secret: bool,
) -> Result<(), Error> {
    use std::io::Write;

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let unique = id_base::Id::new_v4().map_err(|error| {
        master_err!(
            Entropy,
            "failed to create model configuration temporary name",
            error
        )
    })?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("tau"),
        unique,
    ));
    let mut cleanup = AtomicWriteTemporary::new(temporary.clone());
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        if secret {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
    }
    let mut file = options.open(&temporary).map_err(|error| {
        master_err!(
            Startup,
            "failed to create model configuration temporary file",
            error,
        )
    })?;
    file.write_all(content)
        .and_then(|()| file.sync_all())
        .map_err(|error| master_err!(Startup, "failed to write model configuration", error,))?;
    drop(file);
    std::fs::rename(&temporary, path)
        .map_err(|error| master_err!(Startup, "failed to replace model configuration", error,))?;
    cleanup.publish();
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|error| master_err!(Startup, "failed to secure model credentials", error,))?;
    }
    sync_parent_directory(path)
}

pub(crate) fn sync_parent_directory(path: &Path) -> Result<(), Error> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| {
            master_err!(
                Startup,
                "failed to sync model configuration directory",
                error,
            )
        })
}

pub(crate) fn validate_profile_alias(alias: &str) -> Result<(), Error> {
    if alias.is_empty()
        || alias.len() > 128
        || !alias.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
    {
        return Err(master_err!(Startup, "model profile alias is invalid"));
    }
    Ok(())
}

/// Builds a provider from `TAU_OPENAI_*` env vars as an optional local-dev
/// convenience. Returns `Ok(None)` when `TAU_OPENAI_API_KEY` is simply unset
/// (nothing configured, not an error); any other env var set but invalid is
/// still a fatal startup error.
pub(crate) fn openai_provider_from_env() -> Result<Option<Arc<dyn ModelProvider>>, Error> {
    openai_provider_from_values(
        optional_environment_value("TAU_OPENAI_API_KEY")?,
        optional_environment_value("TAU_OPENAI_MODEL")?,
        optional_environment_value("TAU_OPENAI_BASE_URL")?,
    )
}

/// Env-var-free core of [`openai_provider_from_env`], split out so tests can
/// exercise "unset" vs. "set but broken" without touching process env vars.
pub(crate) fn openai_provider_from_values(
    api_key: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
) -> Result<Option<Arc<dyn ModelProvider>>, Error> {
    let Some(api_key) = api_key else {
        return Ok(None);
    };
    let model = model.ok_or_else(|| master_err!(Startup, "TAU_OPENAI_MODEL is required"))?;
    let provider = model_provider(openai_config(
        ConfiguredProviderKind::OpenAiCompatible,
        api_key,
        model,
        base_url,
    )?)
    .map_err(|error| master_err!(Startup, "failed to initialize model provider", error,))?;
    Ok(Some(provider))
}

pub(crate) fn openai_config(
    provider: ConfiguredProviderKind,
    api_key: String,
    model: String,
    base_url: Option<String>,
) -> Result<OpenAiConfig, Error> {
    let timeout = std::env::var("TAU_OPENAI_TIMEOUT_MS")
        .ok()
        .map(|value| {
            value
                .parse::<u64>()
                .map(Duration::from_millis)
                .map_err(|error| master_err!(Startup, "TAU_OPENAI_TIMEOUT_MS is invalid", error,))
        })
        .transpose()?
        .unwrap_or(DEFAULT_MODEL_TIMEOUT);
    if matches!(provider, ConfiguredProviderKind::OpenRouter) && base_url.is_some() {
        return Err(master_err!(
            Startup,
            "OpenRouter model profiles must not set base_url"
        ));
    }
    let mut config = match provider {
        ConfiguredProviderKind::OpenAiCompatible => {
            OpenAiConfig::try_new_with_base_url(api_key, model, base_url, timeout)
        }
        ConfiguredProviderKind::OpenRouter => {
            OpenAiConfig::try_new_openrouter(api_key, model, timeout)
        }
    }
    .map_err(|error| master_err!(Startup, "invalid OpenAI configuration", error,))?;
    if let Some(max_tokens) = std::env::var("TAU_OPENAI_MAX_TOKENS").ok().map(|value| {
        value
            .parse::<u32>()
            .map_err(|error| master_err!(Startup, "TAU_OPENAI_MAX_TOKENS is invalid", error,))
    }) {
        config = config
            .with_max_tokens(max_tokens?)
            .map_err(|error| master_err!(Startup, "invalid OpenAI configuration", error,))?;
    }
    if let Some(temperature) = std::env::var("TAU_OPENAI_TEMPERATURE").ok().map(|value| {
        value
            .parse::<f32>()
            .map_err(|error| master_err!(Startup, "TAU_OPENAI_TEMPERATURE is invalid", error,))
    }) {
        config = config
            .with_temperature(temperature?)
            .map_err(|error| master_err!(Startup, "invalid OpenAI configuration", error,))?;
    }
    if let Some(system_prompt) = optional_environment_value("TAU_OPENAI_SYSTEM_PROMPT")? {
        config = config
            .with_system_prompt(system_prompt)
            .map_err(|error| master_err!(Startup, "invalid OpenAI configuration", error,))?;
    }
    Ok(config)
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct CredentialStoreSettings {
    pub(crate) backend: Option<String>,
    pub(crate) filesystem_path: Option<PathBuf>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ResolvedCredentialStore {
    Filesystem(PathBuf),
    Native,
}

pub(crate) fn optional_environment_value(name: &str) -> Result<Option<String>, Error> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(VarError::NotPresent) => Ok(None),
        Err(error @ VarError::NotUnicode(_)) => Err(master_err!(
            Startup,
            "master credential setting is not valid Unicode",
            error,
        )),
    }
}

pub(crate) fn credential_store_settings_from_env() -> Result<CredentialStoreSettings, Error> {
    Ok(CredentialStoreSettings {
        backend: optional_environment_value(KEY_STORE_BACKEND_ENV)?,
        filesystem_path: optional_environment_value(KEY_STORE_PATH_ENV)?.map(PathBuf::from),
    })
}

pub(crate) fn resolve_credential_store(
    settings: CredentialStoreSettings,
) -> Result<ResolvedCredentialStore, Error> {
    if settings
        .filesystem_path
        .as_ref()
        .is_some_and(|path| path.as_os_str().is_empty())
    {
        return Err(master_err!(
            Startup,
            "master filesystem credential path must not be empty",
        ));
    }

    match (settings.backend.as_deref(), settings.filesystem_path) {
        (Some("native"), Some(_)) => Err(master_err!(
            Startup,
            "native credential backend conflicts with TAU_KEY_STORE",
        )),
        (Some("native"), None) => Ok(ResolvedCredentialStore::Native),
        (Some("filesystem") | None, Some(path)) => Ok(ResolvedCredentialStore::Filesystem(path)),
        (Some("filesystem"), None) => Ok(ResolvedCredentialStore::Filesystem(PathBuf::from(
            DEFAULT_FILE_KEY_STORE_PATH,
        ))),
        (None, None) if cfg!(target_os = "macos") => Ok(ResolvedCredentialStore::Native),
        (None, None) => Ok(ResolvedCredentialStore::Filesystem(PathBuf::from(
            DEFAULT_FILE_KEY_STORE_PATH,
        ))),
        (Some(_), _) => Err(master_err!(
            Startup,
            "TAU_KEY_STORE_BACKEND must be native or filesystem",
        )),
    }
}

pub(crate) fn key_store_error(message: &'static str, error: key_store::Error) -> Error {
    match error.kind() {
        key_store::ErrorKind::Unavailable
        | key_store::ErrorKind::Locked
        | key_store::ErrorKind::AccessDenied => master_err!(Unavailable, message, error,),
        _ => master_err!(KeyStore, message, error,),
    }
}

pub(crate) fn production_key_store() -> Result<Arc<dyn KeyStore>, Error> {
    match resolve_credential_store(credential_store_settings_from_env()?)? {
        ResolvedCredentialStore::Filesystem(path) => Ok(Arc::new(FileKeyStore::new(path))),
        ResolvedCredentialStore::Native => OsKeyStore::new()
            .map(|store| Arc::new(store) as Arc<dyn KeyStore>)
            .map_err(|error| key_store_error("native credential store is unavailable", error)),
    }
}

/// Runs the production master until SIGINT or SIGTERM, then drains owned
/// connection handlers within the configured shutdown deadline.
///
/// The signal watcher is supervised by this future. A second signal is ignored
/// while the endpoint drains; the configured drain deadline aborts remaining
/// handlers and reports a lifecycle error. If this future is cancelled after
/// ownership transfers to a process-level supervisor, inspect
/// [`take_process_supervisor_error`] for failures observed during cleanup.
///
/// # Errors
///
/// Returns startup, configuration, credential-store, signal, accept, handler,
/// or drain errors. Credential-store work is isolated in supervised blocking
/// tasks. Native selection on an unsupported or unavailable platform returns
/// [`ErrorKind::Unavailable`] and never falls back to filesystem storage.
///
/// # Cancellation
///
/// The caller owns the process lifetime and should allow startup and shutdown
/// supervision to complete. Once serving begins, SIGINT or SIGTERM initiates
/// the endpoint's bounded handler and blocking-task drain. If this future is
/// cancelled, active handler and blocking-task cleanup is transferred to the
/// process-level supervisor retained by the Tokio runtime; the started work is
/// joined there rather than detached. Supervisor failures remain available
/// through [`take_process_supervisor_error`].
pub async fn run_master(database_url: &str, address: &str) -> Result<(), Error> {
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
    let serving = run_master_with_shutdown(database_url, address, async move {
        drop(shutdown_receiver.await);
    });
    ::tokio::pin!(serving);
    ::tokio::select! {
        result = &mut serving => result,
        signal = wait_for_shutdown_signal() => match signal {
            Ok(()) => {
                let _send_result = shutdown_sender.send(());
                serving.await
            }
            Err(error) => Err(error),
        },
    }
}

pub(crate) async fn run_master_with_shutdown<F>(
    database_url: &str,
    address: &str,
    shutdown: F,
) -> Result<(), Error>
where
    F: Future<Output = ()> + Send,
{
    let task_owner = MasterTaskOwner::new();
    let key_store = production_key_store()?;
    let service = open_master(database_url).await?;
    // Shares the session repository's connection rather than opening a
    // second one: `SqliteSessionRepository` implements both ports.
    let queue_repository = service.repository();
    let model_profiles = match model_profile_registry_from_env(&task_owner).await {
        Ok(model_profiles) => model_profiles,
        Err(error) => {
            if let Err(cleanup_error) = task_owner.drain(DEFAULT_SHUTDOWN_TIMEOUT).await {
                return Err(master_err!(
                    Lifecycle,
                    "master startup profile cleanup failed",
                    cleanup_error,
                ));
            }
            return Err(error);
        }
    };
    // An empty registry (no TAU_MODEL_CONFIG, no TAU_OPENAI_API_KEY) is not
    // fatal: master starts with no default provider and profiles are added
    // live via AddModelProfile/AddOpenRouterModelProfile.
    let provider = model_profiles.default_provider().ok();
    let pairing = std::env::var("TAU_PAIRING_CODE")
        .ok()
        .map(|code| PairingCode::new(code, Duration::from_secs(10 * 60)))
        .transpose()?;
    let pairing_active = pairing.is_some();
    let endpoint = match MasterEndpoint::with_key_store_async(
        service,
        provider,
        key_store,
        "master",
        pairing,
        &task_owner,
    )
    .await
    {
        Ok(endpoint) => endpoint,
        Err(error) => {
            if let Err(cleanup_error) = task_owner.drain(DEFAULT_SHUTDOWN_TIMEOUT).await {
                return Err(master_err!(
                    Lifecycle,
                    "master startup cleanup failed",
                    cleanup_error,
                ));
            }
            return Err(error);
        }
    };
    let endpoint = endpoint.with_model_profiles(model_profiles)?;
    let endpoint = endpoint.with_queue_repository(queue_repository);
    let endpoint = configure_local_execution_from_env(endpoint)?;
    // Bind at master's own max_connections cap, not transport-server's default,
    // so the two admission limits never drift apart.
    let server = ServerTransport::bind_with_limits(
        address,
        TransportConfig::default(),
        endpoint.config().max_connections(),
    )
    .await
    .map_err(|error| master_err!(Startup, "failed to bind the master transport", error,))?;
    info!(
        address,
        pairing_enabled = pairing_active,
        "master listening"
    );
    let result = endpoint.serve_with_shutdown(server, shutdown).await;
    match &result {
        Ok(()) => info!("master shut down cleanly"),
        Err(error) => error!(error = %error.message(), "master shut down with an error"),
    }
    result
}

pub(crate) fn configure_local_execution_from_env<R>(
    endpoint: MasterEndpoint<R>,
) -> Result<MasterEndpoint<R>, Error> {
    let repository = match std::env::var("TAU_EXEC_REPOSITORY") {
        Ok(value) => PathBuf::from(value),
        Err(VarError::NotPresent) => return Ok(endpoint),
        Err(error) => {
            return Err(master_err!(
                Startup,
                "TAU_EXEC_REPOSITORY is invalid Unicode",
                error,
            ));
        }
    };
    let required_path = |name: &str| {
        std::env::var(name).map(PathBuf::from).map_err(|error| {
            master_err!(
                Startup,
                format!("{name} is required when local execution is enabled"),
                error,
            )
        })
    };
    let workspace = std::env::var("TAU_EXEC_WORKSPACE").map_err(|error| {
        master_err!(
            Startup,
            "TAU_EXEC_WORKSPACE is required when local execution is enabled",
            error,
        )
    })?;
    let worktree_root = required_path("TAU_EXEC_WORKTREE_ROOT")?;
    let blob_root = required_path("TAU_EXEC_BLOB_ROOT")?;
    let max_concurrent =
        std::env::var("TAU_EXEC_MAX_CONCURRENT")
            .ok()
            .map_or(Ok(2_usize), |value| {
                value.parse::<usize>().map_err(|error| {
                    master_err!(Startup, "TAU_EXEC_MAX_CONCURRENT is invalid", error,)
                })
            })?;
    endpoint.with_local_execution(
        workspace,
        repository,
        worktree_root,
        blob_root,
        max_concurrent,
    )
}

pub(crate) async fn wait_for_shutdown_signal() -> Result<(), Error> {
    #[cfg(unix)]
    let result = {
        let mut terminate = ::tokio::signal::unix::signal(
            ::tokio::signal::unix::SignalKind::terminate(),
        )
        .map_err(|error| master_err!(Startup, "failed to install SIGTERM handler", error,))?;
        ::tokio::select! {
            result = ::tokio::signal::ctrl_c() => result
                .map_err(|error| master_err!(Startup, "failed to wait for SIGINT", error,))
                .map(|()| "SIGINT"),
            signal = terminate.recv() => {
                if signal.is_some() {
                    Ok("SIGTERM")
                } else {
                    Err(master_err!(Startup, "SIGTERM stream ended unexpectedly"))
                }
            }
        }
    };
    #[cfg(not(unix))]
    let result = ::tokio::signal::ctrl_c()
        .await
        .map_err(|error| master_err!(Startup, "failed to wait for shutdown signal", error,))
        .map(|()| "ctrl-c");
    if let Ok(signal) = result {
        info!(signal, "master received shutdown signal");
    }
    result.map(|_signal| ())
}
pub fn startup_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    master_err!(Startup, "failed to start or initialize the master", error)
}
pub(crate) fn validate_trusted_peers(peers: &[Vec<u8>]) -> Result<(), Error> {
    for (index, peer) in peers.iter().enumerate() {
        if peer.len() != protocol::NOISE_STATIC_KEY_LENGTH {
            return Err(master_err!(
                KeyStore,
                format!("trusted device {index} has an invalid key")
            ));
        }
        if peers.iter().take(index).any(|known| known == peer) {
            return Err(master_err!(
                KeyStore,
                "trusted devices contain a duplicate key"
            ));
        }
    }
    Ok(())
}
pub(crate) const PAIRING_CODE_MAX_LIFETIME: Duration = Duration::from_secs(15 * 60);
pub(crate) const PAIRING_CODE_MAX_FAILED_ATTEMPTS: u8 = 5;
pub(crate) const PAIRING_CODE_LOCKOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct PairingCode {
    state: Arc<Mutex<PairingCodeState>>,
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingCode")
            .field("configured", &true)
            .field("secret", &"<redacted>")
            .finish()
    }
}

pub(crate) struct PairingCodeState {
    code: String,
    expires_at: Instant,
    consumed: bool,
    reserved: bool,
    failed_attempts: u8,
    locked_until: Option<Instant>,
}

pub(crate) struct PairingReservation {
    pairing: PairingCode,
    committed: bool,
}

impl PairingReservation {
    pub(crate) fn new(pairing: &PairingCode) -> Self {
        Self {
            pairing: pairing.clone(),
            committed: false,
        }
    }

    pub(crate) fn commit(mut self) -> Result<(), Error> {
        self.pairing.commit()?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for PairingReservation {
    fn drop(&mut self) {
        if !self.committed {
            let _release_result = self.pairing.release();
        }
    }
}

impl PairingCode {
    /// Creates a bounded, expiring, single-use pairing secret.
    ///
    /// The code must be 32 random bytes encoded as 64 hexadecimal characters;
    /// `lifetime` may not exceed fifteen minutes. Failed guesses are globally
    /// locked out after five attempts.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Pairing`] for a malformed code, an empty or
    /// overlong lifetime, or an overflow while calculating the expiry.
    pub fn new(code: impl Into<String>, lifetime: Duration) -> Result<Self, Error> {
        let code = code.into();
        if !is_valid_pairing_code(&code) {
            return Err(master_err!(
                Pairing,
                "pairing code must contain 64 hexadecimal characters"
            ));
        }
        if lifetime.is_zero() || lifetime > PAIRING_CODE_MAX_LIFETIME {
            return Err(master_err!(
                Pairing,
                "pairing code lifetime is outside the allowed range"
            ));
        }
        Ok(Self {
            state: Arc::new(Mutex::new(PairingCodeState {
                code,
                expires_at: Instant::now()
                    .checked_add(lifetime)
                    .ok_or_else(|| master_err!(Pairing, "pairing code lifetime is too large"))?,
                consumed: false,
                reserved: false,
                failed_attempts: 0,
                locked_until: None,
            })),
        })
    }

    pub(crate) fn reserve(&self, candidate: &str) -> Result<bool, Error> {
        let mut state = self
            .state
            .lock()
            .map_err(|_poison| master_err!(Pairing, "pairing state lock is poisoned"))?;
        let now = Instant::now();
        if state.consumed
            || state.reserved
            || now >= state.expires_at
            || state.locked_until.is_some_and(|until| now < until)
        {
            return Ok(false);
        }
        if !constant_time_equal(state.code.as_bytes(), candidate.as_bytes()) {
            state.failed_attempts = state.failed_attempts.saturating_add(1);
            if state.failed_attempts >= PAIRING_CODE_MAX_FAILED_ATTEMPTS {
                state.locked_until = now.checked_add(PAIRING_CODE_LOCKOUT);
            }
            return Ok(false);
        }
        state.reserved = true;
        Ok(true)
    }

    pub(crate) fn commit(&self) -> Result<(), Error> {
        let mut state = self
            .state
            .lock()
            .map_err(|_poison| master_err!(Pairing, "pairing state lock is poisoned"))?;
        if state.consumed || !state.reserved {
            return Err(master_err!(Pairing, "pairing code is no longer usable"));
        }
        state.reserved = false;
        state.consumed = true;
        Ok(())
    }

    pub(crate) fn release(&self) -> Result<(), Error> {
        let mut state = self
            .state
            .lock()
            .map_err(|_poison| master_err!(Pairing, "pairing state lock is poisoned"))?;
        state.reserved = false;
        Ok(())
    }
}

pub(crate) fn is_valid_pairing_code(code: &str) -> bool {
    code.len() == protocol::PAIRING_CODE_LENGTH
        && code
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f' | b'A'..=b'F'))
}

pub(crate) fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        difference |= usize::from(left.get(index).copied().unwrap_or_default())
            ^ usize::from(right.get(index).copied().unwrap_or_default());
    }
    difference == 0
}
