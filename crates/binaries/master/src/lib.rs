#![forbid(unsafe_code)]

use std::{
    collections::{BTreeMap, HashMap},
    env::VarError,
    error::Error as StdError,
    fmt,
    future::Future,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use agent::{ChatRequest, ChatRole, ChatTurn, ModelProvider};
use agent_openai::{OpenAiConfig, model_provider};
use blobs::{Blob, BlobStore};
use blobs_fs::FileBlobStore;
use codec_json::JsonCodec;
use exec::{
    Cancellation, CommandExecutor, CommandRequest, CommandResult, CommandStatus, RelativeDirectory,
};
use exec_local::LocalExecutor;
use futures_util::StreamExt;
use id_base::{ProjectId, RequestId, SessionId};
use key_store::{FileKeyStore, KeyStore, OsKeyStore};
use master_services::MasterService;
use master_services::queue::QueueService;
use observe_base::tracing::{debug, error, info, warn};
use protocol::{
    Command, CommandEventResponse, Cursor, ExecutionResponse, Frame, Message, ModelProfile,
    ModelProfileConfiguration, ModelProviderKind, PairingResponse, ResumeQueueRequest,
    ResumeRequest, SyncResponse, WireError, WireErrorCode,
};
use replica::to_wire_event;
use secure_channel::{
    PeerIdentity, SecureChannel, ServerConfig, ServerHandshake, re_exports::NoiseKeyPair,
};
use session::{IdempotencyKey, SessionRepository, SessionStatus};
use session_sqlite::SqliteSessionRepository;
use time_base::Timestamp;
use transport_server::{ServerConnection, ServerConnectionWriter, ServerTransport};
use worktree::{BranchName, OperationControl, Worktree, WorktreeManager, WorktreeRequest};
use worktree_git::GitWorktreeManager;

error_base::define_error!(
    Error,
    ErrorKind,
    master_err {
        Startup,
        Transport,
        Codec,
        Service,
        Protocol,
        SecureChannel,
        KeyStore,
        Unavailable,
        Pairing,
        Lifecycle,
        Model,
        Resource,
        Entropy,
    }
);

/// Default maximum number of simultaneously handled client connections.
pub const DEFAULT_MAX_CONNECTIONS: usize = 64;

const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_MODEL_TIMEOUT: Duration = Duration::from_secs(30);
const TOOL_CANCELLATION_CLEANUP_TIMEOUT: Duration = Duration::from_secs(35);
const HANDLER_CLEANUP_SUPERVISOR_TIMEOUT: Duration = Duration::from_secs(70);
const RESUME_PAGE_EVENTS: usize = 32;
const HISTORY_WINDOW_EVENTS: usize = 40;
/// A worker wakes promptly after acceptance while still polling finite
/// intervals so a missed notification cannot strand durable work.
const QUEUE_WORKER_POLL_INTERVAL: Duration = Duration::from_millis(250);
const QUEUE_WORKER_LEASE: Duration = Duration::from_secs(10 * 60);
const QUEUE_SUBSCRIBER_CAPACITY: usize = 32;
const DEFAULT_FILE_KEY_STORE_PATH: &str = ".tau/keys";
const KEY_STORE_BACKEND_ENV: &str = "TAU_KEY_STORE_BACKEND";
const KEY_STORE_PATH_ENV: &str = "TAU_KEY_STORE";

#[cfg(test)]
static FAIL_MODEL_PROFILE_CONFIG_APPLY: AtomicBool = AtomicBool::new(false);

/// Resource and deadline limits for a [`MasterEndpoint`].
///
/// The connection limit applies to handshakes and active handlers together:
/// an accepted connection owns one permit until its supervised task exits.
/// Shutdown first stops accepting, then asks handlers to close and waits for
/// them for `shutdown_timeout`. Remaining handlers are aborted when that
/// deadline expires.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MasterConfig {
    max_connections: usize,
    io_timeout: Duration,
    shutdown_timeout: Duration,
    model_timeout: Duration,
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
struct ModelConfigFile {
    default_profile: String,
    profiles: BTreeMap<String, ModelConfigProfile>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelConfigProfile {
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
enum ConfiguredProviderKind {
    OpenAiCompatible,
    OpenRouter,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelCredentialsFile {
    #[serde(default)]
    credentials: BTreeMap<String, ModelCredential>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelCredential {
    api_key: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelProfileTransactionJournal {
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

struct ConfiguredModelProfile {
    provider: ModelProviderKind,
    model: String,
    model_provider: Arc<dyn ModelProvider>,
}

struct ModelProfileRegistry {
    default_profile: String,
    profiles: BTreeMap<String, ConfiguredModelProfile>,
}

impl ModelProfileRegistry {
    fn provider(&self, alias: &str) -> Option<&Arc<dyn ModelProvider>> {
        self.profiles
            .get(alias)
            .map(|profile| &profile.model_provider)
    }

    fn contains(&self, alias: &str) -> bool {
        self.profiles.contains_key(alias)
    }

    fn default_provider(&self) -> Result<Arc<dyn ModelProvider>, Error> {
        self.provider(&self.default_profile)
            .cloned()
            .ok_or_else(|| master_err!(Startup, "configured default model profile is unavailable"))
    }

    fn wire_profiles(&self, active: Option<&str>) -> Vec<ModelProfile> {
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

    fn implicit(provider: Arc<dyn ModelProvider>) -> Self {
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

async fn model_profile_registry_from_env(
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
        None => {
            let provider = openai_provider_from_env()?;
            Ok(ModelProfileRegistry::implicit(provider))
        }
    }
}

fn model_profile_registry_from_file(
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

fn model_profile_registry_from_file_unlocked(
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

fn read_model_credentials(path: &std::path::Path) -> Result<ModelCredentialsFile, Error> {
    ensure_private_credentials_file(path)?;
    let content = std::fs::read_to_string(path)
        .map_err(|error| master_err!(Startup, "failed to read model credentials", error,))?;
    toml::from_str(&content)
        .map_err(|error| master_err!(Startup, "model credentials are invalid", error,))
}

fn ensure_private_credentials_file(path: &Path) -> Result<(), Error> {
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

fn configured_model_paths() -> Result<(PathBuf, PathBuf), Error> {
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
fn add_openrouter_model_profile(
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

fn add_openrouter_model_profile_unlocked(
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

fn add_model_profile_unlocked(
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

fn model_profile_journal_path(config_path: &Path) -> PathBuf {
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = config_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tau");
    parent.join(format!(".{file_name}.model-profile.journal"))
}

fn model_profile_lock_path(config_path: &Path) -> PathBuf {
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
struct ModelProfileLock(std::fs::File);

impl Drop for ModelProfileLock {
    fn drop(&mut self) {
        let _unlock_result = self.0.unlock();
    }
}

fn with_model_profile_lock<T>(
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
struct ModelProfileSelectionIntent {
    session_id: id_base::Id,
    request_id: id_base::Id,
    command_identity: [u8; 32],
    profile: String,
}

fn model_profile_selection_intent_path(config_path: &Path) -> PathBuf {
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = config_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tau");
    parent.join(format!(".{file_name}.model-profile-selection.intent"))
}

fn begin_model_profile_selection_intent(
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

fn clear_model_profile_selection_intent(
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

fn prepared_model_profile_registry(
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

struct ProfileSelectionRequest {
    config_path: PathBuf,
    credentials_path: PathBuf,
    session_id: id_base::Id,
    request_id: id_base::Id,
    command_identity: id_base::CommandIdentity,
    alias: String,
}

fn prepare_openrouter_model_profile_selection(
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

fn prepare_model_profile_selection(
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

fn write_model_profile_transaction(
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

fn recover_model_profile_transaction(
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

fn apply_model_profile_transaction(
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

fn model_profile_registry_from_data(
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
struct AtomicWriteTemporary {
    path: PathBuf,
    published: bool,
}

impl AtomicWriteTemporary {
    fn new(path: PathBuf) -> Self {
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

fn atomic_write(path: &std::path::Path, content: &[u8], secret: bool) -> Result<(), Error> {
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

fn sync_parent_directory(path: &Path) -> Result<(), Error> {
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

fn validate_profile_alias(alias: &str) -> Result<(), Error> {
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

fn openai_provider_from_env() -> Result<Arc<dyn ModelProvider>, Error> {
    let api_key = std::env::var("TAU_OPENAI_API_KEY")
        .map_err(|error| master_err!(Startup, "TAU_OPENAI_API_KEY is required", error,))?;
    let model = std::env::var("TAU_OPENAI_MODEL")
        .map_err(|error| master_err!(Startup, "TAU_OPENAI_MODEL is required", error,))?;
    let base_url = std::env::var("TAU_OPENAI_BASE_URL").ok();
    model_provider(openai_config(
        ConfiguredProviderKind::OpenAiCompatible,
        api_key,
        model,
        base_url,
    )?)
    .map_err(|error| master_err!(Startup, "failed to initialize model provider", error,))
}

fn openai_config(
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
struct CredentialStoreSettings {
    backend: Option<String>,
    filesystem_path: Option<PathBuf>,
}

#[derive(Debug, Eq, PartialEq)]
enum ResolvedCredentialStore {
    Filesystem(PathBuf),
    Native,
}

fn optional_environment_value(name: &str) -> Result<Option<String>, Error> {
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

fn credential_store_settings_from_env() -> Result<CredentialStoreSettings, Error> {
    Ok(CredentialStoreSettings {
        backend: optional_environment_value(KEY_STORE_BACKEND_ENV)?,
        filesystem_path: optional_environment_value(KEY_STORE_PATH_ENV)?.map(PathBuf::from),
    })
}

fn resolve_credential_store(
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

fn key_store_error(message: &'static str, error: key_store::Error) -> Error {
    match error.kind() {
        key_store::ErrorKind::Unavailable
        | key_store::ErrorKind::Locked
        | key_store::ErrorKind::AccessDenied => master_err!(Unavailable, message, error,),
        _ => master_err!(KeyStore, message, error,),
    }
}

fn production_key_store() -> Result<Arc<dyn KeyStore>, Error> {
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

async fn run_master_with_shutdown<F>(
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
    let provider = model_profiles.default_provider()?;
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
    let server = ServerTransport::bind(address)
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

fn configure_local_execution_from_env<R>(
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

async fn wait_for_shutdown_signal() -> Result<(), Error> {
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

/// A boxed future, matching the shape used by [`session::QueueRepository`]
/// without pulling in the `base` crate just for this one alias.
type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The error type every queue repository is erased to behind
/// [`DynQueueRepository`], so `MasterEndpoint<R>` can hold one queue backing
/// store without a second generic parameter. A newtype, not a bare
/// `Box<dyn Error>` alias, because [`session::QueueRepository::Error`]
/// itself must implement `std::error::Error`, which a boxed trait object
/// does not automatically satisfy.
#[derive(Debug)]
struct QueueRepositoryError(Box<dyn std::error::Error + Send + Sync>);

impl fmt::Display for QueueRepositoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for QueueRepositoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

/// A queue repository behind one shared trait object. Any
/// [`session::QueueRepository`] implementation can be erased to this type
/// (see the blanket `Arc<T>` impl in `tau-session`), so swapping the backing
/// store later does not change `MasterEndpoint<R>`'s field type.
type DynQueueRepository = dyn session::QueueRepository<Error = QueueRepositoryError> + Send + Sync;

/// Endpoint-owned outbound feeds for trusted queue collaborators. Each feed
/// has bounded buffering, so an unresponsive peer can never hold up durable
/// queue admission or the worker.
#[derive(Default)]
struct QueueSubscriberRegistry {
    next_id: AtomicU64,
    subscribers: Mutex<HashMap<u64, ::tokio::sync::mpsc::Sender<Message>>>,
}

impl QueueSubscriberRegistry {
    fn subscribe(&self) -> ::tokio::sync::mpsc::Receiver<Message> {
        let (sender, receiver) = ::tokio::sync::mpsc::channel(QUEUE_SUBSCRIBER_CAPACITY);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        match self.subscribers.lock() {
            Ok(mut subscribers) => {
                subscribers.insert(id, sender);
            }
            // A poisoned registry must not affect a committed queue change.
            // Retain its existing entries and admit this connection.
            Err(poisoned) => {
                poisoned.into_inner().insert(id, sender);
            }
        }
        receiver
    }

    async fn broadcast(&self, message: Message) {
        let subscribers: Vec<_> = match self.subscribers.lock() {
            Ok(subscribers) => subscribers
                .iter()
                .map(|(id, sender)| (*id, sender.clone()))
                .collect(),
            Err(poisoned) => poisoned
                .into_inner()
                .iter()
                .map(|(id, sender)| (*id, sender.clone()))
                .collect(),
        };
        let mut failed = Vec::new();
        for (id, sender) in subscribers {
            // Notifications are best-effort replicas of the durable queue
            // change feed. Never wait for a subscriber here: a full buffer is
            // handled by ResumeQueue reconciliation on the next request.
            if sender.try_send(message.clone()).is_err() {
                failed.push(id);
            }
        }
        if failed.is_empty() {
            return;
        }
        match self.subscribers.lock() {
            Ok(mut subscribers) => subscribers.retain(|id, _sender| !failed.contains(id)),
            Err(poisoned) => poisoned
                .into_inner()
                .retain(|id, _sender| !failed.contains(id)),
        }
    }
}

/// The error every [`InertQueueRepository`] operation returns.
#[derive(Debug)]
struct QueueRepositoryUnavailable;

impl fmt::Display for QueueRepositoryUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("queue repository is not yet configured")
    }
}

impl std::error::Error for QueueRepositoryUnavailable {}

/// Placeholder queue backing store: every operation fails. Nothing calls it
/// yet, since `handle_command` still rejects every queue command with "not
/// yet supported" (a later unit wires a durable repository and real
/// dispatch). It exists only so `MasterEndpoint<R>` has a `QueueService` to
/// construct and clone.
#[derive(Debug, Default)]
struct InertQueueRepository;

impl session::QueueRepository for InertQueueRepository {
    type Error = QueueRepositoryError;

    fn enqueue_or_load<'a>(
        &'a self,
        _key: session::IdempotencyKey,
        _request: session::QueueEnqueueRequest,
    ) -> BoxFuture<'a, Result<session::QueueEnqueueResult, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn list<'a>(
        &'a self,
        _after: Option<session::QueueItemId>,
        _page_items: usize,
    ) -> BoxFuture<'a, Result<session::QueueListPage, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn apply_edit<'a>(
        &'a self,
        _item_id: session::QueueItemId,
        _expected_queue_revision: session::QueueRevision,
        _expected_item_revision: session::QueueRevision,
        _operation: session::QueueEditOperation,
    ) -> BoxFuture<'a, Result<session::QueueChange, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn load_detail<'a>(
        &'a self,
        _item_id: session::QueueItemId,
    ) -> BoxFuture<'a, Result<Option<session::QueueItemDetail>, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn acquire_worker<'a>(
        &'a self,
        _worker_id: session::QueueWorkerId,
        _lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<session::QueueWorkerLease>, Self::Error>> {
        Box::pin(async { Ok(None) })
    }

    fn release_worker<'a>(
        &'a self,
        _lease: session::QueueWorkerLease,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(async { Ok(()) })
    }

    fn claim_next<'a>(
        &'a self,
        _worker_id: session::QueueWorkerId,
        _lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<session::QueueClaim>, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn complete_claim<'a>(
        &'a self,
        _item_id: session::QueueItemId,
        _fence: session::QueueLeaseFence,
        _outcome: session::QueueCompletionOutcome,
    ) -> BoxFuture<'a, Result<session::QueueChange, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }

    fn recover_expired_claims<'a>(
        &'a self,
        _now: Timestamp,
    ) -> BoxFuture<'a, Result<Vec<session::QueueChange>, Self::Error>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn changes_after<'a>(
        &'a self,
        _after: session::QueueChangeSequence,
        _page_items: usize,
    ) -> BoxFuture<'a, Result<session::QueueChangesResult, Self::Error>> {
        Box::pin(async { Err(QueueRepositoryError(Box::new(QueueRepositoryUnavailable))) })
    }
}

/// Wraps [`InertQueueRepository`] behind [`DynQueueRepository`] for every
/// endpoint constructed via [`MasterEndpoint::bare`], until a later unit
/// threads a durable repository through construction instead.
fn inert_queue_service<R>(sessions: MasterService<R>) -> QueueService<Arc<DynQueueRepository>, R> {
    let repository: Arc<DynQueueRepository> = Arc::new(InertQueueRepository);
    QueueService::new(repository, sessions)
}

/// Adapts any [`session::QueueRepository`] implementation to the shared
/// [`QueueRepositoryError`] used by [`DynQueueRepository`], so a concrete
/// repository (e.g. the same SQLite repository backing `MasterEndpoint<R>`'s
/// session service) can back the queue field without changing its type.
struct ErasedQueueRepository<Q>(Q);

impl<Q> session::QueueRepository for ErasedQueueRepository<Q>
where
    Q: session::QueueRepository,
    Q::Error: std::error::Error + Send + Sync + 'static,
{
    type Error = QueueRepositoryError;

    fn enqueue_or_load<'a>(
        &'a self,
        key: session::IdempotencyKey,
        request: session::QueueEnqueueRequest,
    ) -> BoxFuture<'a, Result<session::QueueEnqueueResult, Self::Error>> {
        Box::pin(async move {
            self.0
                .enqueue_or_load(key, request)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn list<'a>(
        &'a self,
        after: Option<session::QueueItemId>,
        page_items: usize,
    ) -> BoxFuture<'a, Result<session::QueueListPage, Self::Error>> {
        Box::pin(async move {
            self.0
                .list(after, page_items)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn apply_edit<'a>(
        &'a self,
        item_id: session::QueueItemId,
        expected_queue_revision: session::QueueRevision,
        expected_item_revision: session::QueueRevision,
        operation: session::QueueEditOperation,
    ) -> BoxFuture<'a, Result<session::QueueChange, Self::Error>> {
        Box::pin(async move {
            self.0
                .apply_edit(
                    item_id,
                    expected_queue_revision,
                    expected_item_revision,
                    operation,
                )
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn load_detail<'a>(
        &'a self,
        item_id: session::QueueItemId,
    ) -> BoxFuture<'a, Result<Option<session::QueueItemDetail>, Self::Error>> {
        Box::pin(async move {
            self.0
                .load_detail(item_id)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn acquire_worker<'a>(
        &'a self,
        worker_id: session::QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<session::QueueWorkerLease>, Self::Error>> {
        Box::pin(async move {
            self.0
                .acquire_worker(worker_id, lease_until)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn release_worker<'a>(
        &'a self,
        lease: session::QueueWorkerLease,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(async move {
            self.0
                .release_worker(lease)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn claim_next<'a>(
        &'a self,
        worker_id: session::QueueWorkerId,
        lease_until: Timestamp,
    ) -> BoxFuture<'a, Result<Option<session::QueueClaim>, Self::Error>> {
        Box::pin(async move {
            self.0
                .claim_next(worker_id, lease_until)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn complete_claim<'a>(
        &'a self,
        item_id: session::QueueItemId,
        fence: session::QueueLeaseFence,
        outcome: session::QueueCompletionOutcome,
    ) -> BoxFuture<'a, Result<session::QueueChange, Self::Error>> {
        Box::pin(async move {
            self.0
                .complete_claim(item_id, fence, outcome)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn recover_expired_claims<'a>(
        &'a self,
        now: Timestamp,
    ) -> BoxFuture<'a, Result<Vec<session::QueueChange>, Self::Error>> {
        Box::pin(async move {
            self.0
                .recover_expired_claims(now)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }

    fn changes_after<'a>(
        &'a self,
        after: session::QueueChangeSequence,
        page_items: usize,
    ) -> BoxFuture<'a, Result<session::QueueChangesResult, Self::Error>> {
        Box::pin(async move {
            self.0
                .changes_after(after, page_items)
                .await
                .map_err(|error| QueueRepositoryError(Box::new(error)))
        })
    }
}

pub struct MasterEndpoint<R> {
    service: MasterService<R>,
    provider: Arc<dyn ModelProvider>,
    model_profiles: Arc<RwLock<ModelProfileRegistry>>,
    codec: JsonCodec,
    security: Arc<SecurityState>,
    config: MasterConfig,
    model_profile_configuration: Arc<::tokio::sync::Mutex<()>>,
    /// Serializes the legacy non-queue append path so concurrent retries
    /// cannot both observe a missing assistant response and invoke the model.
    legacy_message_generation: Arc<::tokio::sync::Mutex<()>>,
    execution: Option<Arc<ExecutionRuntime>>,
    approval_policy: Arc<dyn agent::ApprovalPolicy>,
    tools: HashMap<String, Arc<dyn agent::Tool>>,
    /// No-op worker plumbing for the durable command queue (unit U5, step 1
    /// of 5): not yet dispatched to by `handle_command` and not backed by a
    /// durable repository. See [`inert_queue_service`].
    queue: QueueService<Arc<DynQueueRepository>, R>,
    queue_enabled: bool,
    queue_notify: Arc<::tokio::sync::Notify>,
    queue_subscribers: Arc<QueueSubscriberRegistry>,
}

#[derive(Debug)]
struct ExecutionRuntime {
    executor: LocalExecutor,
    worktrees: GitWorktreeManager,
    blobs: FileBlobStore,
    repository: PathBuf,
    worktree_root: PathBuf,
    workspace: WorkspaceName,
    active_execution_cancellations: Mutex<HashMap<String, Cancellation>>,
}

/// Removes one active local execution cancellation token when its work exits.
///
/// The enclosing handler owns the token's cancellation decision. In particular,
/// normal completion must not cancel a later provider round.
struct ActiveExecutionCancellation {
    runtime: Arc<ExecutionRuntime>,
    key: String,
}

impl Drop for ActiveExecutionCancellation {
    fn drop(&mut self) {
        if let Ok(mut active) = self.runtime.active_execution_cancellations.lock() {
            let _cancellation = active.remove(&self.key);
        }
    }
}

impl ExecutionRuntime {
    fn install_execution_cancellation(
        self: &Arc<Self>,
        key: String,
        cancellation: Cancellation,
    ) -> Result<ActiveExecutionCancellation, Error> {
        let mut active = self
            .active_execution_cancellations
            .lock()
            .map_err(|_poisoned| {
                master_err!(Lifecycle, "active execution cancellation state is poisoned")
            })?;
        if active.contains_key(&key) {
            return Err(master_err!(
                Lifecycle,
                "local execution cancellation key is already active"
            ));
        }
        active.insert(key.clone(), cancellation);
        Ok(ActiveExecutionCancellation {
            runtime: Arc::clone(self),
            key,
        })
    }

    fn execution_cancellation(&self, key: &str) -> Result<Option<Cancellation>, Error> {
        Ok(self
            .active_execution_cancellations
            .lock()
            .map_err(|_poisoned| {
                master_err!(Lifecycle, "active execution cancellation state is poisoned")
            })?
            .get(key)
            .cloned())
    }

    fn cancel_active_execution(&self) -> Result<bool, Error> {
        let active = self
            .active_execution_cancellations
            .lock()
            .map_err(|_poisoned| {
                master_err!(Lifecycle, "active execution cancellation state is poisoned")
            })?;
        for cancellation in active.values() {
            cancellation.cancel();
        }
        Ok(!active.is_empty())
    }
}

#[derive(Debug, Eq, PartialEq)]
struct WorkspaceName(String);

impl WorkspaceName {
    fn try_new(value: String) -> Result<Self, Error> {
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(master_err!(Startup, "execution workspace name is invalid"));
        }
        Ok(Self(value))
    }
    fn as_str(&self) -> &str {
        &self.0
    }
}

impl<R> Clone for MasterEndpoint<R> {
    fn clone(&self) -> Self {
        Self {
            service: self.service.clone(),
            provider: Arc::clone(&self.provider),
            model_profiles: Arc::clone(&self.model_profiles),
            codec: self.codec,
            security: Arc::clone(&self.security),
            config: self.config,
            model_profile_configuration: Arc::clone(&self.model_profile_configuration),
            legacy_message_generation: Arc::clone(&self.legacy_message_generation),
            execution: self.execution.clone(),
            approval_policy: Arc::clone(&self.approval_policy),
            tools: self.tools.clone(),
            queue: self.queue.clone(),
            queue_enabled: self.queue_enabled,
            queue_notify: Arc::clone(&self.queue_notify),
            queue_subscribers: Arc::clone(&self.queue_subscribers),
        }
    }
}

/// Owns blocking master tasks across startup, pairing, and endpoint shutdown.
///
/// Clone this handle when a cancellable startup wait and the eventual endpoint
/// need to share ownership. A caller that cancels startup must retain one clone
/// and call [`Self::drain`] before dropping the owner; started blocking work
/// cannot be force-aborted.
#[derive(Clone)]
pub struct MasterTaskOwner {
    blocking_tasks: Arc<BlockingTaskOwner>,
}

struct RegisteredTaskSupervisor {
    finished: Arc<AtomicBool>,
    _task: ::tokio::task::JoinHandle<()>,
}

static ORPHANED_TASK_SUPERVISORS: OnceLock<Mutex<Vec<RegisteredTaskSupervisor>>> = OnceLock::new();
static ORPHANED_TASK_ERRORS: OnceLock<Mutex<Vec<Error>>> = OnceLock::new();

fn reap_task_supervisors() {
    let Some(registry) = ORPHANED_TASK_SUPERVISORS.get() else {
        return;
    };
    match registry.lock() {
        Ok(mut tasks) => tasks.retain(|task| !task.finished.load(Ordering::SeqCst)),
        Err(poisoned) => poisoned
            .into_inner()
            .retain(|task| !task.finished.load(Ordering::SeqCst)),
    }
}

fn register_task_supervisor(task: ::tokio::task::JoinHandle<()>, finished: Arc<AtomicBool>) {
    reap_task_supervisors();
    let registry = ORPHANED_TASK_SUPERVISORS.get_or_init(|| Mutex::new(Vec::new()));
    match registry.lock() {
        Ok(mut tasks) => tasks.push(RegisteredTaskSupervisor {
            finished,
            _task: task,
        }),
        Err(poisoned) => poisoned.into_inner().push(RegisteredTaskSupervisor {
            finished,
            _task: task,
        }),
    }
    // A short-lived supervisor can finish before its handle reaches the
    // registry. Reap once more so that race cannot retain the final handle.
    reap_task_supervisors();
}

fn finish_task_supervisor(finished: &AtomicBool) {
    finished.store(true, Ordering::SeqCst);
    reap_task_supervisors();
}

fn record_supervisor_error(error: Error) {
    let registry = ORPHANED_TASK_ERRORS.get_or_init(|| Mutex::new(Vec::new()));
    match registry.lock() {
        Ok(mut errors) => errors.push(error),
        Err(poisoned) => poisoned.into_inner().push(error),
    }
}

/// Takes the oldest failure reported by a process-level cleanup supervisor.
///
/// This is intended for callers that cancelled a serving or startup future and
/// need to inspect failures observed after ownership transferred to the
/// process-level supervisor. Errors are removed from the process-level queue
/// when returned; an empty queue returns `Ok(None)`.
///
/// # Errors
///
/// Returns [`ErrorKind::Lifecycle`] if the process-level error queue is
/// poisoned. The queued errors are retained in that case.
pub fn take_process_supervisor_error() -> Result<Option<Error>, Error> {
    reap_task_supervisors();
    let Some(registry) = ORPHANED_TASK_ERRORS.get() else {
        return Ok(None);
    };
    match registry.lock() {
        Ok(mut errors) => Ok(if errors.is_empty() {
            None
        } else {
            Some(errors.remove(0))
        }),
        Err(_poisoned) => Err(master_err!(
            Lifecycle,
            "process supervisor error queue is poisoned",
        )),
    }
}

impl fmt::Debug for MasterTaskOwner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MasterTaskOwner")
            .finish_non_exhaustive()
    }
}

impl MasterTaskOwner {
    /// Creates an empty owner for master blocking tasks.
    pub fn new() -> Self {
        Self {
            blocking_tasks: Arc::new(BlockingTaskOwner::new()),
        }
    }

    /// Joins owned blocking tasks within `timeout`.
    ///
    /// The timeout is a caller-visible drain deadline. If it expires, tasks
    /// remain owned by this handle and unstarted tasks are aborted; call this
    /// method again with a suitable deadline to complete the join. Started
    /// `spawn_blocking` work is allowed to finish and is never detached by this
    /// method.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Lifecycle`] when a task fails, the registry is
    /// poisoned, or the deadline expires. All tasks are still retained or
    /// joined after an error.
    ///
    /// # Cancellation
    ///
    /// If this future is cancelled, the owner retains every unjoined handle.
    /// A caller retaining this owner can call [`Self::drain`] again; when the
    /// last owner is dropped inside a Tokio runtime, the process-level
    /// supervisor drains the remaining handles in repeated finite slices.
    /// Failures observed by that supervisor are available through
    /// [`take_process_supervisor_error`].
    pub async fn drain(&self, timeout: Duration) -> Result<(), Error> {
        self.blocking_tasks.drain(timeout).await.map_or(Ok(()), Err)
    }

    fn blocking_tasks(&self) -> Arc<BlockingTaskOwner> {
        Arc::clone(&self.blocking_tasks)
    }
}

impl Default for MasterTaskOwner {
    fn default() -> Self {
        Self::new()
    }
}

/// Runs profile filesystem work on the blocking pool while retaining its join
/// handle in the endpoint's process-lifetime owner. Cancelling the caller only
/// cancels its wait; the owned operation is still drained or supervised.
async fn run_owned_profile_task<T>(
    task_owner: &MasterTaskOwner,
    operation: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error>
where
    T: Send + 'static,
{
    let (result_sender, result_receiver) = ::tokio::sync::oneshot::channel();
    let task = ::tokio::task::spawn_blocking(move || {
        let _send_result = result_sender.send(operation());
    });
    let task_id = task.id();
    task_owner.blocking_tasks().track(task)?;
    let result = result_receiver.await.map_err(|error| {
        master_err!(Lifecycle, "model profile configuration task failed", error)
    })?;
    // Receiving the result proves the operation itself completed, but not that
    // Tokio has marked the blocking task finished. Remove and join this exact
    // handle so successful calls cannot accumulate it. A cancelled waiter never
    // reaches this point, leaving the handle owned for endpoint drain.
    let task = task_owner.blocking_tasks().take_task(task_id)?;
    task.await.map_err(|error| {
        master_err!(Lifecycle, "model profile configuration task failed", error)
    })?;
    result
}

async fn clear_completed_profile_selection_intent(
    task_owner: &MasterTaskOwner,
    config_path: &Path,
    session_id: id_base::Id,
    request_id: id_base::Id,
    command_identity: id_base::CommandIdentity,
    profile: &str,
    status: SessionStatus,
) -> Result<bool, Error> {
    if status != SessionStatus::Completed {
        return Ok(false);
    }
    let config_path = config_path.to_owned();
    let profile = profile.to_owned();
    run_owned_profile_task(task_owner, move || {
        clear_model_profile_selection_intent(
            &config_path,
            session_id,
            request_id,
            command_identity,
            &profile,
        )
    })
    .await?;
    Ok(true)
}

impl Drop for MasterTaskOwner {
    fn drop(&mut self) {
        if Arc::strong_count(&self.blocking_tasks) != 1 || !self.blocking_tasks.has_tasks() {
            return;
        }
        let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
            return;
        };
        let blocking_tasks = Arc::clone(&self.blocking_tasks);
        let finished = Arc::new(AtomicBool::new(false));
        let supervisor_finished = Arc::clone(&finished);
        let supervisor = runtime.spawn(async move {
            if let Some(error) = supervise_blocking_tasks(blocking_tasks).await {
                record_supervisor_error(error);
            }
            finish_task_supervisor(&supervisor_finished);
        });
        register_task_supervisor(supervisor, finished);
    }
}

async fn supervise_blocking_tasks(tasks: Arc<BlockingTaskOwner>) -> Option<Error> {
    let mut first_error = None;
    while tasks.has_tasks() {
        if let Some(error) = tasks.drain(DEFAULT_SHUTDOWN_TIMEOUT).await
            && first_error.is_none()
        {
            first_error = Some(error);
        }
    }
    first_error
}

impl<R> fmt::Debug for MasterEndpoint<R> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MasterEndpoint")
            .field("service", &self.service)
            .field("provider", &"redacted")
            .field("codec", &"json")
            .field("security", &"redacted")
            .field("config", &self.config)
            .field("queue", &"shared")
            .finish()
    }
}

impl<R> MasterEndpoint<R> {
    /// Builds an endpoint with every always-default field filled in, leaving
    /// only `security` (and, through the public builders, `execution`) to
    /// vary between constructors.
    fn bare(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        security: SecurityState,
    ) -> Self {
        let queue = inert_queue_service(service.clone());
        Self {
            service,
            model_profiles: Arc::new(RwLock::new(ModelProfileRegistry::implicit(Arc::clone(
                &provider,
            )))),
            provider,
            codec: JsonCodec::default(),
            security: Arc::new(security),
            config: MasterConfig::default(),
            model_profile_configuration: Arc::new(::tokio::sync::Mutex::new(())),
            legacy_message_generation: Arc::new(::tokio::sync::Mutex::new(())),
            execution: None,
            approval_policy: Arc::new(agent::AutoApprove),
            tools: HashMap::new(),
            queue,
            queue_enabled: false,
            queue_notify: Arc::new(::tokio::sync::Notify::new()),
            queue_subscribers: Arc::new(QueueSubscriberRegistry::default()),
        }
    }

    #[cfg(test)]
    pub fn new(service: MasterService<R>, provider: Arc<dyn ModelProvider>) -> Result<Self, Error> {
        Ok(Self::bare(service, provider, SecurityState::development()?))
    }

    #[cfg(test)]
    pub fn with_identity(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        identity: NoiseKeyPair,
    ) -> Self {
        Self::bare(service, provider, SecurityState::with_identity(identity))
    }

    /// Sets the approval policy consulted before running a model-requested
    /// tool call. Not yet wired to any external configuration surface.
    pub fn with_approval_policy(mut self, policy: Arc<dyn agent::ApprovalPolicy>) -> Self {
        self.approval_policy = policy;
        self
    }

    /// Applies resource and deadline limits to this endpoint.
    pub fn with_config(mut self, config: MasterConfig) -> Self {
        self.config = config;
        self
    }

    /// Replaces the queue backing store, erasing `queue_repository` behind
    /// [`DynQueueRepository`] so the field type is unchanged. Used to swap
    /// the [`InertQueueRepository`] placeholder for a durable implementation
    /// after construction, typically the same repository already backing
    /// `service` (see [`MasterService::repository`]).
    pub fn with_queue_repository<Q>(mut self, queue_repository: Q) -> Self
    where
        Q: session::QueueRepository + Send + Sync + 'static,
        Q::Error: std::error::Error + Send + Sync + 'static,
    {
        let repository: Arc<DynQueueRepository> = Arc::new(ErasedQueueRepository(queue_repository));
        self.queue = QueueService::new(repository, self.service.clone());
        self.queue_enabled = true;
        self
    }

    fn with_model_profiles(mut self, profiles: ModelProfileRegistry) -> Result<Self, Error> {
        self.provider = profiles.default_provider()?;
        self.model_profiles = Arc::new(RwLock::new(profiles));
        Ok(self)
    }

    /// Returns the limits used by newly accepted connections.
    pub const fn config(&self) -> MasterConfig {
        self.config
    }

    /// Enables the bounded local execution adapter for one named workspace.
    ///
    /// # Errors
    /// Returns a startup error for relative roots, empty workspace names, or
    /// invalid execution limits. No process or filesystem mutation occurs.
    ///
    /// # Panics
    /// This method does not panic for arbitrary paths or limits.
    pub fn with_local_execution(
        mut self,
        workspace: impl Into<String>,
        repository: PathBuf,
        worktree_root: PathBuf,
        blob_root: PathBuf,
        max_concurrent: usize,
    ) -> Result<Self, Error> {
        let workspace = WorkspaceName::try_new(workspace.into())?;
        if !repository.is_absolute() || !worktree_root.is_absolute() || !blob_root.is_absolute() {
            return Err(master_err!(
                Startup,
                "local execution configuration is invalid"
            ));
        }
        let executor = LocalExecutor::new(max_concurrent).map_err(|error| {
            master_err!(Startup, "local executor configuration is invalid", error,)
        })?;
        let blobs = FileBlobStore::new(blob_root)
            .map_err(|error| master_err!(Startup, "blob store configuration is invalid", error,))?;
        let execution = Arc::new(ExecutionRuntime {
            executor,
            worktrees: GitWorktreeManager::default(),
            blobs,
            repository,
            worktree_root,
            workspace,
            active_execution_cancellations: Mutex::new(HashMap::new()),
        });
        let run_command_tool = RunCommandTool {
            runtime: Arc::clone(&execution),
            definition: run_command_tool_definition()?,
        };
        let mut tools: HashMap<String, Arc<dyn agent::Tool>> = HashMap::new();
        tools.insert("run_command".to_owned(), Arc::new(run_command_tool));
        self.execution = Some(execution);
        self.tools = tools;
        Ok(self)
    }

    /// Loads persistent identity and trusted peers synchronously.
    ///
    /// # Errors
    ///
    /// Returns key-store or validation errors. No endpoint is returned after a
    /// failed load.
    ///
    /// # Blocking
    ///
    /// This constructor performs filesystem I/O on the calling thread. Use
    /// [`Self::with_key_store_async`] from an async context.
    pub fn with_key_store(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        key_store: Arc<dyn KeyStore>,
        alias: impl Into<String>,
        pairing: Option<PairingCode>,
    ) -> Result<Self, Error> {
        let alias = alias.into();
        let identity = key_store
            .load_or_create_identity(&alias)
            .map_err(|error| key_store_error("failed to load master identity", error))?;
        let trusted_peers = key_store
            .load_trusted_peers(&alias)
            .map_err(|error| key_store_error("failed to load trusted devices", error))?;
        validate_trusted_peers(&trusted_peers)?;
        Ok(Self::from_persistent_security(
            service,
            provider,
            SecurityState::persistent(
                identity,
                key_store,
                alias,
                trusted_peers,
                pairing,
                MasterTaskOwner::new(),
            ),
        ))
    }

    /// Loads key material in an owned blocking task before the endpoint serves.
    /// `task_owner` must outlive this future and any cancellation cleanup.
    ///
    /// # Errors
    ///
    /// Returns a key-store, validation, or lifecycle error when loading fails
    /// or the blocking task cannot be joined. A failed startup retains its task
    /// in `task_owner` until the caller drains it.
    ///
    /// # Cancellation
    ///
    /// Cancellation is observed while waiting for the blocking task. It drops
    /// this future's wait, but does not detach the task: `task_owner` retains
    /// its handle and must be drained by the caller. Started filesystem work
    /// may finish before that join completes.
    ///
    /// # Blocking
    ///
    /// Key-store filesystem operations run on Tokio's blocking pool, not on an
    /// async executor worker.
    ///
    /// # Cleanup
    ///
    /// The tracked blocking task is joined by `task_owner` or its
    /// process-level supervisor. A started task is never detached when this
    /// future is cancelled.
    ///
    /// # Panics
    ///
    /// This constructor does not intentionally panic for key-store,
    /// cancellation, or task-join failures; they are returned as [`Error`].
    pub async fn with_key_store_async(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        key_store: Arc<dyn KeyStore>,
        alias: impl Into<String>,
        pairing: Option<PairingCode>,
        task_owner: &MasterTaskOwner,
    ) -> Result<Self, Error> {
        let alias = alias.into();
        let loading_store = Arc::clone(&key_store);
        let loading_alias = alias.clone();
        let (result_sender, result_receiver) = ::tokio::sync::oneshot::channel();
        let task = ::tokio::task::spawn_blocking(move || {
            let result = (|| {
                let identity = loading_store
                    .load_or_create_identity(&loading_alias)
                    .map_err(|error| key_store_error("failed to load master identity", error))?;
                let trusted_peers = loading_store
                    .load_trusted_peers(&loading_alias)
                    .map_err(|error| key_store_error("failed to load trusted devices", error))?;
                Ok::<_, Error>((identity, trusted_peers))
            })();
            let _send_result = result_sender.send(result);
        });
        task_owner.blocking_tasks().track(task).map_err(|error| {
            master_err!(Lifecycle, "master key-store task was not owned", error,)
        })?;
        let (identity, trusted_peers) = result_receiver
            .await
            .map_err(|error| master_err!(Lifecycle, "master key-store task failed", error,))??;
        validate_trusted_peers(&trusted_peers)?;

        Ok(Self::from_persistent_security(
            service,
            provider,
            SecurityState::persistent(
                identity,
                key_store,
                alias,
                trusted_peers,
                pairing,
                task_owner.clone(),
            ),
        ))
    }

    fn from_persistent_security(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        security: SecurityState,
    ) -> Self {
        Self::bare(service, provider, security)
    }
}

struct HandlerTaskOwner {
    handlers: ::tokio::task::JoinSet<Result<(), Error>>,
    execution: Option<Arc<ExecutionRuntime>>,
    armed: bool,
}

impl HandlerTaskOwner {
    fn new(execution: Option<Arc<ExecutionRuntime>>) -> Self {
        Self {
            handlers: ::tokio::task::JoinSet::new(),
            execution,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for HandlerTaskOwner {
    fn drop(&mut self) {
        if !self.armed || self.handlers.is_empty() {
            return;
        }
        // Do not abort a handler with local execution in flight: dropping its
        // executor future cannot confirm process-group termination or worktree
        // cleanup. Signal it and transfer it to a bounded supervisor instead.
        let Some(execution) = &self.execution else {
            self.handlers.abort_all();
            return;
        };
        let _cancel_result = execution.cancel_active_execution();
        let mut handlers = std::mem::replace(&mut self.handlers, ::tokio::task::JoinSet::new());
        let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
            handlers.abort_all();
            return;
        };
        let finished = Arc::new(AtomicBool::new(false));
        let supervisor_finished = Arc::clone(&finished);
        let supervisor = runtime.spawn(async move {
            let mut first_error = None;
            let drain = async {
                while let Some(result) = handlers.join_next().await {
                    match result {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) if is_expected_peer_fault(&error) => {}
                        Ok(Err(error)) => {
                            first_error.get_or_insert(error);
                        }
                        Err(error) if !error.is_cancelled() => {
                            first_error.get_or_insert_with(|| {
                                master_err!(
                                    Lifecycle,
                                    "master connection handler task failed",
                                    error,
                                )
                            });
                        }
                        Err(_) => {}
                    }
                }
            };
            if ::tokio::time::timeout(HANDLER_CLEANUP_SUPERVISOR_TIMEOUT, drain)
                .await
                .is_err()
            {
                handlers.abort_all();
                while handlers.join_next().await.is_some() {}
                first_error.get_or_insert_with(|| {
                    master_err!(Lifecycle, "master execution cleanup supervisor timed out")
                });
            }
            if let Some(error) = first_error {
                record_supervisor_error(error);
            }
            finish_task_supervisor(&supervisor_finished);
        });
        register_task_supervisor(supervisor, finished);
    }
}

/// How [`MasterEndpoint::handle_append_message`] should generate the model
/// turn: over an established client connection (able to push
/// [`Message::ChatResponseChunk`] frames as they arrive) or without one
/// (always falls back to non-streaming completion; used when a command
/// arrives without an in-flight connection, e.g. direct in-process calls).
enum AppendMessageMode<'a> {
    NonStreaming,
    Streaming {
        connection: &'a mut ServerConnectionWriter,
        channel: &'a mut SecureChannel,
    },
}

struct StreamingTarget<'a> {
    connection: &'a mut ServerConnectionWriter,
    channel: &'a mut SecureChannel,
}

impl<R> MasterEndpoint<R>
where
    R: SessionRepository + Send + Sync + 'static,
{
    /// Serves clients until the returned future is cancelled.
    ///
    /// Connection handlers are bounded and supervised. Dropping this future
    /// cancels the accept loop and its task registry; use
    /// [`Self::serve_with_shutdown`] when callers need graceful close and
    /// drain semantics.
    ///
    /// Per-connection requests are handled sequentially. Commands arriving on
    /// different connections are ordered by the repository's acquisition
    /// order. Expected peer faults are contained to their connection. Internal
    /// handler failures are returned after the configured drain deadline.
    /// Once decrypted plaintext reaches the JSON boundary, an oversized text
    /// resource is rejected before frame materialization, answered with an
    /// uncorrelated [`WireErrorCode::ResourceLimit`], and then the connection
    /// is closed; it cannot partially commit a domain command.
    ///
    /// # Cancellation
    ///
    /// Cancellation stops accepting and cancels owned handlers at their
    /// transport or request cancellation points. A request may be partially
    /// committed before cancellation; retry it with its idempotent request ID.
    /// The endpoint's blocking-task owner remains responsible for cleanup.
    ///
    /// # Blocking
    ///
    /// Key-store operations run on Tokio's blocking pool. Handler service and
    /// transport work is asynchronous and bounded by the configured deadlines.
    ///
    /// # Cleanup
    ///
    /// Cancellation transfers handler and blocking-task cleanup to the
    /// process-level supervisor, which retains started blocking work and
    /// drains it in finite slices. Use [`Self::serve_with_shutdown`] when a
    /// caller-controlled shutdown signal and graceful drain are available.
    /// Failures observed after cancellation are available through
    /// [`take_process_supervisor_error`].
    ///
    /// # Errors
    ///
    /// Returns a transport, handler, join, or cleanup error from the serving
    /// loop. A clean peer close is handled by its supervised connection and
    /// does not by itself fail this method.
    ///
    /// # Panics
    ///
    /// This method does not intentionally panic for transport or service
    /// failures; those are returned as [`Error`].
    pub async fn serve(self, server: ServerTransport) -> Result<(), Error> {
        self.serve_with_shutdown(server, std::future::pending::<()>())
            .await
    }

    /// Serves clients until `shutdown` resolves, then closes and joins active
    /// handlers using the configured shutdown deadline.
    ///
    /// Cancellation of `shutdown` is observed between transport operations and
    /// while a request is being handled. A request may therefore be dropped
    /// before its service operation commits; callers must use the service's
    /// idempotent request identity when retrying an uncertain command.
    /// The shutdown timeout bounds the graceful handler and blocking-task
    /// drain. Started blocking work is retained by the process-level
    /// supervisor if it cannot be joined before that deadline; it is never
    /// detached or silently discarded.
    ///
    /// Commands on one connection are ordered by receive order. The user event
    /// commits before provider invocation. Provider failure or cancellation
    /// leaves that user event durable without an assistant event. If provider
    /// success races with assistant persistence failure or cancellation, the
    /// external provider effect is uncertain and a retry may invoke it again;
    /// once the assistant event commits, retries return it without provider
    /// recall. Once decrypted
    /// plaintext reaches the JSON boundary, an oversized text resource is
    /// rejected before frame materialization, answered with an uncorrelated
    /// [`WireErrorCode::ResourceLimit`], and then the connection is closed
    /// without changing domain state.
    ///
    /// # Errors
    ///
    /// Returns accept, handler, join, or drain errors. A clean peer close and
    /// a clean shutdown are successful outcomes.
    ///
    /// # Cancellation
    ///
    /// Cancellation stops the accept loop and aborts cancellable handlers.
    /// Started blocking tasks remain owned by the process-level supervisor.
    /// A request may have committed before cancellation; retry it with its
    /// idempotent request identity.
    ///
    /// # Blocking
    ///
    /// Key-store work uses Tokio's blocking pool. Handler and transport work
    /// remain asynchronous and use the configured I/O deadlines.
    ///
    /// # Cleanup
    ///
    /// Shutdown drains every owned handler and blocking task within the
    /// configured deadline. If it expires, unstarted blocking tasks are
    /// aborted and started operations remain owned by the process-level
    /// supervisor for finite follow-up drain slices. If the serving future
    /// itself is cancelled, its handlers and blocking tasks are transferred to
    /// that supervisor after aborting cancellable handlers.
    ///
    /// # Panics
    ///
    /// This method does not intentionally panic for transport, service, or
    /// shutdown failures; those are returned as [`Error`].
    pub async fn serve_with_shutdown<F>(
        self,
        server: ServerTransport,
        shutdown: F,
    ) -> Result<(), Error>
    where
        F: Future<Output = ()> + Send,
    {
        let config = self.config;
        let permits = Arc::new(::tokio::sync::Semaphore::new(config.max_connections));
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::watch::channel(false);
        let worker_shutdown = shutdown_receiver.clone();
        let worker_endpoint = self.clone();
        let queue_worker =
            ::tokio::spawn(async move { worker_endpoint.run_queue_worker(worker_shutdown).await });
        let mut handler_owner = HandlerTaskOwner::new(self.execution.clone());
        let mut shutdown = std::pin::pin!(shutdown);
        let mut first_error = None;
        let mut accepting = true;

        while accepting {
            ::tokio::select! {
                biased;
                _ = &mut shutdown => {
                    info!("master shutdown requested; draining connections");
                    accepting = false;
                }
                joined = handler_owner.handlers.join_next(), if !handler_owner.handlers.is_empty() => {
                    if let Some(result) = joined
                        && let Err(error) = supervised_handler_result(result)
                    {
                        first_error = Some(error);
                        accepting = false;
                    }
                }
                accepted = server.accept_until(operation_deadline(config.io_timeout)),
                    if permits.available_permits() > 0 => {
                    let connection = match accepted {
                        Ok(connection) => connection,
                        Err(error) if error.kind() == transport_server::ErrorKind::Timeout => {
                            continue;
                        }
                        // A per-attempt accept or handshake fault (a bad or
                        // abandoned connection) leaves the listener usable;
                        // only unexpected transport errors are fatal here.
                        Err(error) if error.kind() == transport_server::ErrorKind::Accept => {
                            warn!(error = %error.message(), "master rejected a client connection attempt");
                            continue;
                        }
                        Err(error) => {
                            error!(error = %error.message(), "master failed to accept a client");
                            first_error = Some(master_err!(
                                Transport,
                                "master failed to accept a client",
                                error,
                            ));
                            accepting = false;
                            continue;
                        }
                    };
                    let permit = match permits.clone().try_acquire_owned() {
                        Ok(permit) => permit,
                        Err(_error) => {
                            first_error = Some(master_err!(
                                Lifecycle,
                                "master connection capacity changed during accept"
                            ));
                            accepting = false;
                            continue;
                        }
                    };
                    debug!(
                        available_permits = permits.available_permits(),
                        "master accepted a connection"
                    );
                    let endpoint = self.clone();
                    let handler_shutdown = shutdown_receiver.clone();
                    handler_owner.handlers.spawn(async move {
                        let _permit = permit;
                        endpoint
                            .serve_connection(connection, handler_shutdown)
                            .await
                    });
                }
            }
        }

        let _send_result = shutdown_sender.send(true);
        server.shutdown();
        let (handler_drain, blocking_error, worker_result) = ::tokio::join!(
            drain_handlers(&mut handler_owner.handlers, config.shutdown_timeout),
            self.security.drain_blocking_tasks(config.shutdown_timeout),
            async {
                match ::tokio::time::timeout(config.shutdown_timeout, queue_worker).await {
                    Ok(Ok(result)) => result,
                    Ok(Err(error)) => {
                        Err(master_err!(Lifecycle, "queue worker task failed", error))
                    }
                    Err(error) => Err(master_err!(
                        Lifecycle,
                        "queue worker drain timed out",
                        error
                    )),
                }
            },
        );
        let HandlerDrain {
            error: drain_error,
            timed_out: handler_drain_timed_out,
        } = handler_drain;
        let result = first_error
            .or(drain_error)
            .or(blocking_error)
            .or(worker_result.err())
            .map_or(Ok(()), Err);
        match &result {
            Ok(()) => info!("master drained all connections"),
            Err(error) => error!(error = %error.message(), "master drain finished with an error"),
        }
        // A timed-out local-execution handler remains armed so Drop transfers
        // it to the bounded cleanup supervisor instead of aborting worktree
        // cleanup mid-flight. Fully drained handlers can be discarded here.
        if !handler_drain_timed_out {
            handler_owner.disarm();
        }
        result
    }

    /// Accepts and serves one client with the configured lifecycle limits.
    ///
    /// The accept and handshake operations are bounded by `io_timeout`.
    /// Dropping this future closes the owned connection. If a trust or other
    /// blocking operation was started, its join remains owned by the
    /// process-level supervisor.
    ///
    /// # Errors
    ///
    /// Returns an accept, handshake, protocol, transport, or service error.
    /// A peer fault applies only to this connection.
    ///
    /// # Cancellation
    ///
    /// Cancellation closes the accepted connection at its next transport
    /// cancellation point. A command may have committed before cancellation;
    /// retry with its request ID to resolve an uncertain result.
    ///
    /// # Cleanup
    ///
    /// The connection and the endpoint's owned blocking tasks are joined or
    /// drained until the configured deadline. A started blocking task that
    /// outlives the deadline remains owned by the process-level supervisor,
    /// which continues finite follow-up drain slices rather than detaching it.
    ///
    /// # Blocking
    ///
    /// Key-store work uses Tokio's blocking pool. Transport and service work
    /// remain asynchronous and use the configured I/O deadline.
    ///
    /// # Panics
    ///
    /// This method does not intentionally panic for transport, service, or
    /// cleanup failures; those are returned as [`Error`] or retained by the
    /// process-level supervisor after cancellation.
    pub async fn serve_once(self, server: ServerTransport) -> Result<(), Error> {
        let connection = server
            .accept_until(operation_deadline(self.config.io_timeout()))
            .await
            .map_err(|error| master_err!(Transport, "master failed to accept a client", error,))?;
        server.shutdown();
        let (_shutdown_sender, shutdown_receiver) = ::tokio::sync::watch::channel(false);
        let result = self.serve_connection(connection, shutdown_receiver).await;
        match (
            result,
            self.security
                .drain_blocking_tasks(self.config.shutdown_timeout)
                .await,
        ) {
            (Err(error), _) => Err(error),
            (Ok(()), Some(error)) => Err(error),
            (Ok(()), None) => Ok(()),
        }
    }

    async fn serve_connection(
        &self,
        mut connection: ServerConnection,
        mut shutdown: ::tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), Error> {
        let config = self.security.server_config.clone();
        let mut handshake = ServerHandshake::new(config).map_err(|error| {
            master_err!(SecureChannel, "failed to initialize secure channel", error,)
        })?;
        let first = ::tokio::select! {
            result = connection.recv_until(operation_deadline(self.config.io_timeout())) => result
                .map_err(|error| master_err!(Transport, "master failed to receive handshake", error,))?
                .ok_or_else(|| master_err!(SecureChannel, "client closed during handshake"))?,
            _ = shutdown.changed() => return Ok(()),
        };
        let response = handshake
            .receive(&first)
            .map_err(
                |error| master_err!(SecureChannel, "master rejected client handshake", error,),
            )?
            .ok_or_else(|| master_err!(SecureChannel, "client sent an incomplete handshake"))?;
        ::tokio::select! {
            result = connection.send_until(
                response.into(),
                operation_deadline(self.config.io_timeout()),
            ) => result
                .map_err(|error| master_err!(Transport, "master failed to send handshake", error,))?,
            _ = shutdown.changed() => return Ok(()),
        }
        let final_frame = ::tokio::select! {
            result = connection.recv_until(operation_deadline(self.config.io_timeout())) => result
                .map_err(|error| {
                    master_err!(Transport, "master failed to receive final handshake", error,)
                })?
                .ok_or_else(|| master_err!(SecureChannel, "client closed during handshake"))?,
            _ = shutdown.changed() => return Ok(()),
        };
        if handshake
            .receive(&final_frame)
            .map_err(|error| master_err!(SecureChannel, "master rejected final handshake", error,))?
            .is_some()
        {
            return Err(master_err!(
                SecureChannel,
                "server handshake did not finish"
            ));
        }
        let mut channel = handshake.finish().map_err(|error| {
            master_err!(
                SecureChannel,
                "master could not establish secure channel",
                error,
            )
        })?;
        debug!(
            peer = %peer_fingerprint(channel.peer_identity()),
            "master established a secure channel"
        );
        let mut queue_subscription = if self.security.is_trusted(channel.peer_identity())? {
            Some(self.subscribe_queue_changes(channel.peer_identity())?)
        } else {
            None
        };

        // Split so a queue-change broadcast can be pushed without cancelling a pending read:
        // `recv_until` is cancellation-unsafe, so its future is pinned and reused across select! iterations, not recreated.
        let (mut reader, mut writer) = connection.into_split();

        'serving: loop {
            let deadline = operation_deadline(self.config.io_timeout());
            let bytes = {
                let recv_future = reader.recv_until(deadline);
                tokio::pin!(recv_future);
                loop {
                    if let Some(subscription) = queue_subscription.as_mut() {
                        ::tokio::select! {
                            result = &mut recv_future => break result.map_err(|error| {
                                master_err!(Transport, "master failed to receive a frame", error,)
                            })?,
                            notification = subscription.recv() => match notification {
                                Some(message) => {
                                    self.send_frame_to(&mut writer, &mut channel, message).await?;
                                }
                                // The registry only drops a sender after a failed
                                // bounded send. Closing this one peer leaves every
                                // other collaborator and the worker unaffected.
                                None => break 'serving,
                            },
                            _ = shutdown.changed() => break 'serving,
                        }
                    } else {
                        ::tokio::select! {
                            result = &mut recv_future => break result.map_err(|error| {
                                master_err!(Transport, "master failed to receive a frame", error,)
                            })?,
                            _ = shutdown.changed() => break 'serving,
                        }
                    }
                }
            };
            let Some(bytes) = bytes else {
                break;
            };
            let plaintext = channel.decrypt(&bytes).map_err(|error| {
                master_err!(
                    SecureChannel,
                    "master received invalid encrypted frame",
                    error,
                )
            })?;
            let (response, mut close_after_response, request_id) = match decode_incoming_frame(
                &self.codec,
                &plaintext,
            ) {
                Ok(IncomingFrame::Request(frame)) => {
                    let frame = *frame;
                    let request_id = request_id_for_frame(&frame);
                    let peer = channel.peer_identity().clone();
                    let handling = self.handle(frame, &peer, &mut writer, &mut channel);
                    tokio::pin!(handling);
                    let response = ::tokio::select! {
                        response = &mut handling => response,
                        _ = shutdown.changed() => {
                            let Some(runtime) = self.execution.as_ref() else {
                                break;
                            };
                            if !runtime.cancel_active_execution()? {
                                break;
                            }
                            match ::tokio::time::timeout(
                                TOOL_CANCELLATION_CLEANUP_TIMEOUT,
                                &mut handling,
                            )
                            .await
                            {
                                Ok(Ok(_response)) => break,
                                Ok(Err(error)) if is_expected_execution_cancellation(&error) => break,
                                Ok(Err(error)) => return Err(error),
                                Err(error) => return Err(master_err!(
                                    Lifecycle,
                                    "model tool cleanup timed out during shutdown",
                                    error,
                                )),
                            }
                        },
                    };
                    let (response, close_after_response) = match response {
                        Ok(response) => (response, false),
                        Err(error) => {
                            warn!(
                                kind = ?error.kind(),
                                error = %error.message(),
                                "master command handling failed"
                            );
                            (
                                Frame::new(Message::Error {
                                    request_id,
                                    error: wire_error(&error),
                                }),
                                error.kind() == ErrorKind::Resource,
                            )
                        }
                    };
                    (response, close_after_response, request_id)
                }
                Ok(IncomingFrame::TextResourceLimit(error)) => (
                    Frame::new(Message::Error {
                        request_id: None,
                        error,
                    }),
                    true,
                    None,
                ),
                Err(error) => return Err(error),
            };
            let plaintext = match encode_outbound_frame(&self.codec, &response) {
                Ok(plaintext) => plaintext,
                Err(error) if error.kind() == ErrorKind::Resource => {
                    close_after_response = true;
                    let error_response = Frame::new(Message::Error {
                        request_id,
                        error: wire_error(&error),
                    });
                    encode_outbound_frame(&self.codec, &error_response).map_err(|error| {
                        master_err!(Codec, "master failed to encode resource error", error,)
                    })?
                }
                Err(error) => return Err(error),
            };
            let bytes = channel.encrypt(&plaintext).map_err(|error| {
                master_err!(SecureChannel, "master failed to encrypt response", error,)
            })?;
            ::tokio::select! {
                result = writer.send_until(
                    bytes.into(),
                    operation_deadline(self.config.io_timeout()),
                ) => result
                    .map_err(|error| {
                        master_err!(Transport, "master failed to send a response", error,)
                    })?,
                _ = shutdown.changed() => return Ok(()),
            }
            if close_after_response {
                break;
            }
            // A successful pairing changes this live connection into a
            // trusted collaborator without requiring a reconnect.
            if queue_subscription.is_none() && self.security.is_trusted(channel.peer_identity())? {
                queue_subscription = Some(self.subscribe_queue_changes(channel.peer_identity())?);
            }
        }
        debug!(
            peer = %peer_fingerprint(channel.peer_identity()),
            "master closing a client connection"
        );
        ::tokio::select! {
            result = writer.close_until(operation_deadline(self.config.io_timeout())) => result
                .map_err(|error| master_err!(Transport, "master failed to close a client", error,)),
            _ = shutdown.changed() => Ok(()),
        }
    }

    async fn handle(
        &self,
        frame: Frame,
        peer: &PeerIdentity,
        _connection: &mut ServerConnectionWriter,
        _channel: &mut SecureChannel,
    ) -> Result<Frame, Error> {
        frame
            .validate()
            .map_err(|error| master_err!(Protocol, "master rejected protocol frame", error,))?;
        match frame.message {
            Message::Command(Command::AppendMessage {
                request_id,
                session_id,
                content,
            }) if !self.queue_enabled => {
                self.security.require_trusted(peer)?;
                let _generation_guard = self.legacy_message_generation.lock().await;
                self.handle_append_message(
                    request_id,
                    session_id,
                    content,
                    AppendMessageMode::Streaming {
                        connection: _connection,
                        channel: _channel,
                    },
                )
                .await
            }
            Message::Command(command) => self.handle_command(command, peer).await,
            Message::Resume(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume(request).await
            }
            Message::ResumeQueue(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume_queue(request).await
            }
            Message::Event(_)
            | Message::CommandEvent(_)
            | Message::Pairing(_)
            | Message::ChatResponse(_)
            | Message::ChatResponseChunk(_)
            | Message::ExecutionResponse(_)
            | Message::Sync(_)
            | Message::SessionList(_)
            | Message::ModelProfileList(_)
            // Queue push delivery is not yet wired into the master (planned
            // for a later unit); reject these like any other non-request
            // message.
            | Message::QueueAccepted(_)
            | Message::QueueSnapshot(_)
            | Message::QueueItemDetail(_)
            | Message::QueueChanged(_)
            | Message::QueueSync(_)
            | Message::Error { .. } => {
                Err(master_err!(Protocol, "message is not a client request"))
            }
        }
    }

    async fn handle_command(&self, command: Command, peer: &PeerIdentity) -> Result<Frame, Error> {
        // Legacy immediate commands retain their wire spelling, but their
        // acceptance semantics are now the same durable queue admission as
        // the explicit enqueue commands.
        let command = match command {
            Command::Execute {
                request_id,
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            } if self.queue_enabled => Command::EnqueueExecute {
                request_id,
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            },
            command => command,
        };
        match command {
            Command::Pair { request_id, code } => {
                self.handle_pair(RequestId::from_uuid(request_id), code, peer)
                    .await
            }
            Command::CreateSession { request_id } => {
                self.security.require_trusted(peer)?;
                let semantic_request_id = RequestId::from_uuid(request_id);
                let command_identity = Command::CreateSession { request_id }.identity();
                let result = match self
                    .service
                    .created_session(semantic_request_id, command_identity)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not recover session creation", error,)
                    })? {
                    Some(result) => result,
                    None => {
                        let session_id = SessionId::new().map_err(|error| {
                            master_err!(Entropy, "failed to generate session identifier", error,)
                        })?;
                        let project_id = ProjectId::new().map_err(|error| {
                            master_err!(Entropy, "failed to generate project identifier", error,)
                        })?;
                        self.service
                            .start_session_command(
                                semantic_request_id,
                                command_identity,
                                session_id,
                                project_id,
                                Timestamp::now_utc(),
                            )
                            .await
                            .map_err(|error| {
                                master_err!(Service, "master could not create a session", error,)
                            })?
                    }
                };
                let session_id = result.session().id();
                let event =
                    result.session().events().first().ok_or_else(|| {
                        master_err!(Service, "created session has no initial event")
                    })?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id: session_id.into(),
                    event: to_wire_event(event),
                })))
            }
            Command::ListSessions {
                request_id,
                after,
                page_sessions,
            } => {
                self.security.require_trusted(peer)?;
                let after = (after != id_base::Id::nil()).then(|| SessionId::from_uuid(after));
                let page_sessions = usize::try_from(page_sessions).map_err(|error| {
                    master_err!(Protocol, "list sessions page size is invalid", error,)
                })?;
                let page = self
                    .service
                    .list_sessions(after, page_sessions)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not list sessions", error,)
                    })?;
                let sessions = page
                    .sessions()
                    .iter()
                    .map(|summary| protocol::WireSessionSummary {
                        session_id: summary.id().into(),
                        project_id: summary.project_id().into(),
                        created_at: protocol::WireTimestamp::from_timestamp(summary.created_at()),
                        status: summary.status().as_str().to_owned(),
                    })
                    .collect();
                Ok(Frame::new(Message::SessionList(
                    protocol::SessionListResponse {
                        request_id,
                        sessions,
                        has_more: page.has_more(),
                    },
                )))
            }
            Command::ListModelProfiles {
                request_id,
                session_id,
            } => {
                self.security.require_trusted(peer)?;
                let snapshot = self
                    .service
                    .session(SessionId::from_uuid(session_id))
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load the session", error,)
                    })?;
                let profiles = self.model_profiles.read().map_err(|_lock_error| {
                    master_err!(Lifecycle, "model profile registry lock is poisoned")
                })?;
                let active = snapshot
                    .model_profile()
                    .unwrap_or(profiles.default_profile.as_str());
                Ok(Frame::new(Message::ModelProfileList(
                    protocol::ModelProfileListResponse {
                        request_id,
                        session_id,
                        profiles: profiles.wire_profiles(Some(active)),
                    },
                )))
            }
            Command::SelectModelProfile {
                request_id,
                session_id,
                profile,
            } => {
                self.security.require_trusted(peer)?;
                if !self
                    .model_profiles
                    .read()
                    .map_err(|_lock_error| {
                        master_err!(Lifecycle, "model profile registry lock is poisoned")
                    })?
                    .contains(&profile)
                {
                    return Err(master_err!(
                        Unavailable,
                        "selected model profile is not configured"
                    ));
                }
                let identity = Command::SelectModelProfile {
                    request_id,
                    session_id,
                    profile: profile.clone(),
                }
                .identity();
                if self.queue_enabled {
                    let accepted = self
                        .queue
                        .enqueue_select_model_profile(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            identity,
                            profile,
                        )
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not enqueue model profile selection",
                                error
                            )
                        })?;
                    if !accepted.replayed() {
                        self.broadcast_queue_summary(accepted.item().summary())
                            .await;
                    }
                    self.queue_notify.notify_one();
                    return Ok(queue_accepted_frame(request_id, &accepted));
                }
                let outcome = self
                    .service
                    .select_model_profile_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        Command::SelectModelProfile {
                            request_id,
                            session_id,
                            profile: profile.clone(),
                        }
                        .identity(),
                        Timestamp::now_utc(),
                        profile,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not select a model profile", error,)
                    })?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::AddOpenRouterModelProfile {
                request_id,
                session_id,
                profile,
                model,
                api_key,
            } => {
                self.security.require_trusted(peer)?;
                let _configuration = self.model_profile_configuration.lock().await;
                let command_identity = Command::AddOpenRouterModelProfile {
                    request_id,
                    session_id,
                    profile: profile.clone(),
                    model: model.clone(),
                    api_key: api_key.clone(),
                }
                .identity();
                let selection_profile = profile.clone();
                let snapshot = self
                    .service
                    .session(SessionId::from_uuid(session_id))
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load the session", error,)
                    })?;
                let (config_path, credentials_path) = configured_model_paths()?;
                if clear_completed_profile_selection_intent(
                    &self.security.task_owner,
                    &config_path,
                    session_id,
                    request_id,
                    command_identity,
                    &selection_profile,
                    snapshot.status(),
                )
                .await?
                {
                    return Err(master_err!(
                        Service,
                        "model profile selection cannot be applied to a completed session"
                    ));
                }
                if let Some(existing_identity) = self
                    .service
                    .command_identity(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not recover model profile selection",
                            error
                        )
                    })?
                {
                    if existing_identity != command_identity {
                        return Err(master_err!(
                            Service,
                            "model profile request id conflicts with a prior command"
                        ));
                    }
                    let outcome = self
                        .service
                        .select_model_profile_command(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            command_identity,
                            Timestamp::now_utc(),
                            selection_profile.clone(),
                        )
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not replay model profile selection",
                                error
                            )
                        })?;
                    let profile_for_clear = selection_profile.clone();
                    run_owned_profile_task(&self.security.task_owner, move || {
                        clear_model_profile_selection_intent(
                            &config_path,
                            session_id,
                            request_id,
                            command_identity,
                            &profile_for_clear,
                        )
                    })
                    .await?;
                    return Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                        request_id,
                        session_id,
                        event: to_wire_event(outcome.event()),
                    })));
                }
                let config_path_for_clear = config_path.clone();
                let registry = run_owned_profile_task(&self.security.task_owner, move || {
                    prepare_openrouter_model_profile_selection(
                        ProfileSelectionRequest {
                            config_path,
                            credentials_path,
                            session_id,
                            request_id,
                            command_identity,
                            alias: profile,
                        },
                        model,
                        api_key.as_str().to_owned(),
                    )
                })
                .await?;
                {
                    let mut active = self.model_profiles.write().map_err(|_lock_error| {
                        master_err!(Lifecycle, "model profile registry lock is poisoned")
                    })?;
                    *active = registry;
                }
                let outcome = match self
                    .service
                    .select_model_profile_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        command_identity,
                        Timestamp::now_utc(),
                        selection_profile.clone(),
                    )
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        let snapshot = self
                            .service
                            .session(SessionId::from_uuid(session_id))
                            .await
                            .map_err(|reload_error| {
                                master_err!(
                                    Service,
                                    "master could not determine model profile selection outcome",
                                    reload_error
                                )
                            })?;
                        if snapshot.status() == SessionStatus::Completed {
                            let profile_for_clear = selection_profile.clone();
                            let config_for_clear = config_path_for_clear.clone();
                            run_owned_profile_task(&self.security.task_owner, move || {
                                clear_model_profile_selection_intent(
                                    &config_for_clear,
                                    session_id,
                                    request_id,
                                    command_identity,
                                    &profile_for_clear,
                                )
                            })
                            .await?;
                            return Err(master_err!(
                                Service,
                                "model profile selection cannot be applied to a completed session",
                                error
                            ));
                        }
                        return Err(master_err!(
                            Service,
                            "profile saved, but model selection failed",
                            error
                        ));
                    }
                };
                run_owned_profile_task(&self.security.task_owner, move || {
                    clear_model_profile_selection_intent(
                        &config_path_for_clear,
                        session_id,
                        request_id,
                        command_identity,
                        &selection_profile,
                    )
                })
                .await?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::AddModelProfile {
                request_id,
                session_id,
                profile,
                configuration,
                api_key,
            } => {
                self.security.require_trusted(peer)?;
                let _configuration_lock = self.model_profile_configuration.lock().await;
                let command_identity = Command::AddModelProfile {
                    request_id,
                    session_id,
                    profile: profile.clone(),
                    configuration: configuration.clone(),
                    api_key: api_key.clone(),
                }
                .identity();
                let selection_profile = profile.clone();
                let snapshot = self
                    .service
                    .session(SessionId::from_uuid(session_id))
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load the session", error)
                    })?;
                let (config_path, credentials_path) = configured_model_paths()?;
                if clear_completed_profile_selection_intent(
                    &self.security.task_owner,
                    &config_path,
                    session_id,
                    request_id,
                    command_identity,
                    &selection_profile,
                    snapshot.status(),
                )
                .await?
                {
                    return Err(master_err!(
                        Service,
                        "model profile selection cannot be applied to a completed session"
                    ));
                }
                if let Some(existing_identity) = self
                    .service
                    .command_identity(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not recover model profile selection",
                            error
                        )
                    })?
                {
                    if existing_identity != command_identity {
                        return Err(master_err!(
                            Service,
                            "model profile request id conflicts with a prior command"
                        ));
                    }
                    let outcome = self
                        .service
                        .select_model_profile_command(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            command_identity,
                            Timestamp::now_utc(),
                            selection_profile.clone(),
                        )
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not replay model profile selection",
                                error
                            )
                        })?;
                    let profile_for_clear = selection_profile.clone();
                    run_owned_profile_task(&self.security.task_owner, move || {
                        clear_model_profile_selection_intent(
                            &config_path,
                            session_id,
                            request_id,
                            command_identity,
                            &profile_for_clear,
                        )
                    })
                    .await?;
                    return Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                        request_id,
                        session_id,
                        event: to_wire_event(outcome.event()),
                    })));
                }
                let config_path_for_clear = config_path.clone();
                let registry = run_owned_profile_task(&self.security.task_owner, move || {
                    prepare_model_profile_selection(
                        ProfileSelectionRequest {
                            config_path,
                            credentials_path,
                            session_id,
                            request_id,
                            command_identity,
                            alias: profile,
                        },
                        configuration,
                        api_key.as_str().to_owned(),
                    )
                })
                .await?;
                {
                    let mut active = self.model_profiles.write().map_err(|_lock_error| {
                        master_err!(Lifecycle, "model profile registry lock is poisoned")
                    })?;
                    *active = registry;
                }
                let outcome = match self
                    .service
                    .select_model_profile_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        command_identity,
                        Timestamp::now_utc(),
                        selection_profile.clone(),
                    )
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        let snapshot = self
                            .service
                            .session(SessionId::from_uuid(session_id))
                            .await
                            .map_err(|reload_error| {
                                master_err!(
                                    Service,
                                    "master could not determine model profile selection outcome",
                                    reload_error
                                )
                            })?;
                        if snapshot.status() == SessionStatus::Completed {
                            let profile_for_clear = selection_profile.clone();
                            let config_for_clear = config_path_for_clear.clone();
                            run_owned_profile_task(&self.security.task_owner, move || {
                                clear_model_profile_selection_intent(
                                    &config_for_clear,
                                    session_id,
                                    request_id,
                                    command_identity,
                                    &profile_for_clear,
                                )
                            })
                            .await?;
                            return Err(master_err!(
                                Service,
                                "model profile selection cannot be applied to a completed session",
                                error
                            ));
                        }
                        return Err(master_err!(
                            Service,
                            "profile saved, but model selection failed",
                            error
                        ));
                    }
                };
                run_owned_profile_task(&self.security.task_owner, move || {
                    clear_model_profile_selection_intent(
                        &config_path_for_clear,
                        session_id,
                        request_id,
                        command_identity,
                        &selection_profile,
                    )
                })
                .await?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::AppendMessage {
                request_id,
                session_id,
                content,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::AppendMessage {
                    request_id,
                    session_id,
                    content: content.clone(),
                }
                .identity();
                if !self.queue_enabled {
                    // Keep the in-process compatibility path usable for
                    // endpoints that have not been given a queue repository
                    // (notably lightweight callers and fixtures). Production
                    // configured endpoints always admit through the queue.
                    let _generation_guard = self.legacy_message_generation.lock().await;
                    return self
                        .handle_append_message(
                            request_id,
                            session_id,
                            content,
                            AppendMessageMode::NonStreaming,
                        )
                        .await;
                }
                self.enqueue_message(request_id, session_id, content, identity)
                    .await
            }
            Command::CreateCheckpoint {
                request_id,
                session_id,
                label,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::CreateCheckpoint {
                    request_id,
                    session_id,
                    label: label.clone(),
                }
                .identity();
                if self.queue_enabled {
                    let accepted = self
                        .queue
                        .enqueue_checkpoint(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            identity,
                            label,
                        )
                        .await
                        .map_err(|error| {
                            master_err!(Service, "master could not enqueue checkpoint", error)
                        })?;
                    if !accepted.replayed() {
                        self.broadcast_queue_summary(accepted.item().summary())
                            .await;
                    }
                    self.queue_notify.notify_one();
                    return Ok(queue_accepted_frame(request_id, &accepted));
                }
                let outcome = self
                    .service
                    .create_checkpoint_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        Command::CreateCheckpoint {
                            request_id,
                            session_id,
                            label: label.clone(),
                        }
                        .identity(),
                        Timestamp::now_utc(),
                        label,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not create a checkpoint", error,)
                    })?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::CompleteSession {
                request_id,
                session_id,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::CompleteSession {
                    request_id,
                    session_id,
                }
                .identity();
                if self.queue_enabled {
                    let accepted = self
                        .queue
                        .enqueue_complete_session(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            identity,
                        )
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not enqueue session completion",
                                error
                            )
                        })?;
                    if !accepted.replayed() {
                        self.broadcast_queue_summary(accepted.item().summary())
                            .await;
                    }
                    self.queue_notify.notify_one();
                    return Ok(queue_accepted_frame(request_id, &accepted));
                }
                let outcome = self
                    .service
                    .complete_session_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        Command::CompleteSession {
                            request_id,
                            session_id,
                        }
                        .identity(),
                        Timestamp::now_utc(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not complete a session", error,)
                    })?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::Execute {
                request_id,
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            } => {
                self.security.require_trusted(peer)?;
                let runtime = self
                    .execution
                    .as_ref()
                    .ok_or_else(|| master_err!(Unavailable, "local execution is not configured"))?;
                if workspace != runtime.workspace.as_str() {
                    return Err(master_err!(
                        Protocol,
                        "execution workspace is not available"
                    ));
                }
                info!(
                    session = %session_id,
                    workspace = %workspace,
                    revision = %revision,
                    program = %program,
                    "execution requested"
                );
                // This lock covers recovery, execution, and commit so live
                // duplicates cannot start a second process. Durable storage is
                // the authority across restarts.
                let semantic_request = RequestId::from_uuid(request_id);
                let semantic_session = SessionId::from_uuid(session_id);
                // Round-trip the payload through one `Command::Execute` value
                // to compute its identity, then reclaim the owned fields for
                // the rest of this arm instead of cloning each of them.
                let identity_command = Command::Execute {
                    request_id,
                    session_id,
                    workspace,
                    revision,
                    program,
                    arguments,
                    directory,
                    environment,
                    timeout_ms,
                    output_limit,
                };
                let identity = identity_command.identity();
                let Command::Execute {
                    revision,
                    program,
                    arguments,
                    directory,
                    environment,
                    ..
                } = identity_command
                else {
                    return Err(master_err!(
                        Lifecycle,
                        "execution identity round-trip lost its command variant"
                    ));
                };
                if let Some(event) = self
                    .service
                    .execution_result(semantic_session, semantic_request)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not recover execution result", error,)
                    })?
                {
                    let event_log::EventPayload::ExecutionResult(result) = event.payload() else {
                        return Err(master_err!(
                            Service,
                            "execution lookup returned another event type"
                        ));
                    };
                    if result.command_identity() != identity {
                        return Err(master_err!(
                            Service,
                            "execution request id conflicts with a committed command"
                        ));
                    }
                    return Ok(execution_response_frame(
                        request_id, session_id, &event, result,
                    ));
                }
                if self
                    .service
                    .command_identity(semantic_session, semantic_request)
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not preflight execution request",
                            error,
                        )
                    })?
                    .is_some()
                {
                    return Err(master_err!(
                        Service,
                        "execution request id is already used by another command"
                    ));
                }
                // Admission checks session existence/lifecycle before creating
                // any worktree or process.
                let snapshot = self
                    .service
                    .session(semantic_session)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "execution session is unavailable", error,)
                    })?;
                if snapshot.status() != session::SessionStatus::Active {
                    return Err(master_err!(Lifecycle, "execution session is complete"));
                }
                match self
                    .service
                    .reserve_execution_attempt(semantic_session, semantic_request, identity)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not reserve execution attempt", error,)
                    })? {
                    session::ExecutionAttemptReservation::New => {}
                    session::ExecutionAttemptReservation::Existing => {
                        // A concurrent first caller may have committed after
                        // the earlier replay preflight. Recheck once under the
                        // reservation outcome before reporting uncertainty.
                        if let Some(event) = self
                            .service
                            .execution_result(semantic_session, semantic_request)
                            .await
                            .map_err(|error| {
                                master_err!(
                                    Service,
                                    "master could not recover execution result",
                                    error,
                                )
                            })?
                        {
                            let event_log::EventPayload::ExecutionResult(result) = event.payload()
                            else {
                                return Err(master_err!(
                                    Service,
                                    "execution lookup returned another event type"
                                ));
                            };
                            if result.command_identity() != identity {
                                return Err(master_err!(
                                    Service,
                                    "execution request id conflicts with a committed command"
                                ));
                            }
                            return Ok(execution_response_frame(
                                request_id, session_id, &event, result,
                            ));
                        }
                        return Err(master_err!(
                            Service,
                            "execution outcome is uncertain because a prior attempt may have run",
                        ));
                    }
                }
                let mut command = CommandRequest::new(
                    program,
                    arguments.into_iter().map(Into::into).collect(),
                    Duration::from_millis(timeout_ms),
                    output_limit,
                )
                .map_err(|error| master_err!(Protocol, "execution command is invalid", error,))?;
                if let Some(directory) = directory {
                    command = command.with_directory(RelativeDirectory::new(directory).map_err(
                        |error| master_err!(Protocol, "execution directory is invalid", error,),
                    )?);
                }
                for (key, value) in environment {
                    command = command.with_environment(key, value).map_err(|error| {
                        master_err!(Protocol, "execution environment is invalid", error,)
                    })?;
                }
                let branch =
                    BranchName::new(format!("tau/execute/{request_id}")).map_err(|error| {
                        master_err!(Protocol, "execution branch is invalid", error,)
                    })?;
                let worktree_request = WorktreeRequest::new(
                    runtime.repository.clone(),
                    runtime.worktree_root.join(request_id.to_string()),
                    branch,
                    revision,
                )
                .map_err(|error| {
                    master_err!(Protocol, "execution worktree request is invalid", error,)
                })?;
                let control =
                    OperationControl::new(Duration::from_millis(timeout_ms)).map_err(|error| {
                        master_err!(Protocol, "execution deadline is invalid", error,)
                    })?;
                let cancellation = Cancellation::default();
                let _active_execution = runtime.install_execution_cancellation(
                    format!("execute/{request_id}"),
                    cancellation.clone(),
                )?;
                let worktree = runtime
                    .worktrees
                    .create(worktree_request, control)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "execution worktree creation failed", error,)
                    })?;
                let result = with_worktree(runtime, worktree, async |worktree| {
                    let command_result = runtime
                        .executor
                        .execute(worktree.path(), command, cancellation)
                        .await
                        .map_err(|error| master_err!(Service, "local execution failed", error,))?;
                    info!(
                        session = %session_id,
                        status = ?command_result.status(),
                        "execution completed"
                    );
                    let stdout_artifact = store_execution_output(
                        &runtime.blobs,
                        command_result.stdout(),
                        output_limit,
                    )
                    .await?;
                    let stderr_artifact = store_execution_output(
                        &runtime.blobs,
                        command_result.stderr(),
                        output_limit,
                    )
                    .await?;
                    execution_event_result(
                        semantic_request,
                        identity,
                        &command_result,
                        stdout_artifact,
                        stderr_artifact,
                    )
                })
                .await?;
                let outcome = self
                    .service
                    .append_execution_result(
                        semantic_session,
                        semantic_request,
                        identity,
                        Timestamp::now_utc(),
                        result,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not persist execution result", error,)
                    })?;
                let event_log::EventPayload::ExecutionResult(result) = outcome.event().payload()
                else {
                    return Err(master_err!(
                        Service,
                        "execution append returned another event type"
                    ));
                };
                Ok(execution_response_frame(
                    request_id,
                    session_id,
                    outcome.event(),
                    result,
                ))
            }
            Command::Resume(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume(request).await
            }
            Command::EnqueueMessage {
                request_id,
                session_id,
                content,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::EnqueueMessage {
                    request_id,
                    session_id,
                    content: content.clone(),
                }
                .identity();
                self.enqueue_message(request_id, session_id, content, identity)
                    .await
            }
            Command::EnqueueExecute {
                request_id,
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::EnqueueExecute {
                    request_id,
                    session_id,
                    workspace: workspace.clone(),
                    revision: revision.clone(),
                    program: program.clone(),
                    arguments: arguments.clone(),
                    directory: directory.clone(),
                    environment: environment.clone(),
                    timeout_ms,
                    output_limit,
                }
                .identity();
                let snapshot = self
                    .service
                    .session(SessionId::from_uuid(session_id))
                    .await
                    .map_err(|error| {
                        master_err!(Service, "execution session is unavailable", error)
                    })?;
                if snapshot.status() != SessionStatus::Active {
                    return Err(master_err!(Lifecycle, "execution session is complete"));
                }
                let accepted = self
                    .queue
                    .enqueue_execute(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        identity,
                        workspace,
                        revision,
                        program,
                        arguments,
                        directory,
                        environment,
                        timeout_ms,
                        output_limit,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not enqueue execution", error)
                    })?;
                if !accepted.replayed() {
                    self.broadcast_queue_summary(accepted.item().summary())
                        .await;
                }
                self.queue_notify.notify_one();
                Ok(queue_accepted_frame(request_id, &accepted))
            }
            Command::ListQueue {
                request_id,
                after,
                page_items,
            } => {
                self.security.require_trusted(peer)?;
                let after = after.map(session::QueueItemId::from_uuid);
                let page_items = usize::try_from(page_items).map_err(|error| {
                    master_err!(Protocol, "list queue page size is invalid", error,)
                })?;
                let page = self.queue.list(after, page_items).await.map_err(|error| {
                    master_err!(Service, "master could not list the queue", error,)
                })?;
                let items = page
                    .items()
                    .iter()
                    .map(to_wire_queue_item_summary)
                    .collect();
                Ok(Frame::new(Message::QueueSnapshot(
                    protocol::QueueSnapshotResponse {
                        request_id,
                        items,
                        queue_revision: page.queue_revision().value(),
                        has_more: page.has_more(),
                        cursor: page.cursor().value(),
                    },
                )))
            }
            Command::GetQueueItem {
                request_id,
                item_id,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let detail = self
                    .queue
                    .load_detail(item_id)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load queue item", error)
                    })?
                    .ok_or_else(|| master_err!(Service, "queue item was not found"))?;
                Ok(Frame::new(Message::QueueItemDetail(
                    protocol::QueueItemDetailResponse {
                        request_id,
                        item: to_wire_queue_item_summary(detail.summary()),
                        payload: protocol::WireQueueItemPayload::from(detail.payload().clone()),
                    },
                )))
            }
            Command::MoveQueueItemRelative {
                request_id,
                item_id,
                expected_queue_revision,
                expected_item_revision,
                anchor,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let expected_queue_revision = queue_revision_from_wire(expected_queue_revision)?;
                let expected_item_revision = queue_revision_from_wire(expected_item_revision)?;
                let command_identity = Command::MoveQueueItemRelative {
                    request_id,
                    item_id: item_id.into_uuid(),
                    expected_queue_revision: expected_queue_revision.value(),
                    expected_item_revision: expected_item_revision.value(),
                    anchor,
                }
                .identity();
                let change = self
                    .queue
                    .move_relative_item_idempotent(
                        IdempotencyKey::new(RequestId::from_uuid(request_id), command_identity),
                        item_id,
                        expected_queue_revision,
                        expected_item_revision,
                        queue_move_anchor_from_wire(anchor),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not move the queue item", error)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(queue_changed_frame(Some(request_id), &change))
            }
            Command::MoveQueueItem {
                request_id,
                item_id,
                expected_queue_revision,
                expected_item_revision,
                position,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let expected_queue_revision = queue_revision_from_wire(expected_queue_revision)?;
                let expected_item_revision = queue_revision_from_wire(expected_item_revision)?;
                let position = session::QueuePosition::new(position).map_err(|error| {
                    master_err!(Protocol, "move queue item position is invalid", error,)
                })?;
                let command_identity = Command::MoveQueueItem {
                    request_id,
                    item_id: item_id.into_uuid(),
                    expected_queue_revision: expected_queue_revision.value(),
                    expected_item_revision: expected_item_revision.value(),
                    position: position.value(),
                }
                .identity();
                let change = self
                    .queue
                    .move_item_idempotent(
                        IdempotencyKey::new(RequestId::from_uuid(request_id), command_identity),
                        item_id,
                        expected_queue_revision,
                        expected_item_revision,
                        position,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not move the queue item", error,)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(queue_changed_frame(Some(request_id), &change))
            }
            Command::ReplaceQueueItem {
                request_id,
                item_id,
                expected_queue_revision,
                expected_item_revision,
                payload,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let expected_queue_revision = queue_revision_from_wire(expected_queue_revision)?;
                let expected_item_revision = queue_revision_from_wire(expected_item_revision)?;
                let command_identity = Command::ReplaceQueueItem {
                    request_id,
                    item_id: item_id.into_uuid(),
                    expected_queue_revision: expected_queue_revision.value(),
                    expected_item_revision: expected_item_revision.value(),
                    payload: payload.clone(),
                }
                .identity();
                let payload = queue_payload_from_wire(payload)?;
                let change = self
                    .queue
                    .replace_item_idempotent(
                        IdempotencyKey::new(RequestId::from_uuid(request_id), command_identity),
                        item_id,
                        expected_queue_revision,
                        expected_item_revision,
                        payload,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not replace the queue item", error,)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(queue_changed_frame(Some(request_id), &change))
            }
            Command::CancelQueueItem {
                request_id,
                item_id,
                expected_queue_revision,
                expected_item_revision,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let expected_queue_revision = queue_revision_from_wire(expected_queue_revision)?;
                let expected_item_revision = queue_revision_from_wire(expected_item_revision)?;
                let command_identity = Command::CancelQueueItem {
                    request_id,
                    item_id: item_id.into_uuid(),
                    expected_queue_revision: expected_queue_revision.value(),
                    expected_item_revision: expected_item_revision.value(),
                }
                .identity();
                let change = self
                    .queue
                    .cancel_item_idempotent(
                        IdempotencyKey::new(RequestId::from_uuid(request_id), command_identity),
                        item_id,
                        expected_queue_revision,
                        expected_item_revision,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not cancel the queue item", error,)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(queue_changed_frame(Some(request_id), &change))
            }
            Command::ResumeQueue(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume_queue(request).await
            }
        }
    }

    /// Registers one paired peer for unsolicited queue changes.
    fn subscribe_queue_changes(
        &self,
        peer: &PeerIdentity,
    ) -> Result<::tokio::sync::mpsc::Receiver<Message>, Error> {
        self.security.require_trusted(peer)?;
        Ok(self.queue_subscribers.subscribe())
    }

    /// Queues an unsolicited durable change for every currently connected
    /// trusted collaborator. Delivery failure is intentionally best-effort:
    /// `ResumeQueue` is the authoritative recovery path.
    async fn broadcast_queue_change(&self, change: &session::QueueChange) {
        self.queue_subscribers
            .broadcast(Message::QueueChanged(protocol::QueueChangedResponse {
                request_id: None,
                sequence: change.sequence().value(),
                item: to_wire_queue_item_summary(change.item()),
            }))
            .await;
    }

    /// Broadcasts a just-committed summary when an older port returns the
    /// item but not its feed row. Queue revisions and change sequences are
    /// advanced together by the sole SQLite queue writer (revision begins at
    /// one and the feed begins at zero), preserving the wire cursor.
    async fn broadcast_queue_summary(&self, summary: &session::QueueItemSummary) {
        let sequence =
            session::QueueChangeSequence::new(summary.queue_revision().value().saturating_sub(1));
        self.queue_subscribers
            .broadcast(Message::QueueChanged(protocol::QueueChangedResponse {
                request_id: None,
                sequence: sequence.value(),
                item: to_wire_queue_item_summary(summary),
            }))
            .await;
    }

    /// Runs the single durable queue worker until endpoint shutdown.
    ///
    /// Recovery is performed before the first claim. Each claim is fenced and
    /// leases for a finite interval; shutdown stops new claims and leaves an
    /// in-flight item running for the repository's explicit recovery policy.
    async fn run_queue_worker(
        &self,
        mut shutdown: ::tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), Error> {
        if !self.queue_enabled {
            return Ok(());
        }
        let worker_id = session::QueueWorkerId::new(format!(
            "master-{}",
            id_base::Id::new_v4().map_err(|error| master_err!(
                Entropy,
                "failed to create queue worker id",
                error
            ))?
        ))
        .map_err(|error| master_err!(Lifecycle, "queue worker id is invalid", error))?;
        let worker_lease_until = Timestamp::from_unix_timestamp(
            Timestamp::now_utc()
                .unix_timestamp()
                .saturating_add(QUEUE_WORKER_LEASE.as_secs() as i64),
        )
        .map_err(|error| master_err!(Lifecycle, "queue worker lease is invalid", error))?;
        let Some(worker_lease) = self
            .queue
            .acquire_worker(worker_id.clone(), worker_lease_until)
            .await
            .map_err(|error| {
                master_err!(Service, "master could not acquire queue worker", error)
            })?
        else {
            return Err(master_err!(
                Lifecycle,
                "another master owns the queue worker"
            ));
        };
        let result = async {
            loop {
                if *shutdown.borrow() {
                    return Ok(());
                }
                // Renewing on every polling turn keeps ownership fresh while the
                // worker is idle. The lease is intentionally longer than the
                // maximum configured operation, so an active claim cannot outlive
                // its owner between polling turns.
                let renewal_until = Timestamp::from_unix_timestamp(
                    Timestamp::now_utc()
                        .unix_timestamp()
                        .saturating_add(QUEUE_WORKER_LEASE.as_secs() as i64),
                )
                .map_err(|error| master_err!(Lifecycle, "queue worker lease is invalid", error))?;
                if self
                    .queue
                    .acquire_worker(worker_id.clone(), renewal_until)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not renew queue worker", error)
                    })?
                    .is_none()
                {
                    return Err(master_err!(Lifecycle, "queue worker lease was lost"));
                }
                let now = Timestamp::now_utc();
                // Recovery must be revisited after startup as leases can expire
                // while the worker is idle (including when a prior master was
                // still shutting down). A one-shot startup pass can otherwise
                // strand the queue until a second restart.
                let recovered = self
                    .queue
                    .recover_expired_claims(now)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not recover queue claims", error)
                    })?;
                if !recovered.is_empty() {
                    for change in &recovered {
                        self.broadcast_queue_change(change).await;
                    }
                    self.queue_notify.notify_one();
                }
                let lease_until = Timestamp::from_unix_timestamp(
                    now.unix_timestamp()
                        .saturating_add(QUEUE_WORKER_LEASE.as_secs() as i64),
                )
                .map_err(|error| master_err!(Lifecycle, "queue worker lease is invalid", error))?;
                let claim = self
                    .queue
                    .claim_next(worker_id.clone(), lease_until)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not claim queue work", error)
                    })?;
                let Some(claim) = claim else {
                    ::tokio::select! {
                        _ = self.queue_notify.notified() => {},
                        _ = ::tokio::time::sleep(QUEUE_WORKER_POLL_INTERVAL) => {},
                        _ = shutdown.changed() => return Ok(()),
                    }
                    continue;
                };
                self.broadcast_queue_summary(claim.item().summary()).await;
                if let Err(error) = self.execute_queue_claim(&claim, &mut shutdown).await {
                    warn!(item = %claim.item().summary().id(), error = %error.message(), "queue worker could not execute claimed item");
                    // A model or process failure can follow an external effect;
                    // prefer the conservative terminal state over an automatic rerun.
                    let completion = self
                        .queue
                        .mark_claim_unknown(claim.item().summary().id(), claim.fence())
                        .await;
                    match completion {
                        Ok(change) => self.broadcast_queue_change(&change).await,
                        Err(completion_error) => {
                            return Err(master_err!(
                                Service,
                                "master could not resolve failed queue claim",
                                completion_error
                            ));
                        }
                    }
                }
                self.queue_notify.notify_one();
            }
        };
        let result = result.await;
        self.queue
            .release_worker(worker_lease)
            .await
            .map_err(|error| {
                master_err!(Service, "master could not release queue worker", error)
            })?;
        result
    }

    async fn execute_queue_claim(
        &self,
        claim: &session::QueueClaim,
        shutdown: &mut ::tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), Error> {
        let summary = claim.item().summary();
        match claim.item().payload() {
            session::QueueItemPayload::Message { content } => {
                let command_identity = Command::EnqueueMessage {
                    request_id: summary.request_id().into_uuid(),
                    session_id: summary.session_id().into_uuid(),
                    content: content.clone(),
                }
                .identity();
                self.queue
                    .append_queued_message(
                        summary.session_id(),
                        summary.request_id(),
                        command_identity,
                        Timestamp::now_utc(),
                        content.clone(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not append queued message", error)
                    })?;
                let snapshot =
                    self.service
                        .session(summary.session_id())
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not load queued message session",
                                error
                            )
                        })?;
                let provider = {
                    let profiles = self.model_profiles.read().map_err(|_error| {
                        master_err!(Lifecycle, "model profile registry lock is poisoned")
                    })?;
                    let profile = snapshot
                        .model_profile()
                        .unwrap_or(profiles.default_profile.as_str());
                    profiles.provider(profile).cloned().ok_or_else(|| {
                        master_err!(Unavailable, "selected model profile is not configured")
                    })?
                };
                let history = self
                    .queued_message_history(summary.session_id(), snapshot.last_sequence())
                    .await?;
                let request = ChatRequest::try_new(summary.request_id(), history, content.clone())
                    .map_err(|error| {
                        master_err!(Model, "queued model request is invalid", error)
                    })?;
                let generation = self.complete_with_tools(
                    provider.as_ref(),
                    summary.request_id(),
                    summary.session_id().into(),
                    request,
                );
                tokio::pin!(generation);
                let (response, _usage) = ::tokio::select! {
                    result = ::tokio::time::timeout(self.config.model_timeout(), &mut generation) => result
                        .map_err(|error| master_err!(Model, "queued model completion timed out", error))??,
                    _ = shutdown.changed() => return Err(master_err!(Lifecycle, "queue worker stopped during message generation")),
                };
                let change = self
                    .queue
                    .complete_message(
                        summary.id(),
                        claim.fence(),
                        summary.session_id(),
                        summary.request_id(),
                        Timestamp::now_utc(),
                        response,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not complete queued message", error)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(())
            }
            session::QueueItemPayload::CreateCheckpoint { label } => {
                let identity = Command::CreateCheckpoint {
                    request_id: summary.request_id().into_uuid(),
                    session_id: summary.session_id().into_uuid(),
                    label: label.clone(),
                }
                .identity();
                let change = self
                    .queue
                    .complete_checkpoint(
                        summary.id(),
                        claim.fence(),
                        summary.session_id(),
                        summary.request_id(),
                        identity,
                        Timestamp::now_utc(),
                        label.clone(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not complete queued checkpoint",
                            error
                        )
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(())
            }
            session::QueueItemPayload::CompleteSession => {
                let identity = Command::CompleteSession {
                    request_id: summary.request_id().into_uuid(),
                    session_id: summary.session_id().into_uuid(),
                }
                .identity();
                let change = self
                    .queue
                    .complete_session(
                        summary.id(),
                        claim.fence(),
                        summary.session_id(),
                        summary.request_id(),
                        identity,
                        Timestamp::now_utc(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not complete queued session", error)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(())
            }
            session::QueueItemPayload::SelectModelProfile { profile } => {
                let identity = Command::SelectModelProfile {
                    request_id: summary.request_id().into_uuid(),
                    session_id: summary.session_id().into_uuid(),
                    profile: profile.clone(),
                }
                .identity();
                let change = self
                    .queue
                    .complete_model_profile(
                        summary.id(),
                        claim.fence(),
                        summary.session_id(),
                        summary.request_id(),
                        identity,
                        Timestamp::now_utc(),
                        profile.clone(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not complete queued model selection",
                            error
                        )
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(())
            }
            session::QueueItemPayload::Execute(payload) => {
                self.execute_queued_execution(claim, payload).await
            }
        }
    }

    /// Loads the bounded conversational prefix for a queued message. The
    /// command's own persisted user event is the current session tail when a
    /// FIFO claim begins, so it is excluded: it remains the request content,
    /// not duplicated as a history turn.
    async fn queued_message_history(
        &self,
        session_id: SessionId,
        last_sequence: u64,
    ) -> Result<Vec<ChatTurn>, Error> {
        let history_start = last_sequence
            .saturating_sub(HISTORY_WINDOW_EVENTS as u64)
            .max(1);
        if history_start >= last_sequence {
            return Ok(Vec::new());
        }
        let page = self
            .service
            .event_page(
                session_id,
                history_start,
                (last_sequence - history_start) as usize,
            )
            .await
            .map_err(|error| {
                master_err!(Service, "master could not load queued chat history", error)
            })?;
        Ok(page
            .events()
            .iter()
            .filter_map(|event| match event.payload() {
                event_log::EventPayload::Message { content } => {
                    ChatTurn::try_new(ChatRole::User, content.clone()).ok()
                }
                event_log::EventPayload::AssistantResponse(response) => {
                    ChatTurn::try_new(ChatRole::Assistant, response.content()).ok()
                }
                _ => None,
            })
            .collect())
    }

    /// Executes a previously claimed argv payload. The execution-attempt
    /// reservation is acquired before creating a worktree or process, so an
    /// expired/recovered direct execution can never be silently launched
    /// twice.
    async fn execute_queued_execution(
        &self,
        claim: &session::QueueClaim,
        payload: &session::QueueExecutePayload,
    ) -> Result<(), Error> {
        let summary = claim.item().summary();
        let runtime = self
            .execution
            .as_ref()
            .ok_or_else(|| master_err!(Unavailable, "local execution is not configured"))?;
        if payload.workspace() != runtime.workspace.as_str() {
            return Err(master_err!(
                Protocol,
                "execution workspace is not available"
            ));
        }
        let request_id = summary.request_id().into_uuid();
        let session_id = summary.session_id().into_uuid();
        let identity = Command::EnqueueExecute {
            request_id,
            session_id,
            workspace: payload.workspace().to_owned(),
            revision: payload.revision().to_owned(),
            program: payload.program().to_owned(),
            arguments: payload.arguments().to_vec(),
            directory: payload.directory().map(ToOwned::to_owned),
            environment: payload.environment().clone(),
            timeout_ms: payload.timeout_ms(),
            output_limit: payload.output_limit(),
        }
        .identity();
        match self
            .queue
            .reserve_execution_attempt(summary.session_id(), summary.request_id(), identity)
            .await
            .map_err(|error| {
                master_err!(Service, "master could not reserve queued execution", error)
            })? {
            session::ExecutionAttemptReservation::New => {}
            session::ExecutionAttemptReservation::Existing => {
                return Err(master_err!(
                    Lifecycle,
                    "queued execution outcome is uncertain because a prior attempt may have run"
                ));
            }
        }
        let mut command = CommandRequest::new(
            payload.program().to_owned(),
            payload
                .arguments()
                .iter()
                .cloned()
                .map(Into::into)
                .collect(),
            Duration::from_millis(payload.timeout_ms()),
            payload.output_limit(),
        )
        .map_err(|error| master_err!(Protocol, "queued execution command is invalid", error))?;
        if let Some(directory) = payload.directory() {
            command =
                command.with_directory(RelativeDirectory::new(directory.to_owned()).map_err(
                    |error| master_err!(Protocol, "queued execution directory is invalid", error),
                )?);
        }
        for (key, value) in payload.environment() {
            command = command
                .with_environment(key.clone(), value.clone())
                .map_err(|error| {
                    master_err!(Protocol, "queued execution environment is invalid", error)
                })?;
        }
        let branch = BranchName::new(format!("tau/execute/{request_id}"))
            .map_err(|error| master_err!(Protocol, "queued execution branch is invalid", error))?;
        let worktree_request = WorktreeRequest::new(
            runtime.repository.clone(),
            runtime.worktree_root.join(request_id.to_string()),
            branch,
            payload.revision().to_owned(),
        )
        .map_err(|error| {
            master_err!(
                Protocol,
                "queued execution worktree request is invalid",
                error
            )
        })?;
        let control = OperationControl::new(Duration::from_millis(payload.timeout_ms())).map_err(
            |error| master_err!(Protocol, "queued execution deadline is invalid", error),
        )?;
        let cancellation = Cancellation::default();
        let _active_execution = runtime.install_execution_cancellation(
            format!("queue-execute/{request_id}"),
            cancellation.clone(),
        )?;
        let worktree = runtime
            .worktrees
            .create(worktree_request, control)
            .await
            .map_err(|error| {
                master_err!(Service, "queued execution worktree creation failed", error)
            })?;
        let result = with_worktree(runtime, worktree, async |worktree| {
            let command_result = runtime
                .executor
                .execute(worktree.path(), command, cancellation)
                .await
                .map_err(|error| master_err!(Service, "queued local execution failed", error))?;
            let stdout_artifact = store_execution_output(
                &runtime.blobs,
                command_result.stdout(),
                payload.output_limit(),
            )
            .await?;
            let stderr_artifact = store_execution_output(
                &runtime.blobs,
                command_result.stderr(),
                payload.output_limit(),
            )
            .await?;
            execution_event_result(
                summary.request_id(),
                identity,
                &command_result,
                stdout_artifact,
                stderr_artifact,
            )
        })
        .await?;
        let change = self
            .queue
            .complete_execution(
                summary.id(),
                claim.fence(),
                summary.session_id(),
                summary.request_id(),
                identity,
                Timestamp::now_utc(),
                result,
            )
            .await
            .map_err(|error| {
                master_err!(Service, "master could not complete queued execution", error)
            })?;
        self.broadcast_queue_change(&change).await;
        Ok(())
    }

    /// Accepts a message into the durable queue without waiting for model
    /// generation. The worker owns the later provider call.
    async fn enqueue_message(
        &self,
        request_id: id_base::Id,
        session_id: id_base::Id,
        content: String,
        identity: id_base::CommandIdentity,
    ) -> Result<Frame, Error> {
        let accepted = self
            .queue
            .enqueue_message(
                SessionId::from_uuid(session_id),
                RequestId::from_uuid(request_id),
                identity,
                Timestamp::now_utc(),
                content,
            )
            .await
            .map_err(|error| master_err!(Service, "master could not enqueue message", error))?;
        if !accepted.replayed() {
            self.broadcast_queue_summary(accepted.item().summary())
                .await;
        }
        self.queue_notify.notify_one();
        Ok(queue_accepted_frame(request_id, &accepted))
    }

    /// Handles one `AppendMessage` command: commits the user event, then
    /// either replays an already-durable assistant response or generates a
    /// new one and persists it.
    ///
    /// `mode` selects how generation happens. [`AppendMessageMode::Streaming`]
    /// pushes [`Message::ChatResponseChunk`] frames on `connection` as the
    /// provider yields deltas, falling back to non-streaming completion when
    /// the provider has no streaming support (see
    /// [`Self::generate_assistant_response`]). [`AppendMessageMode::NonStreaming`]
    /// always calls the provider's non-streaming port directly: there is no
    /// connection available to push chunks over, so a streaming attempt
    /// would have nowhere to send its deltas.
    async fn handle_append_message(
        &self,
        request_id: id_base::Id,
        session_id: id_base::Id,
        content: String,
        mode: AppendMessageMode<'_>,
    ) -> Result<Frame, Error> {
        debug!(
            request_id = %request_id,
            session_id = %session_id,
            content_length = content.len(),
            "master received a chat message"
        );
        // Validate before committing anything durable: invalid input must
        // never produce a committed message event. Borrowed, since the
        // constructed request itself is discarded here.
        ChatRequest::try_new(
            RequestId::from_uuid(request_id),
            Vec::new(),
            content.as_str(),
        )
        .map_err(|error| master_err!(Model, "model request is invalid", error,))?;
        // Serialize chat retries within this endpoint. Durable storage
        // remains the cross-restart authority; this lock prevents live
        // duplicate callers from invoking the provider concurrently.
        let snapshot = self
            .service
            .session(SessionId::from_uuid(session_id))
            .await
            .map_err(|error| master_err!(Service, "master could not load the session", error,))?;
        let provider = {
            let profiles = self.model_profiles.read().map_err(|_lock_error| {
                master_err!(Lifecycle, "model profile registry lock is poisoned")
            })?;
            let profile = snapshot
                .model_profile()
                .unwrap_or(profiles.default_profile.as_str());
            profiles.provider(profile).cloned().ok_or_else(|| {
                master_err!(Unavailable, "selected model profile is not configured")
            })?
        };
        let outcome = self
            .service
            .append_message_command(
                SessionId::from_uuid(session_id),
                RequestId::from_uuid(request_id),
                Command::AppendMessage {
                    request_id,
                    session_id,
                    content: content.clone(),
                }
                .identity(),
                Timestamp::now_utc(),
                content.clone(),
            )
            .await
            .map_err(|error| master_err!(Service, "master could not append a message", error,))?;
        let semantic_request_id = RequestId::from_uuid(request_id);
        let durable = self
            .service
            .assistant_response(SessionId::from_uuid(session_id), semantic_request_id)
            .await
            .map_err(|error| {
                master_err!(
                    Service,
                    "master could not recover an assistant response",
                    error,
                )
            })?;
        let response_event = if let Some(event) = durable {
            debug!(
                request_id = %semantic_request_id,
                session_id = %session_id,
                "master replaying a durable assistant response"
            );
            event
        } else {
            let message_sequence = outcome.event().sequence();
            let history_start = message_sequence
                .saturating_sub(HISTORY_WINDOW_EVENTS as u64)
                .max(1);
            let history = if history_start < message_sequence {
                let page = self
                    .service
                    .event_page(
                        SessionId::from_uuid(session_id),
                        history_start,
                        (message_sequence - history_start) as usize,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load chat history", error,)
                    })?;
                page.events()
                    .iter()
                    .filter_map(|event| match event.payload() {
                        event_log::EventPayload::Message { content } => {
                            ChatTurn::try_new(ChatRole::User, content.clone()).ok()
                        }
                        event_log::EventPayload::AssistantResponse(response) => {
                            ChatTurn::try_new(ChatRole::Assistant, response.content()).ok()
                        }
                        _ => None,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let request = ChatRequest::try_new(semantic_request_id, history, content.clone())
                .map_err(|error| master_err!(Model, "model request is invalid", error,))?;
            let request = if self.execution.is_some() {
                request
                    .with_tools(vec![run_command_tool_definition()?])
                    .map_err(|error| master_err!(Model, "chat tools are invalid", error,))?
            } else {
                request
            };
            info!(
                request_id = %semantic_request_id,
                session_id = %session_id,
                timeout_ms = self.config.model_timeout().as_millis(),
                "master calling the model provider"
            );
            let call_started = std::time::Instant::now();
            let (content, usage) = match mode {
                AppendMessageMode::NonStreaming => {
                    let completion = self.complete_with_tools(
                        provider.as_ref(),
                        semantic_request_id,
                        session_id,
                        request,
                    );
                    tokio::pin!(completion);
                    match ::tokio::time::timeout(self.config.model_timeout(), &mut completion).await
                    {
                        Ok(result) => result?,
                        Err(error) => {
                            if self.cancel_active_tool()? {
                                let cleanup = ::tokio::time::timeout(
                                    TOOL_CANCELLATION_CLEANUP_TIMEOUT,
                                    &mut completion,
                                )
                                .await
                                .map_err(|cleanup_error| {
                                    master_err!(
                                        Lifecycle,
                                        "model tool cleanup timed out after cancellation",
                                        cleanup_error,
                                    )
                                })?;
                                if let Err(cleanup_error) = cleanup
                                    && cleanup_error.kind() == ErrorKind::Lifecycle
                                {
                                    return Err(cleanup_error);
                                }
                            }
                            warn!(
                                request_id = %semantic_request_id,
                                session_id = %session_id,
                                elapsed_ms = call_started.elapsed().as_millis(),
                                "model completion timed out"
                            );
                            return Err(master_err!(Model, "model completion timed out", error,));
                        }
                    }
                }
                AppendMessageMode::Streaming {
                    connection,
                    channel,
                } => {
                    let generation = self.generate_assistant_response(
                        provider.as_ref(),
                        semantic_request_id,
                        request_id,
                        session_id,
                        request,
                        StreamingTarget {
                            connection,
                            channel,
                        },
                    );
                    tokio::pin!(generation);
                    match ::tokio::time::timeout(self.config.model_timeout(), &mut generation).await
                    {
                        Ok(result) => result?,
                        Err(error) => {
                            if self.cancel_active_tool()? {
                                let cleanup = ::tokio::time::timeout(
                                    TOOL_CANCELLATION_CLEANUP_TIMEOUT,
                                    &mut generation,
                                )
                                .await
                                .map_err(|cleanup_error| {
                                    master_err!(
                                        Lifecycle,
                                        "model tool cleanup timed out after cancellation",
                                        cleanup_error,
                                    )
                                })?;
                                if let Err(cleanup_error) = cleanup
                                    && cleanup_error.kind() == ErrorKind::Lifecycle
                                {
                                    return Err(cleanup_error);
                                }
                            }
                            warn!(
                                request_id = %semantic_request_id,
                                session_id = %session_id,
                                elapsed_ms = call_started.elapsed().as_millis(),
                                "model completion timed out"
                            );
                            return Err(master_err!(Model, "model completion timed out", error,));
                        }
                    }
                }
            };
            info!(
                request_id = %semantic_request_id,
                session_id = %session_id,
                elapsed_ms = call_started.elapsed().as_millis(),
                prompt_tokens = ?usage.map(|usage| usage.prompt_tokens),
                completion_tokens = ?usage.map(|usage| usage.completion_tokens),
                total_tokens = ?usage.map(|usage| usage.total_tokens),
                "master received a model response"
            );
            // Validate the exact terminal response before persistence. Chunk
            // limits alone do not bound the final JSON envelope below Noise's
            // plaintext limit, and a durable response must always be replayable.
            encode_outbound_frame(
                &self.codec,
                &Frame::new(Message::ChatResponse(protocol::ChatResponse {
                    request_id,
                    session_id,
                    user_event: to_wire_event(outcome.event()),
                    content: content.clone(),
                })),
            )?;
            self.service
                .append_assistant_response(
                    SessionId::from_uuid(session_id),
                    semantic_request_id,
                    Timestamp::now_utc(),
                    content,
                )
                .await
                .map_err(|error| {
                    master_err!(
                        Service,
                        "master could not persist an assistant response",
                        error,
                    )
                })?
                .event()
                .clone()
        };
        let event_log::EventPayload::AssistantResponse(response) = response_event.payload() else {
            return Err(master_err!(
                Service,
                "assistant response lookup returned another event type",
            ));
        };
        Ok(Frame::new(Message::ChatResponse(protocol::ChatResponse {
            request_id,
            session_id,
            user_event: to_wire_event(outcome.event()),
            content: response.content().to_owned(),
        })))
    }

    /// Resolves one chat turn to a final assistant message, running any
    /// model-requested tool calls along the way.
    ///
    /// Each round calls the provider's non-streaming port. A
    /// [`agent::ChatOutcome::ToolCalls`] round runs every requested call
    /// (subject to the approval policy), attaches the results as one more
    /// [`agent::ToolActivity`] on the request, and calls the provider again.
    /// A [`agent::ChatOutcome::Message`] round ends the turn.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Model`] if the provider fails, if resolved tool
    /// activity cannot be attached to the request, or if the model has not
    /// produced a final message after [`MAX_TOOL_ROUNDS`] rounds. Reaching
    /// the round limit does not undo any tool call that already ran; those
    /// effects (if any) are real and are not part of Tau's durable state.
    async fn complete_with_tools(
        &self,
        provider: &dyn ModelProvider,
        semantic_request_id: RequestId,
        session_id: id_base::Id,
        mut request: ChatRequest,
    ) -> Result<(String, Option<agent::ChatUsage>), Error> {
        let tool_cancellation = Cancellation::default();
        let mut usage = None;
        for _round in 0..MAX_TOOL_ROUNDS {
            let outcome = provider.complete(request.clone()).await.map_err(|error| {
                warn!(
                    request_id = %semantic_request_id,
                    session_id = %session_id,
                    error = %error.message(),
                    "model provider failed"
                );
                master_err!(Model, "model provider failed", error,)
            })?;
            match outcome {
                agent::ChatOutcome::Message(response) => {
                    usage = response.usage().or(usage);
                    return Ok((response.into_content(), usage));
                }
                agent::ChatOutcome::ToolCalls(calls) => {
                    // `ChatOutcome` is public, so a provider can construct
                    // this enum variant directly and bypass its fallible
                    // constructor. Revalidate before any side effect.
                    let agent::ChatOutcome::ToolCalls(calls) =
                        agent::ChatOutcome::try_tool_calls(calls).map_err(|error| {
                            master_err!(Model, "provider tool calls are invalid", error,)
                        })?
                    else {
                        return Err(master_err!(
                            Lifecycle,
                            "tool call validation returned another outcome"
                        ));
                    };
                    let mut results = Vec::with_capacity(calls.len());
                    for call in &calls {
                        results.push(
                            self.run_tool_call(session_id, call, tool_cancellation.clone())
                                .await?,
                        );
                    }
                    if tool_cancellation.is_cancelled() {
                        return Err(master_err!(Model, "model tool execution was cancelled"));
                    }
                    let activity = agent::ToolActivity::try_new(calls, results)
                        .map_err(|error| master_err!(Model, "tool activity is invalid", error,))?;
                    request = request.with_tool_activity(activity).map_err(|error| {
                        master_err!(Model, "tool activity exceeds request bounds", error,)
                    })?;
                }
            }
        }
        Err(master_err!(
            Model,
            "model did not produce a final response within the tool-call round limit"
        ))
    }

    /// Requests cancellation for an in-flight model tool. The caller must
    /// keep polling the enclosing generation future until it returns so the
    /// executor can terminate the process group, drain pipes, and clean the
    /// worktree.
    fn cancel_active_tool(&self) -> Result<bool, Error> {
        let Some(runtime) = self.execution.as_ref() else {
            return Ok(false);
        };
        runtime.cancel_active_execution()
    }

    /// Approves and runs one model-requested tool call.
    ///
    /// A denial or an unavailable/unknown tool is reported as a successful
    /// [`agent::ToolResult`] carrying a description, not as an [`Error`]: the
    /// model can see and react to why its call did not run. This method
    /// returns [`Err`] only if building that result itself fails.
    async fn run_tool_call(
        &self,
        session_id: id_base::Id,
        call: &agent::ToolCall,
        cancellation: Cancellation,
    ) -> Result<agent::ToolResult, Error> {
        if self.approval_policy.approve(call) == agent::Approval::Denied {
            return agent::ToolResult::try_new(call.id().clone(), "tool call was not approved")
                .map_err(|error| master_err!(Model, "tool denial result is invalid", error,));
        }
        let Some(tool) = self.tools.get(call.name()) else {
            return agent::ToolResult::try_new(
                call.id().clone(),
                format!("unknown tool: {}", call.name()),
            )
            .map_err(|error| master_err!(Model, "tool result is invalid", error,));
        };
        info!(
            session = %session_id,
            tool = %call.name(),
            "running a model-requested tool call"
        );
        let _active_cancellation = if call.name() == "run_command" {
            self.execution
                .as_ref()
                .map(|runtime| {
                    runtime
                        .install_execution_cancellation(format!("tool/{}", call.id()), cancellation)
                })
                .transpose()?
        } else {
            None
        };
        agent::Tool::invoke(tool.as_ref(), call)
            .await
            .map_err(|error| master_err!(Model, "tool invocation failed", error,))
    }

    /// Generates one assistant turn, preferring the provider's streaming
    /// port and falling back to non-streaming completion when the provider
    /// has no streaming support.
    ///
    /// Returns the full accumulated content and any cumulative token usage
    /// the provider reported, streamed or not. The caller wraps this in its
    /// own deadline; this method performs no retry of its own beyond what
    /// the provider does internally.
    async fn generate_assistant_response(
        &self,
        provider: &dyn ModelProvider,
        semantic_request_id: RequestId,
        request_id: id_base::Id,
        session_id: id_base::Id,
        request: ChatRequest,
        target: StreamingTarget<'_>,
    ) -> Result<(String, Option<agent::ChatUsage>), Error> {
        // A tool-enabled turn always resolves through the non-streaming
        // tool loop: token streaming has no representation for a model's
        // tool-call deltas, so a turn that may call a tool is never worth
        // starting a token stream for. The client still receives the final
        // answer as one `Message::ChatResponse` frame; it simply sees no
        // `Message::ChatResponseChunk` frames for that turn.
        if !request.tools().is_empty() {
            return self
                .complete_with_tools(provider, semantic_request_id, session_id, request)
                .await;
        }
        match provider.stream(request.clone()).await {
            Ok(stream) => {
                self.stream_assistant_response(
                    semantic_request_id,
                    request_id,
                    session_id,
                    stream,
                    target.connection,
                    target.channel,
                )
                .await
            }
            Err(error) if error.kind() == agent::ErrorKind::Unavailable => {
                self.complete_with_tools(provider, semantic_request_id, session_id, request)
                    .await
            }
            Err(error) => {
                warn!(
                    request_id = %semantic_request_id,
                    session_id = %session_id,
                    error = %error.message(),
                    "model provider failed to start a stream"
                );
                Err(master_err!(Model, "model provider failed", error,))
            }
        }
    }

    /// Drains a provider delta stream to completion, pushing one
    /// [`Message::ChatResponseChunk`] frame per non-empty delta as it
    /// arrives. Returns the accumulated content and any cumulative token
    /// usage the provider reported on its final delta.
    ///
    /// A failed chunk send does not abort generation: once a send fails,
    /// remaining deltas are still drained from the provider (so the eventual
    /// durable commit matches what the model actually produced) but are no
    /// longer sent to this connection. The caller's own frame-send for the
    /// terminal response naturally fails afterward on the dead connection,
    /// which the existing connection loop already handles. No task is
    /// detached: draining happens in this same async call.
    ///
    /// # Errors
    ///
    /// Returns a semantic [`Error`] if the provider stream itself yields a
    /// terminal error (translated to [`ErrorKind::Model`]). The caller must
    /// not persist a durable assistant response in that case.
    async fn stream_assistant_response(
        &self,
        semantic_request_id: RequestId,
        request_id: id_base::Id,
        session_id: id_base::Id,
        mut stream: agent::re_exports::BoxStream<'_, Result<agent::ChatDelta, agent::Error>>,
        connection: &mut ServerConnectionWriter,
        channel: &mut SecureChannel,
    ) -> Result<(String, Option<agent::ChatUsage>), Error> {
        let mut content = String::new();
        let mut usage = None;
        let mut sequence: u32 = 0;
        let mut client_send_failed = false;
        while let Some(item) = stream.next().await {
            let delta = item.map_err(|error| {
                warn!(
                    request_id = %semantic_request_id,
                    session_id = %session_id,
                    error = %error.message(),
                    "model provider stream failed"
                );
                master_err!(Model, "model provider failed", error,)
            })?;
            if delta.usage.is_some() {
                usage = delta.usage;
            }
            if delta.text.is_empty() {
                continue;
            }
            if delta.text.len() > protocol::MAX_CHAT_CHUNK_DELTA_BYTES {
                return Err(master_err!(
                    Resource,
                    "model response chunk exceeds the configured limit"
                ));
            }
            if delta.text.len() > protocol::MAX_CHAT_RESPONSE_CONTENT_BYTES - content.len() {
                return Err(master_err!(
                    Resource,
                    "model response exceeds the configured limit"
                ));
            }
            content.push_str(&delta.text);
            if !client_send_failed {
                let chunk = Message::ChatResponseChunk(protocol::ChatResponseChunk {
                    request_id,
                    session_id,
                    sequence,
                    delta: delta.text,
                });
                if self
                    .send_frame_to(connection, channel, chunk)
                    .await
                    .is_err()
                {
                    client_send_failed = true;
                }
                sequence = sequence.saturating_add(1);
            }
        }
        Ok((content, usage))
    }

    /// Encodes, encrypts, and sends one frame on an already-established
    /// connection, outside the main request/response cycle.
    async fn send_frame_to(
        &self,
        connection: &mut ServerConnectionWriter,
        channel: &mut SecureChannel,
        message: Message,
    ) -> Result<(), Error> {
        let frame = Frame::new(message);
        let plaintext = encode_outbound_frame(&self.codec, &frame)?;
        let bytes = channel.encrypt(&plaintext).map_err(|error| {
            master_err!(SecureChannel, "master failed to encrypt response", error,)
        })?;
        connection
            .send_until(bytes.into(), operation_deadline(self.config.io_timeout()))
            .await
            .map_err(|error| master_err!(Transport, "master failed to send a response", error,))
    }

    async fn handle_pair(
        &self,
        request_id: RequestId,
        code: String,
        peer: &PeerIdentity,
    ) -> Result<Frame, Error> {
        if self.security.is_trusted(peer)? {
            return Ok(self.security.pairing_response(request_id, peer));
        }
        let pairing = self
            .security
            .pairing
            .as_ref()
            .ok_or_else(|| master_err!(Pairing, "master pairing is not enabled"))?;
        if !pairing.reserve(&code)? {
            warn!(
                peer = %peer_fingerprint(peer),
                "pairing rejected: code is invalid or expired"
            );
            return Err(master_err!(Pairing, "pairing code is invalid or expired"));
        }
        let reservation = PairingReservation::new(pairing);
        match self.security.trust(peer).await {
            Ok(()) => {
                reservation.commit()?;
                info!(peer = %peer_fingerprint(peer), "peer paired successfully");
                Ok(self.security.pairing_response(request_id, peer))
            }
            Err(error) => {
                warn!(
                    peer = %peer_fingerprint(peer),
                    error = %error.message(),
                    "pairing failed to establish trust"
                );
                Err(error)
            }
        }
    }

    async fn handle_resume(&self, request: ResumeRequest) -> Result<Frame, Error> {
        let page = self
            .service
            .event_page(
                SessionId::from_uuid(request.session_id),
                request.cursor.next_sequence,
                RESUME_PAGE_EVENTS,
            )
            .await
            .map_err(|error| {
                master_err!(Service, "master could not load session event page", error,)
            })?;
        if request.cursor.last_hash != page.cursor_hash().map(|hash| *hash.as_bytes()) {
            return Err(master_err!(
                Protocol,
                "resume cursor does not match the master event page",
            ));
        }

        let mut events = Vec::with_capacity(page.events().len());
        for event in page.events() {
            let wire_event = to_wire_event(event);
            let mut candidate_events = events.clone();
            candidate_events.push(wire_event.clone());
            let candidate = resume_frame(
                request.session_id,
                request.cursor,
                candidate_events,
                page.has_more(),
            );
            match encode_outbound_frame(&self.codec, &candidate) {
                Ok(_) => events.push(wire_event),
                Err(error) if error.kind() == ErrorKind::Resource => {
                    let single_event = resume_frame(
                        request.session_id,
                        request.cursor,
                        vec![wire_event],
                        page.has_more(),
                    );
                    encode_outbound_frame(&self.codec, &single_event)?;
                    break;
                }
                Err(error) => {
                    return Err(master_err!(
                        Codec,
                        "master could not preflight a resume response",
                        error,
                    ));
                }
            }
        }

        let complete = events.len() == page.events().len() && !page.has_more();
        let response = resume_frame(request.session_id, request.cursor, events, complete);
        encode_outbound_frame(&self.codec, &response)?;
        Ok(response)
    }

    async fn handle_resume_queue(&self, request: ResumeQueueRequest) -> Result<Frame, Error> {
        let after = session::QueueChangeSequence::new(request.after);
        let page_items = usize::try_from(request.page_items)
            .map_err(|error| master_err!(Protocol, "resume queue page size is invalid", error,))?;
        let result = self
            .queue
            .resume(after, page_items)
            .await
            .map_err(|error| master_err!(Service, "master could not resume the queue", error,))?;
        let response = match result {
            session::QueueChangesResult::Page(page) => {
                let changes: Vec<_> = page.changes().iter().map(to_wire_queue_change).collect();
                let cursor = changes
                    .last()
                    .map_or(request.after, |change| change.sequence);
                protocol::QueueSyncResponse {
                    request_id: request.request_id,
                    changes,
                    cursor,
                    has_more: page.has_more(),
                    snapshot_required: false,
                }
            }
            session::QueueChangesResult::SnapshotRequired => protocol::QueueSyncResponse {
                request_id: request.request_id,
                changes: Vec::new(),
                cursor: 0,
                has_more: false,
                snapshot_required: true,
            },
        };
        Ok(Frame::new(Message::QueueSync(response)))
    }
}

fn resume_frame(
    session_id: id_base::Id,
    base_cursor: Cursor,
    events: Vec<protocol::WireEvent>,
    complete: bool,
) -> Frame {
    let last_hash = events
        .last()
        .map(|event| event.hash)
        .or(base_cursor.last_hash);
    let next_sequence = events
        .last()
        .and_then(|event| event.sequence.checked_add(1))
        .unwrap_or(base_cursor.next_sequence);
    Frame::new(Message::Sync(SyncResponse {
        session_id,
        events,
        cursor: Cursor {
            next_sequence,
            last_hash,
        },
        complete,
    }))
}

fn queue_revision_from_wire(value: u64) -> Result<session::QueueRevision, Error> {
    session::QueueRevision::new(value)
        .map_err(|error| master_err!(Protocol, "queue revision is invalid", error,))
}

fn queue_move_anchor_from_wire(anchor: protocol::WireQueueMoveAnchor) -> session::QueueMoveAnchor {
    match anchor {
        protocol::WireQueueMoveAnchor::Head => session::QueueMoveAnchor::Head,
        protocol::WireQueueMoveAnchor::Tail => session::QueueMoveAnchor::Tail,
        protocol::WireQueueMoveAnchor::Before { item_id } => {
            session::QueueMoveAnchor::Before(session::QueueItemId::from_uuid(item_id))
        }
        protocol::WireQueueMoveAnchor::After { item_id } => {
            session::QueueMoveAnchor::After(session::QueueItemId::from_uuid(item_id))
        }
    }
}

fn queue_payload_from_wire(
    payload: protocol::WireQueueItemPayload,
) -> Result<session::QueueItemPayload, Error> {
    match payload {
        protocol::WireQueueItemPayload::Message { content } => {
            session::QueueItemPayload::message(content)
                .map_err(|error| master_err!(Protocol, "queue message payload is invalid", error,))
        }
        protocol::WireQueueItemPayload::CreateCheckpoint { label } => {
            session::QueueItemPayload::create_checkpoint(label).map_err(|error| {
                master_err!(Protocol, "queue checkpoint payload is invalid", error,)
            })
        }
        protocol::WireQueueItemPayload::CompleteSession => {
            Ok(session::QueueItemPayload::complete_session())
        }
        protocol::WireQueueItemPayload::SelectModelProfile { profile } => {
            session::QueueItemPayload::select_model_profile(profile)
                .map_err(|error| master_err!(Protocol, "queue profile payload is invalid", error,))
        }
        protocol::WireQueueItemPayload::Execute {
            workspace,
            revision,
            program,
            arguments,
            directory,
            environment,
            timeout_ms,
            output_limit,
        } => session::QueueExecutePayload::try_new(
            workspace,
            revision,
            program,
            arguments,
            directory,
            environment,
            timeout_ms,
            output_limit,
        )
        .map(session::QueueItemPayload::Execute)
        .map_err(|error| master_err!(Protocol, "queue execute payload is invalid", error,)),
    }
}

fn to_wire_queue_item_kind(kind: session::QueueItemKind) -> protocol::WireQueueItemKind {
    match kind {
        session::QueueItemKind::Message => protocol::WireQueueItemKind::Message,
        session::QueueItemKind::Execute => protocol::WireQueueItemKind::Execute,
        session::QueueItemKind::CreateCheckpoint => protocol::WireQueueItemKind::CreateCheckpoint,
        session::QueueItemKind::CompleteSession => protocol::WireQueueItemKind::CompleteSession,
        session::QueueItemKind::SelectModelProfile => {
            protocol::WireQueueItemKind::SelectModelProfile
        }
    }
}

fn to_wire_queue_item_state(state: session::QueueItemState) -> protocol::WireQueueItemState {
    match state {
        session::QueueItemState::Queued => protocol::WireQueueItemState::Queued,
        session::QueueItemState::Running => protocol::WireQueueItemState::Running,
        session::QueueItemState::Succeeded => protocol::WireQueueItemState::Succeeded,
        session::QueueItemState::Failed => protocol::WireQueueItemState::Failed,
        session::QueueItemState::Cancelled => protocol::WireQueueItemState::Cancelled,
        session::QueueItemState::Unknown => protocol::WireQueueItemState::Unknown,
    }
}

fn to_wire_queue_item_summary(
    summary: &session::QueueItemSummary,
) -> protocol::WireQueueItemSummary {
    protocol::WireQueueItemSummary {
        item_id: summary.id().into_uuid(),
        session_id: summary.session_id().into(),
        request_id: summary.request_id().into(),
        kind: to_wire_queue_item_kind(summary.kind()),
        state: to_wire_queue_item_state(summary.state()),
        position: summary.position().value(),
        item_revision: summary.item_revision().value(),
        queue_revision: summary.queue_revision().value(),
        created_at: protocol::WireTimestamp::from_timestamp(summary.created_at()),
        updated_at: protocol::WireTimestamp::from_timestamp(summary.updated_at()),
        terminal_event_sequence: summary.terminal_event_sequence(),
    }
}

fn to_wire_queue_change(change: &session::QueueChange) -> protocol::WireQueueChange {
    protocol::WireQueueChange {
        sequence: change.sequence().value(),
        item: to_wire_queue_item_summary(change.item()),
    }
}

fn queue_changed_frame(request_id: Option<id_base::Id>, change: &session::QueueChange) -> Frame {
    Frame::new(Message::QueueChanged(protocol::QueueChangedResponse {
        request_id,
        sequence: change.sequence().value(),
        item: to_wire_queue_item_summary(change.item()),
    }))
}

fn queue_accepted_frame(request_id: id_base::Id, accepted: &session::QueueEnqueueResult) -> Frame {
    Frame::new(Message::QueueAccepted(protocol::QueueAcceptedResponse {
        request_id: Some(request_id),
        item: to_wire_queue_item_summary(accepted.item().summary()),
        replayed: accepted.replayed(),
    }))
}

fn is_expected_execution_cancellation(error: &Error) -> bool {
    error.kind() == ErrorKind::Model && error.message() == "model tool execution was cancelled"
}

fn encode_outbound_frame(codec: &JsonCodec, frame: &Frame) -> Result<Vec<u8>, Error> {
    let bytes = codec
        .encode_frame(frame)
        .map_err(|error| match error.kind() {
            codec_json::ErrorKind::FrameTooLarge | codec_json::ErrorKind::TextResourceTooLarge => {
                master_err!(
                    Resource,
                    "outbound protocol resource exceeds its limit",
                    error,
                )
            }
            _ => master_err!(Codec, "master could not encode an outbound frame", error,),
        })?;
    if bytes.len() > secure_channel::MAX_PLAINTEXT_SIZE {
        return Err(master_err!(
            Resource,
            "outbound protocol frame exceeds the secure-channel limit",
        ));
    }
    Ok(bytes)
}

fn execution_event_result(
    request_id: RequestId,
    identity: id_base::CommandIdentity,
    command_result: &CommandResult,
    stdout_artifact: Option<[u8; 32]>,
    stderr_artifact: Option<[u8; 32]>,
) -> Result<event_log::ExecutionResult, Error> {
    let outcome = match command_result.status() {
        CommandStatus::Exited { code } => event_log::ExecutionOutcome::Exited { code },
        CommandStatus::TimedOut => event_log::ExecutionOutcome::TimedOut,
        CommandStatus::Cancelled => event_log::ExecutionOutcome::Cancelled,
    };
    event_log::ExecutionResult::try_new(
        request_id,
        identity,
        outcome,
        stdout_artifact,
        stderr_artifact,
        command_result.stdout_truncated(),
        command_result.stderr_truncated(),
    )
    .map_err(|error| master_err!(Service, "execution result is invalid", error,))
}

async fn store_execution_output(
    store: &FileBlobStore,
    bytes: &[u8],
    limit: usize,
) -> Result<Option<[u8; 32]>, Error> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let blob = Blob::new(bytes.to_vec(), limit)
        .map_err(|error| master_err!(Resource, "execution output exceeds its bound", error,))?;
    store
        .put(blob)
        .await
        .map(|digest| Some(*digest.as_bytes()))
        .map_err(|error| master_err!(Service, "execution artifact storage failed", error,))
}

async fn cleanup_execution(runtime: &ExecutionRuntime, worktree: &Worktree) -> Result<(), Error> {
    runtime
        .worktrees
        .force_remove_execution(
            &runtime.repository,
            worktree,
            OperationControl::new(Duration::from_secs(30))
                .map_err(|error| master_err!(Lifecycle, "cleanup deadline is invalid", error,))?,
        )
        .await
        .map_err(|error| master_err!(Lifecycle, "execution worktree cleanup failed", error,))
}

/// Runs `body` against a just-created worktree, then always cleans the
/// worktree up before returning. A cleanup failure takes priority over
/// `body`'s own result, matching the pre-refactor call sites this replaces:
/// each ran its fallible step, called [`cleanup_execution`], propagated a
/// cleanup failure via `?`, and otherwise returned the step's own result.
async fn with_worktree<T>(
    runtime: &ExecutionRuntime,
    worktree: Worktree,
    body: impl AsyncFnOnce(&Worktree) -> Result<T, Error>,
) -> Result<T, Error> {
    let result = body(&worktree).await;
    cleanup_execution(runtime, &worktree).await?;
    result
}

fn execution_response_frame(
    request_id: id_base::Id,
    session_id: id_base::Id,
    event: &event_log::LogEvent,
    result: &event_log::ExecutionResult,
) -> Frame {
    let outcome = match result.outcome() {
        event_log::ExecutionOutcome::Exited { code } => protocol::ExecutionOutcome::Exited { code },
        event_log::ExecutionOutcome::TimedOut => protocol::ExecutionOutcome::TimedOut,
        event_log::ExecutionOutcome::Cancelled => protocol::ExecutionOutcome::Cancelled,
    };
    Frame::new(Message::ExecutionResponse(ExecutionResponse {
        request_id,
        session_id,
        event: to_wire_event(event),
        outcome,
        stdout_artifact: result.stdout_artifact(),
        stderr_artifact: result.stderr_artifact(),
        stdout_truncated: result.stdout_truncated(),
        stderr_truncated: result.stderr_truncated(),
    }))
}

/// Bounded deadline for one model-requested tool invocation, including
/// worktree creation, the command itself, and worktree cleanup.
const TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// Bounded stdout/stderr capture kept per tool invocation before truncation.
const TOOL_OUTPUT_LIMIT: usize = 64 * 1024;
/// Bounded total text (stdout, stderr, and status framing combined) fed back
/// to the model as one tool result.
const TOOL_RESULT_TEXT_LIMIT: usize = 32 * 1024;
/// Bounded number of model/tool round trips resolved for one chat turn.
/// Reaching this limit without a final message is a model-side failure to
/// converge, not a Tau resource leak: every round already ran under
/// [`TOOL_CALL_TIMEOUT`] and was cleaned up before the next one started.
const MAX_TOOL_ROUNDS: usize = 6;

/// Builds the provider-facing definition for Tau's one built-in tool.
///
/// `run_command` runs a shell command line in a fresh checkout of the
/// repository at `HEAD` using `/bin/sh -c`. The checkout is not shared
/// between calls or across turns: this MVP tool does not yet give the model
/// a persistent workspace, so file changes made by one call are not visible
/// to a later call.
fn run_command_tool_definition() -> Result<agent::ToolDefinition, Error> {
    agent::ToolDefinition::try_new(
        "run_command",
        "Runs a shell command line (via `/bin/sh -c`) in a fresh checkout of \
         the repository at HEAD. File changes do not persist between calls \
         or across turns.",
        r#"{"type":"object","properties":{"command":{"type":"string","description":"a shell command line to run"}},"required":["command"],"additionalProperties":false}"#,
    )
    .map_err(|error| master_err!(Model, "run_command tool definition is invalid", error,))
}

/// The `agent::Tool` implementation backing `run_command`, bound to the
/// local execution runtime configured for this master.
struct RunCommandTool {
    runtime: Arc<ExecutionRuntime>,
    definition: agent::ToolDefinition,
}

impl agent::Tool for RunCommandTool {
    fn definition(&self) -> &agent::ToolDefinition {
        &self.definition
    }

    fn invoke<'a>(
        &'a self,
        call: &'a agent::ToolCall,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ToolResult, agent::Error>> {
        Box::pin(async move {
            let text = match run_command_tool_call(&self.runtime, call).await {
                Ok(text) => text,
                Err(error) => format!("tool execution failed: {}", error.message()),
            };
            agent::ToolResult::try_new(call.id().clone(), truncate_tool_text(text))
        })
    }
}

#[derive(serde::Deserialize)]
struct RunCommandArguments {
    command: String,
}

/// Runs one `run_command` tool call end to end: parses its arguments,
/// creates a throwaway worktree at `HEAD`, runs the command through the
/// configured executor, and always cleans the worktree up before returning.
async fn run_command_tool_call(
    runtime: &ExecutionRuntime,
    call: &agent::ToolCall,
) -> Result<String, Error> {
    let arguments: RunCommandArguments = json_base::serde_json::from_str(call.arguments())
        .map_err(|error| master_err!(Protocol, "run_command arguments are invalid", error,))?;
    let branch = BranchName::new(format!("tau/tool/{}", call.id()))
        .map_err(|error| master_err!(Protocol, "tool worktree branch is invalid", error,))?;
    let worktree_request = WorktreeRequest::new(
        runtime.repository.clone(),
        runtime.worktree_root.join(format!("tool-{}", call.id())),
        branch,
        "HEAD",
    )
    .map_err(|error| master_err!(Protocol, "tool worktree request is invalid", error,))?;
    let control = OperationControl::new(TOOL_CALL_TIMEOUT)
        .map_err(|error| master_err!(Protocol, "tool call deadline is invalid", error,))?;
    let worktree = runtime
        .worktrees
        .create(worktree_request, control)
        .await
        .map_err(|error| master_err!(Service, "tool worktree creation failed", error,))?;
    let cancellation = runtime
        .execution_cancellation(&format!("tool/{}", call.id()))?
        .ok_or_else(|| master_err!(Lifecycle, "model tool has no active cancellation state"))?;
    let result = with_worktree(runtime, worktree, async |worktree| {
        let command = CommandRequest::new(
            "/bin/sh",
            vec![std::ffi::OsString::from("-c"), arguments.command.into()],
            TOOL_CALL_TIMEOUT,
            TOOL_OUTPUT_LIMIT,
        )
        .map_err(|error| master_err!(Protocol, "tool command is invalid", error,))?;
        runtime
            .executor
            .execute(worktree.path(), command, cancellation)
            .await
            .map_err(|error| master_err!(Service, "tool execution failed", error,))
    })
    .await?;
    Ok(format_tool_output(&result))
}

fn format_tool_output(result: &CommandResult) -> String {
    let status = match result.status() {
        CommandStatus::Exited { code: Some(code) } => format!("exit code {code}"),
        CommandStatus::Exited { code: None } => "exited with no reported code".to_owned(),
        CommandStatus::TimedOut => "timed out".to_owned(),
        CommandStatus::Cancelled => "cancelled".to_owned(),
    };
    format!(
        "status: {status}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(result.stdout()),
        String::from_utf8_lossy(result.stderr()),
    )
}

/// Truncates tool-result text to a bound safe for feeding back to the model.
fn truncate_tool_text(text: String) -> String {
    if text.len() <= TOOL_RESULT_TEXT_LIMIT {
        return text;
    }
    let mut truncated = text;
    while truncated.len() > TOOL_RESULT_TEXT_LIMIT {
        truncated.pop();
    }
    truncated.push_str("\n...output truncated...");
    truncated
}

#[cfg(test)]
fn validate_resume_cursor(events: &[event_log::LogEvent], cursor: Cursor) -> Result<(), Error> {
    if cursor.next_sequence == 0 {
        return Err(master_err!(
            Protocol,
            "resume cursor sequence must be positive",
        ));
    }

    let expected_next_sequence = events
        .last()
        .map_or(1, |event| event.sequence().saturating_add(1));
    if cursor.next_sequence > expected_next_sequence {
        return Err(master_err!(
            Protocol,
            "resume cursor is ahead of the master event log",
        ));
    }

    let expected_last_hash = if cursor.next_sequence == 1 {
        None
    } else {
        events
            .iter()
            .find(|event| event.sequence().checked_add(1) == Some(cursor.next_sequence))
            .map(|event| *event.hash().as_bytes())
    };
    if cursor.last_hash != expected_last_hash {
        return Err(master_err!(
            Protocol,
            "resume cursor does not match the master event log",
        ));
    }
    Ok(())
}

fn operation_deadline(timeout: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(timeout).unwrap_or(now)
}

/// Formats a short, log-safe fingerprint of a peer's public Noise static key.
///
/// The static key is already disclosed to the peer during the handshake, so
/// this is not secret; only a prefix is kept to keep log lines short.
fn peer_fingerprint(peer: &PeerIdentity) -> String {
    peer.as_bytes()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn request_id_for_frame(frame: &Frame) -> Option<id_base::Id> {
    match &frame.message {
        Message::Command(command) => Some(match command {
            Command::Pair { request_id, .. }
            | Command::CreateSession { request_id }
            | Command::ListSessions { request_id, .. }
            | Command::ListModelProfiles { request_id, .. }
            | Command::SelectModelProfile { request_id, .. }
            | Command::AddOpenRouterModelProfile { request_id, .. }
            | Command::AddModelProfile { request_id, .. }
            | Command::AppendMessage { request_id, .. }
            | Command::CreateCheckpoint { request_id, .. }
            | Command::CompleteSession { request_id, .. }
            | Command::Execute { request_id, .. }
            | Command::EnqueueMessage { request_id, .. }
            | Command::EnqueueExecute { request_id, .. }
            | Command::ListQueue { request_id, .. }
            | Command::GetQueueItem { request_id, .. }
            | Command::MoveQueueItem { request_id, .. }
            | Command::MoveQueueItemRelative { request_id, .. }
            | Command::ReplaceQueueItem { request_id, .. }
            | Command::CancelQueueItem { request_id, .. } => *request_id,
            Command::Resume(request) => request.request_id,
            Command::ResumeQueue(request) => request.request_id,
        }),
        Message::Resume(request) => Some(request.request_id),
        _ => None,
    }
}

enum IncomingFrame {
    Request(Box<Frame>),
    TextResourceLimit(WireError),
}

fn decode_incoming_frame(codec: &JsonCodec, plaintext: &[u8]) -> Result<IncomingFrame, Error> {
    match codec.decode_frame(plaintext) {
        Ok(frame) => Ok(IncomingFrame::Request(Box::new(frame))),
        Err(error) => {
            let error = master_err!(Codec, "master received invalid JSON", error,);
            if is_text_resource_limit(&error) {
                Ok(IncomingFrame::TextResourceLimit(wire_error(&error)))
            } else {
                Err(error)
            }
        }
    }
}

fn wire_error(error: &Error) -> WireError {
    match error.kind() {
        ErrorKind::Protocol => protocol_wire_error(error),
        ErrorKind::Pairing => WireError::new(WireErrorCode::PairingRequired, "pairing is required"),
        ErrorKind::Model => WireError::new(WireErrorCode::Internal, "model request failed"),
        ErrorKind::Resource => WireError::new(
            WireErrorCode::ResourceLimit,
            "outbound protocol resource exceeds its limit",
        ),
        ErrorKind::Service => service_wire_error(error),
        ErrorKind::Transport
        | ErrorKind::SecureChannel
        | ErrorKind::KeyStore
        | ErrorKind::Unavailable
        | ErrorKind::Startup
        | ErrorKind::Lifecycle => WireError::new(WireErrorCode::Internal, "internal server error"),
        ErrorKind::Entropy => WireError::new(WireErrorCode::Internal, "internal server error"),
        ErrorKind::Codec => codec_wire_error(error),
    }
}

fn is_text_resource_limit(error: &Error) -> bool {
    let Some(source) = StdError::source(error) else {
        return false;
    };
    let Some(codec_error) = source.downcast_ref::<codec_json::Error>() else {
        return false;
    };
    codec_error.kind() == codec_json::ErrorKind::TextResourceTooLarge
}

fn codec_wire_error(error: &Error) -> WireError {
    let Some(source) = StdError::source(error) else {
        return WireError::new(WireErrorCode::Internal, "internal server error");
    };
    let Some(codec_error) = source.downcast_ref::<codec_json::Error>() else {
        return WireError::new(WireErrorCode::Internal, "internal server error");
    };
    match codec_error.kind() {
        codec_json::ErrorKind::TextResourceTooLarge => WireError::new(
            WireErrorCode::ResourceLimit,
            "text resource exceeds protocol limit",
        ),
        codec_json::ErrorKind::InvalidMaxFrameSize { .. }
        | codec_json::ErrorKind::FrameTooLarge
        | codec_json::ErrorKind::InvalidJson
        | codec_json::ErrorKind::InvalidFrame
        | codec_json::ErrorKind::UnsupportedVersion => {
            WireError::new(WireErrorCode::Internal, "internal server error")
        }
    }
}

fn protocol_wire_error(error: &Error) -> WireError {
    let Some(source) = StdError::source(error) else {
        return WireError::new(WireErrorCode::InvalidRequest, "request is invalid");
    };
    let Some(protocol_error) = source.downcast_ref::<protocol::Error>() else {
        return WireError::new(WireErrorCode::InvalidRequest, "request is invalid");
    };
    WireError::from_protocol_error(protocol_error)
}

/// Finds the source [`session_sqlite::Error`] behind a
/// [`master_services::Error`], whether it came from a plain
/// `SqliteSessionRepository`-backed [`MasterService`] or was erased one layer
/// deeper through [`QueueRepositoryError`] on the queue path.
fn repository_sqlite_error(
    service_error: &master_services::Error,
) -> Option<&session_sqlite::Error> {
    let source = StdError::source(service_error)?;
    if let Some(sqlite_error) = source.downcast_ref::<session_sqlite::Error>() {
        return Some(sqlite_error);
    }
    source
        .downcast_ref::<QueueRepositoryError>()
        .and_then(|queue_error| queue_error.0.downcast_ref::<session_sqlite::Error>())
}

fn service_wire_error(error: &Error) -> WireError {
    let Some(source) = StdError::source(error) else {
        return WireError::new(WireErrorCode::Internal, "request could not be completed");
    };
    let Some(service_error) = source.downcast_ref::<master_services::Error>() else {
        return WireError::new(WireErrorCode::Internal, "request could not be completed");
    };
    match service_error.kind() {
        master_services::ErrorKind::InvalidRequest => {
            WireError::new(WireErrorCode::NotFound, "session was not found")
        }
        master_services::ErrorKind::Resource => {
            WireError::new(WireErrorCode::ResourceLimit, "queue capacity exceeded")
        }
        master_services::ErrorKind::Repository => {
            match repository_sqlite_error(service_error).map(session_sqlite::Error::kind) {
                Some(session_sqlite::ErrorKind::Conflict) => {
                    WireError::new(WireErrorCode::Conflict, "session is already initialized")
                }
                Some(session_sqlite::ErrorKind::NotFound) => {
                    WireError::new(WireErrorCode::NotFound, "the requested item was not found")
                }
                _ => WireError::new(WireErrorCode::Internal, "request could not be completed"),
            }
        }
        master_services::ErrorKind::Entropy => {
            WireError::new(WireErrorCode::Internal, "request could not be completed")
        }
    }
}

fn supervised_handler_result(
    result: Result<Result<(), Error>, ::tokio::task::JoinError>,
) -> Result<(), Error> {
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) if is_expected_peer_fault(&error) => Ok(()),
        Ok(Err(error)) => Err(error),
        Err(error) => Err(master_err!(
            Lifecycle,
            "master connection handler task failed",
            error,
        )),
    }
}

fn is_expected_peer_fault(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Transport | ErrorKind::Codec | ErrorKind::Protocol | ErrorKind::SecureChannel
    )
}

struct HandlerDrain {
    error: Option<Error>,
    timed_out: bool,
}

async fn drain_handlers(
    handlers: &mut ::tokio::task::JoinSet<Result<(), Error>>,
    shutdown_timeout: Duration,
) -> HandlerDrain {
    let mut first_error = None;
    let drain = async {
        while let Some(result) = handlers.join_next().await {
            if let Err(error) = supervised_handler_result(result)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
    };

    if ::tokio::time::timeout(shutdown_timeout, drain)
        .await
        .is_err()
    {
        // Keep local-execution handlers owned so their cancellation path can
        // drain process groups and remove worktrees. The owner transfers them
        // to its bounded process supervisor after this function returns.
        return HandlerDrain {
            error: first_error
                .or_else(|| Some(master_err!(Lifecycle, "master handler shutdown timed out"))),
            timed_out: true,
        };
    }

    HandlerDrain {
        error: first_error,
        timed_out: false,
    }
}

pub fn startup_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    master_err!(Startup, "failed to start or initialize the master", error)
}

fn validate_trusted_peers(peers: &[Vec<u8>]) -> Result<(), Error> {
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

const PAIRING_CODE_MAX_LIFETIME: Duration = Duration::from_secs(15 * 60);
const PAIRING_CODE_MAX_FAILED_ATTEMPTS: u8 = 5;
const PAIRING_CODE_LOCKOUT: Duration = Duration::from_secs(60);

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

struct PairingCodeState {
    code: String,
    expires_at: Instant,
    consumed: bool,
    reserved: bool,
    failed_attempts: u8,
    locked_until: Option<Instant>,
}

struct PairingReservation {
    pairing: PairingCode,
    committed: bool,
}

impl PairingReservation {
    fn new(pairing: &PairingCode) -> Self {
        Self {
            pairing: pairing.clone(),
            committed: false,
        }
    }

    fn commit(mut self) -> Result<(), Error> {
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

    fn reserve(&self, candidate: &str) -> Result<bool, Error> {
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

    fn commit(&self) -> Result<(), Error> {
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

    fn release(&self) -> Result<(), Error> {
        let mut state = self
            .state
            .lock()
            .map_err(|_poison| master_err!(Pairing, "pairing state lock is poisoned"))?;
        state.reserved = false;
        Ok(())
    }
}

fn is_valid_pairing_code(code: &str) -> bool {
    code.len() == protocol::PAIRING_CODE_LENGTH
        && code
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f' | b'A'..=b'F'))
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        difference |= usize::from(left.get(index).copied().unwrap_or_default())
            ^ usize::from(right.get(index).copied().unwrap_or_default());
    }
    difference == 0
}

struct BlockingTaskOwner {
    tasks: Mutex<Vec<::tokio::task::JoinHandle<()>>>,
}

struct OwnedBlockingTasks<'a> {
    owner: &'a BlockingTaskOwner,
    tasks: Option<Vec<::tokio::task::JoinHandle<()>>>,
}

impl Drop for OwnedBlockingTasks<'_> {
    fn drop(&mut self) {
        let Some(tasks) = self.tasks.take() else {
            return;
        };
        if tasks.is_empty() {
            return;
        }
        match self.owner.tasks.lock() {
            Ok(mut owned) => owned.extend(tasks),
            Err(poisoned) => poisoned.into_inner().extend(tasks),
        }
    }
}

impl BlockingTaskOwner {
    fn new() -> Self {
        Self {
            tasks: Mutex::new(Vec::new()),
        }
    }

    fn track(&self, task: ::tokio::task::JoinHandle<()>) -> Result<(), Error> {
        match self.tasks.lock() {
            Ok(mut tasks) => {
                tasks.push(task);
                Ok(())
            }
            Err(poisoned) => {
                poisoned.into_inner().push(task);
                Err(master_err!(Lifecycle, "blocking task registry is poisoned"))
            }
        }
    }

    fn has_tasks(&self) -> bool {
        match self.tasks.lock() {
            Ok(tasks) => !tasks.is_empty(),
            Err(poisoned) => !poisoned.into_inner().is_empty(),
        }
    }

    fn take_task(
        &self,
        task_id: ::tokio::task::Id,
    ) -> Result<::tokio::task::JoinHandle<()>, Error> {
        let mut tasks = self
            .tasks
            .lock()
            .map_err(|_poisoned| master_err!(Lifecycle, "blocking task registry is poisoned"))?;
        let index = tasks
            .iter()
            .position(|task| task.id() == task_id)
            .ok_or_else(|| master_err!(Lifecycle, "owned blocking task is missing"))?;
        Ok(tasks.swap_remove(index))
    }

    #[cfg(test)]
    fn task_count(&self) -> usize {
        match self.tasks.lock() {
            Ok(tasks) => tasks.len(),
            Err(poisoned) => poisoned.into_inner().len(),
        }
    }

    fn take(&self) -> (OwnedBlockingTasks<'_>, bool) {
        match self.tasks.lock() {
            Ok(mut tasks) => (
                OwnedBlockingTasks {
                    owner: self,
                    tasks: Some(std::mem::take(&mut *tasks)),
                },
                false,
            ),
            Err(poisoned) => {
                let mut tasks = poisoned.into_inner();
                (
                    OwnedBlockingTasks {
                        owner: self,
                        tasks: Some(std::mem::take(&mut *tasks)),
                    },
                    true,
                )
            }
        }
    }

    async fn drain(&self, timeout: Duration) -> Option<Error> {
        self.drain_until(timeout).await
    }

    async fn drain_until(&self, timeout: Duration) -> Option<Error> {
        let (mut tasks, registry_poisoned) = self.take();
        let mut first_error =
            registry_poisoned.then(|| master_err!(Lifecycle, "blocking task registry is poisoned"));
        let deadline = Instant::now()
            .checked_add(timeout)
            .unwrap_or_else(Instant::now);

        while let Some(owned) = tasks.tasks.as_mut()
            && !owned.is_empty()
        {
            let task = match owned.last_mut() {
                Some(task) => task,
                None => break,
            };
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                for task in owned.iter_mut() {
                    task.abort();
                }
                first_error.get_or_insert_with(|| {
                    master_err!(Lifecycle, "master blocking task drain timed out")
                });
                return first_error;
            };
            let result = ::tokio::time::timeout(remaining, task).await.ok();

            let Some(result) = result else {
                for task in owned.iter_mut() {
                    task.abort();
                }
                first_error.get_or_insert_with(|| {
                    master_err!(Lifecycle, "master blocking task drain timed out")
                });
                return first_error;
            };
            let _completed_task = owned.pop();
            if let Err(error) = result
                && !error.is_cancelled()
                && first_error.is_none()
            {
                first_error = Some(master_err!(Lifecycle, "master blocking task failed", error,));
            }
        }
        tasks.tasks = None;
        first_error
    }
}

struct SecurityState {
    server_config: ServerConfig,
    key_store: Option<Arc<dyn KeyStore>>,
    alias: Option<String>,
    trusted_peers: Mutex<Vec<Vec<u8>>>,
    pairing: Option<PairingCode>,
    enforce_trust: bool,
    task_owner: MasterTaskOwner,
}

impl SecurityState {
    #[cfg(test)]
    fn development() -> Result<Self, Error> {
        Ok(Self {
            server_config: ServerConfig::development().map_err(|error| {
                master_err!(
                    SecureChannel,
                    "failed to create development identity",
                    error,
                )
            })?,
            key_store: None,
            alias: None,
            trusted_peers: Mutex::new(Vec::new()),
            pairing: None,
            enforce_trust: false,
            task_owner: MasterTaskOwner::new(),
        })
    }

    #[cfg(test)]
    fn with_identity(identity: NoiseKeyPair) -> Self {
        Self {
            server_config: ServerConfig::new(identity)
                .expect("master identity must be a valid Noise keypair"),
            key_store: None,
            alias: None,
            trusted_peers: Mutex::new(Vec::new()),
            pairing: None,
            enforce_trust: false,
            task_owner: MasterTaskOwner::new(),
        }
    }

    fn persistent(
        identity: NoiseKeyPair,
        key_store: Arc<dyn KeyStore>,
        alias: String,
        trusted_peers: Vec<Vec<u8>>,
        pairing: Option<PairingCode>,
        task_owner: MasterTaskOwner,
    ) -> Self {
        Self {
            server_config: ServerConfig::new(identity)
                .expect("master identity must be a valid Noise keypair"),
            key_store: Some(key_store),
            alias: Some(alias),
            trusted_peers: Mutex::new(trusted_peers),
            pairing,
            enforce_trust: true,
            task_owner,
        }
    }

    fn is_trusted(&self, peer: &PeerIdentity) -> Result<bool, Error> {
        if !self.enforce_trust {
            return Ok(true);
        }
        Ok(self
            .trusted_peers
            .lock()
            .map_err(|_poison| master_err!(Pairing, "trusted peer lock is poisoned"))?
            .iter()
            .any(|key| key == peer.as_bytes()))
    }

    fn require_trusted(&self, peer: &PeerIdentity) -> Result<(), Error> {
        if self.is_trusted(peer)? {
            Ok(())
        } else {
            Err(master_err!(
                Pairing,
                "device is not paired with this master"
            ))
        }
    }

    async fn trust(&self, peer: &PeerIdentity) -> Result<(), Error> {
        if peer.as_bytes().len() != protocol::NOISE_STATIC_KEY_LENGTH {
            return Err(master_err!(Pairing, "peer identity has an invalid key"));
        }
        if let (Some(key_store), Some(alias)) = (&self.key_store, &self.alias) {
            let key_store = Arc::clone(key_store);
            let alias = alias.clone();
            let static_key = peer.as_bytes().to_vec();
            let (result_sender, result_receiver) = ::tokio::sync::oneshot::channel();
            let task = ::tokio::task::spawn_blocking(move || {
                let result = key_store.trust_peer(&alias, &static_key);
                let _send_result = result_sender.send(result);
            });
            self.task_owner.blocking_tasks().track(task)?;
            result_receiver
                .await
                .map_err(|error| master_err!(Lifecycle, "master trust task failed", error,))?
                .map_err(|error| key_store_error("failed to persist paired device", error))?;
        }
        let mut trusted_peers = self
            .trusted_peers
            .lock()
            .map_err(|_poison| master_err!(Pairing, "trusted peer lock is poisoned"))?;
        if !trusted_peers.iter().any(|key| key == peer.as_bytes()) {
            trusted_peers.push(peer.as_bytes().to_vec());
        }
        Ok(())
    }

    async fn drain_blocking_tasks(&self, timeout: Duration) -> Option<Error> {
        self.task_owner.blocking_tasks.drain(timeout).await
    }

    fn pairing_response(&self, request_id: RequestId, peer: &PeerIdentity) -> Frame {
        Frame::new(Message::Pairing(PairingResponse {
            request_id: request_id.into_uuid(),
            device_static_key: peer.as_bytes().to_vec(),
            master_static_key: self.server_config.static_key().public_key().to_vec(),
        }))
    }
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
fn error_frame_for_test(frame: &Frame, error: &Error) -> Frame {
    Frame::new(Message::Error {
        request_id: request_id_for_frame(frame),
        error: wire_error(error),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::tokio::task::{JoinError, JoinHandle};
    use agent::ChatResponse as AgentChatResponse;
    use client_core::Client;
    use domain::ProjectId;
    use id_base::{EventId, RequestId, SessionId};
    use replica_sqlite::SqliteReplicaStore;
    use secure_channel::{ClientConfig, ClientHandshake, ServerConfig, ServerHandshake};
    use session::{
        AppendResult, CreateResult, EventInput, IdempotencyKey, Session, SessionEventPage,
        SessionRepository,
    };
    use std::{
        future::Future,
        pin::Pin,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        task::{Context, Poll},
    };
    use transport_client::{ClientTransport, ErrorKind as TransportErrorKind};

    const FIXTURE_TIMEOUT: Duration = Duration::from_secs(5);

    #[::tokio::test]
    async fn queue_notifications_evict_full_subscribers_without_waiting() {
        let registry = QueueSubscriberRegistry::default();
        let mut receiver = registry.subscribe();
        let message = Message::QueueSync(protocol::QueueSyncResponse {
            request_id: id_base::Id::new_v4().expect("test request id should be generated"),
            changes: Vec::new(),
            cursor: 1,
            has_more: false,
            snapshot_required: false,
        });

        for _ in 0..QUEUE_SUBSCRIBER_CAPACITY {
            registry.broadcast(message.clone()).await;
        }
        let started = std::time::Instant::now();
        registry.broadcast(message).await;

        assert!(started.elapsed() < Duration::from_millis(100));
        assert!(receiver.recv().await.is_some());
        assert!(registry.subscribers.lock().unwrap().is_empty());
    }
    static MODEL_CONFIG_FIXTURE_ID: AtomicUsize = AtomicUsize::new(0);
    static CURRENT_DIRECTORY_LOCK: Mutex<()> = Mutex::new(());
    static MODEL_PROFILE_MUTATION_TEST_LOCK: Mutex<()> = Mutex::new(());

    struct ModelConfigFixture {
        path: PathBuf,
    }

    impl ModelConfigFixture {
        fn new() -> Self {
            let identifier = MODEL_CONFIG_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "tau-master-model-config-{}-{identifier}",
                std::process::id()
            ));
            std::fs::create_dir(&path)
                .expect("model configuration fixture directory should create");
            Self { path }
        }

        fn file(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    impl Drop for ModelConfigFixture {
        fn drop(&mut self) {
            let _remove_result = std::fs::remove_dir_all(&self.path);
        }
    }

    struct CurrentDirectoryGuard {
        original: PathBuf,
    }

    impl CurrentDirectoryGuard {
        fn enter(path: &Path) -> Self {
            let original = std::env::current_dir().expect("current directory should be available");
            std::env::set_current_dir(path)
                .expect("fixture current directory should be selectable");
            Self { original }
        }
    }

    impl Drop for CurrentDirectoryGuard {
        fn drop(&mut self) {
            let _restore_result = std::env::set_current_dir(&self.original);
        }
    }

    #[test]
    fn configured_openrouter_uses_the_canonical_endpoint() {
        let config = openai_config(
            ConfiguredProviderKind::OpenRouter,
            "test-key".to_owned(),
            "openai/gpt-4o-mini".to_owned(),
            None,
        )
        .expect("OpenRouter test configuration should be valid");
        assert_eq!(config.base_url(), "https://openrouter.ai/api");
    }

    #[test]
    fn model_profile_aliases_reject_untrusted_wire_input() {
        validate_profile_alias("openrouter-main").expect("safe profile alias should be accepted");
        assert!(validate_profile_alias("OpenRouter").is_err());
        assert!(validate_profile_alias("../../secret").is_err());
        assert!(validate_profile_alias("").is_err());
    }

    #[test]
    fn model_profile_configuration_rejects_unknown_fields() {
        let configuration = r#"
default_profile = "openai-main"

[profiles.openai-main]
provider = "openai-compatible"
model = "gpt-5"
api_key_env = "TEST_API_KEY"
base-url = "https://provider.example"
"#;
        toml::from_str::<ModelConfigFile>(configuration)
            .expect_err("unknown model profile configuration fields should be rejected");
    }

    #[test]
    fn openrouter_profiles_load_from_a_separate_credentials_file() {
        let fixture = ModelConfigFixture::new();
        let config = fixture.file("models.toml");
        let credentials = fixture.file("credentials.toml");
        std::fs::write(&config, "default_profile = \"\"\n[profiles]\n")
            .expect("configuration fixture should write");
        let registry = add_openrouter_model_profile(
            config.clone(),
            credentials.clone(),
            "router".to_owned(),
            "openai/gpt-4.1".to_owned(),
            "sk-or-v1-test-secret".to_owned(),
        )
        .expect("OpenRouter profile should persist and initialize");
        assert!(registry.contains("router"));
        let config_text =
            std::fs::read_to_string(&config).expect("configuration should be readable");
        assert!(config_text.contains("credential = \"router\""));
        assert!(!config_text.contains("sk-or-v1-test-secret"));
        let credential_text =
            std::fs::read_to_string(&credentials).expect("credentials should be readable");
        assert!(credential_text.contains("sk-or-v1-test-secret"));
        let reloaded = model_profile_registry_from_file(config, Some(credentials))
            .expect("credentials-backed profile should reload");
        assert!(reloaded.contains("router"));
    }

    #[test]
    fn interrupted_model_profile_transaction_recovers_both_files() {
        let _test_lock = MODEL_PROFILE_MUTATION_TEST_LOCK
            .lock()
            .expect("model profile mutation test lock should be available");
        let fixture = ModelConfigFixture::new();
        let config = fixture.file("models.toml");
        let credentials = fixture.file("credentials.toml");
        std::fs::write(&config, "default_profile = \"\"\n[profiles]\n")
            .expect("configuration fixture should write");
        FAIL_MODEL_PROFILE_CONFIG_APPLY.store(true, Ordering::SeqCst);
        let result = add_openrouter_model_profile(
            config.clone(),
            credentials.clone(),
            "router".to_owned(),
            "openai/gpt-4.1".to_owned(),
            "sk-or-v1-test-secret".to_owned(),
        );
        let Err(error) = result else {
            panic!("injected second target failure should interrupt the transaction");
        };
        assert!(!error.message().contains("sk-or-v1-test-secret"));
        assert!(model_profile_journal_path(&config).exists());

        let recovered = model_profile_registry_from_file(config.clone(), Some(credentials))
            .expect("startup recovery should replay the intended transaction");
        assert!(recovered.contains("router"));
        assert!(!model_profile_journal_path(&config).exists());
    }

    #[::tokio::test]
    async fn completed_profile_selection_clears_matching_stale_intent() {
        let fixture = ModelConfigFixture::new();
        let config = fixture.file("models.toml");
        let session_id = id_base::Id::new_v4().unwrap();
        let request_id = id_base::Id::new_v4().unwrap();
        let identity = id_base::CommandIdentity::from_bytes([11; 32]);
        begin_model_profile_selection_intent(&config, session_id, request_id, identity, "router")
            .unwrap();

        let owner = MasterTaskOwner::new();
        assert!(
            clear_completed_profile_selection_intent(
                &owner,
                &config,
                session_id,
                request_id,
                identity,
                "router",
                SessionStatus::Completed,
            )
            .await
            .unwrap()
        );
        assert!(!model_profile_selection_intent_path(&config).exists());

        begin_model_profile_selection_intent(
            &config,
            session_id,
            id_base::Id::new_v4().unwrap(),
            id_base::CommandIdentity::from_bytes([12; 32]),
            "later",
        )
        .expect("a terminal stale intent must not block a later add");
    }

    #[test]
    fn concurrent_adds_preserve_both_profiles() {
        let _test_lock = MODEL_PROFILE_MUTATION_TEST_LOCK
            .lock()
            .expect("model profile mutation test lock should be available");
        let fixture = ModelConfigFixture::new();
        let config = fixture.file("models.toml");
        let credentials = fixture.file("credentials.toml");
        std::fs::write(&config, "default_profile = \"\"\n[profiles]\n")
            .expect("configuration fixture should write");
        std::thread::scope(|scope| {
            for alias in ["router-a", "router-b"] {
                let config = config.clone();
                let credentials = credentials.clone();
                scope.spawn(move || {
                    add_openrouter_model_profile(
                        config,
                        credentials,
                        alias.to_owned(),
                        "openai/gpt-4.1".to_owned(),
                        "sk-or-v1-test-secret".to_owned(),
                    )
                    .expect("concurrent profile add should succeed");
                });
            }
        });
        let registry = model_profile_registry_from_file(config, Some(credentials))
            .expect("concurrently updated configuration should load");
        assert!(registry.contains("router-a"));
        assert!(registry.contains("router-b"));
    }

    #[test]
    fn profile_selection_intent_retries_without_readding_configuration() {
        let fixture = ModelConfigFixture::new();
        let config = fixture.file("models.toml");
        let credentials = fixture.file("credentials.toml");
        std::fs::write(&config, "default_profile = \"\"\n[profiles]\n")
            .expect("configuration fixture should write");
        let session_id = id_base::Id::new_v4().expect("fixture session id should exist");
        let request_id = id_base::Id::new_v4().expect("fixture request id should exist");
        let identity = id_base::CommandIdentity::from_bytes([7; 32]);
        let first = prepare_openrouter_model_profile_selection(
            ProfileSelectionRequest {
                config_path: config.clone(),
                credentials_path: credentials.clone(),
                session_id,
                request_id,
                command_identity: identity,
                alias: "router".to_owned(),
            },
            "openai/gpt-4.1".to_owned(),
            "sk-or-v1-test-secret".to_owned(),
        )
        .expect("initial profile configuration should succeed");
        assert!(first.contains("router"));
        assert!(model_profile_selection_intent_path(&config).exists());

        let retry = prepare_openrouter_model_profile_selection(
            ProfileSelectionRequest {
                config_path: config.clone(),
                credentials_path: credentials.clone(),
                session_id,
                request_id,
                command_identity: identity,
                alias: "router".to_owned(),
            },
            "openai/gpt-4.1".to_owned(),
            "sk-or-v1-test-secret".to_owned(),
        )
        .expect("matching retry should reuse the committed profile");
        assert!(retry.contains("router"));
        let conflict = begin_model_profile_selection_intent(
            &config,
            session_id,
            id_base::Id::new_v4().expect("fixture request id should exist"),
            identity,
            "router",
        )
        .expect_err("another request must not claim the pending selection");
        assert_eq!(conflict.kind(), ErrorKind::Resource);

        clear_model_profile_selection_intent(&config, session_id, request_id, identity, "router")
            .expect("durable selection should finalize its intent");
        assert!(!model_profile_selection_intent_path(&config).exists());
    }

    #[test]
    fn atomic_write_ignores_stale_pid_named_temporary_files() {
        let fixture = ModelConfigFixture::new();
        let path = fixture.file("models.toml");
        let stale = fixture
            .path
            .join(format!(".models.toml.{}.tmp", std::process::id()));
        std::fs::write(&stale, "stale").expect("stale fixture temporary should write");
        atomic_write(&path, b"configured", false)
            .expect("unique temporary names must not collide with stale PID names");
        assert_eq!(std::fs::read(&path).unwrap(), b"configured");
        assert!(stale.exists());
    }

    #[test]
    fn atomic_write_temporary_guard_removes_only_its_owned_file() {
        let fixture = ModelConfigFixture::new();
        let temporary = fixture.file("owned.tmp");
        std::fs::write(&temporary, "temporary").expect("temporary fixture should write");
        {
            let _cleanup = AtomicWriteTemporary::new(temporary.clone());
        }
        assert!(!temporary.exists());
    }

    #[test]
    fn advisory_profile_lock_is_reusable_without_unlinking_its_path() {
        let fixture = ModelConfigFixture::new();
        let config = fixture.file("models.toml");
        with_model_profile_lock(&config, || Ok(())).expect("first lock should acquire");
        assert!(model_profile_lock_path(&config).exists());
        with_model_profile_lock(&config, || Ok(()))
            .expect("released advisory lock should reacquire");
    }

    #[test]
    fn advisory_profile_lock_is_released_after_a_crashed_subprocess() {
        let fixture = ModelConfigFixture::new();
        let config = fixture.file("models.toml");
        let status = std::process::Command::new(
            std::env::current_exe().expect("test binary path should be available"),
        )
        .args(["--exact", "tests::profile_lock_crash_helper", "--ignored"])
        .env("TAU_TEST_MODEL_PROFILE_LOCK", config.as_os_str())
        .status()
        .expect("crash helper should start");
        assert!(!status.success(), "helper must terminate abruptly");
        with_model_profile_lock(&config, || Ok(()))
            .expect("operating system must release an exited process lock");
    }

    #[test]
    #[ignore = "invoked by advisory_profile_lock_is_released_after_a_crashed_subprocess"]
    fn profile_lock_crash_helper() {
        let config = std::env::var_os("TAU_TEST_MODEL_PROFILE_LOCK")
            .map(PathBuf::from)
            .expect("parent must provide the model profile lock path");
        let _result: Result<(), Error> = with_model_profile_lock(&config, || std::process::abort());
    }

    #[cfg(unix)]
    #[test]
    fn credentials_file_requires_exact_private_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = ModelConfigFixture::new();
        let credentials = fixture.file("credentials.toml");
        std::fs::write(&credentials, "[credentials]\n").expect("credentials fixture should write");
        std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o640))
            .expect("fixture permissions should update");
        let error = read_model_credentials(&credentials)
            .expect_err("group-readable credentials should be rejected");
        assert_eq!(error.kind(), ErrorKind::Startup);
        atomic_write(&credentials, b"[credentials]\n", true)
            .expect("private credential replacement should succeed");
        read_model_credentials(&credentials).expect("0600 credentials should load");
    }

    #[test]
    fn unknown_or_invalid_credentials_fail_without_exposing_the_secret() {
        let fixture = ModelConfigFixture::new();
        let config = fixture.file("models.toml");
        let credentials = fixture.file("credentials.toml");
        std::fs::write(&config, "default_profile = \"router\"\n[profiles.router]\nprovider = \"openrouter\"\nmodel = \"openai/gpt-4.1\"\ncredential = \"missing\"\n")
            .expect("configuration fixture should write");
        atomic_write(
            &credentials,
            b"[credentials.other]\napi_key = \"sk-or-v1-test-secret\"\n",
            true,
        )
        .expect("credentials fixture should write");
        let Err(error) =
            model_profile_registry_from_file(config.clone(), Some(credentials.clone()))
        else {
            panic!("unknown credential should fail");
        };
        assert!(!error.message().contains("sk-or-v1-test-secret"));
        atomic_write(
            &credentials,
            b"credentials = [\"sk-or-v1-test-secret\"]\n",
            true,
        )
        .expect("invalid credentials fixture should write");
        let Err(error) = model_profile_registry_from_file(config, Some(credentials)) else {
            panic!("invalid credential file should fail");
        };
        assert!(!error.message().contains("sk-or-v1-test-secret"));
    }

    #[test]
    fn atomic_write_uses_current_directory_for_a_bare_filename() {
        let _current_directory = CURRENT_DIRECTORY_LOCK
            .lock()
            .expect("current directory lock should be available");
        let fixture = ModelConfigFixture::new();
        let _directory = CurrentDirectoryGuard::enter(&fixture.path);
        atomic_write(Path::new("models.toml"), b"configured", false)
            .expect("bare filename should atomically write in the current directory");
        assert_eq!(
            std::fs::read_to_string("models.toml").expect("bare filename should be readable"),
            "configured"
        );
    }

    #[test]
    fn implicit_profile_is_the_legacy_default() {
        let provider = model_provider(
            OpenAiConfig::try_new("test-key", "gpt-4o-mini", Duration::from_secs(30))
                .expect("test configuration should be valid"),
        )
        .expect("test provider should initialize");
        let registry = ModelProfileRegistry::implicit(provider);
        assert_eq!(registry.default_profile, "default");
        assert!(registry.provider("default").is_some());
        assert_eq!(
            registry
                .wire_profiles(Some("default"))
                .first()
                .expect("implicit registry should contain its default profile")
                .alias,
            "default"
        );
    }

    fn credential_settings(
        backend: Option<&str>,
        filesystem_path: Option<&str>,
    ) -> CredentialStoreSettings {
        CredentialStoreSettings {
            backend: backend.map(str::to_owned),
            filesystem_path: filesystem_path.map(PathBuf::from),
        }
    }

    type RecordedHistory = Vec<(ChatRole, String)>;
    type RecordedCall = (RequestId, String, RecordedHistory);

    #[derive(Clone)]
    struct RecordingProvider {
        calls: Arc<Mutex<Vec<RecordedCall>>>,
        result: ProviderResult,
    }

    struct NonCloneRepository;

    #[derive(Clone)]
    struct FailNextAssistantRepository {
        inner: session_sqlite::SqliteSessionRepository,
        fail_next: Arc<AtomicBool>,
        fail_next_execution: Arc<AtomicBool>,
    }

    #[derive(Debug)]
    struct NonCloneRepositoryError;

    impl std::fmt::Display for NonCloneRepositoryError {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("non-clone repository fixture failed")
        }
    }

    impl std::error::Error for NonCloneRepositoryError {}

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_defaults_to_private_filesystem_credentials() {
        assert_eq!(
            resolve_credential_store(credential_settings(None, None)).unwrap(),
            ResolvedCredentialStore::Filesystem(PathBuf::from(DEFAULT_FILE_KEY_STORE_PATH))
        );
    }

    #[test]
    fn legacy_key_store_path_explicitly_selects_filesystem_credentials() {
        assert_eq!(
            resolve_credential_store(credential_settings(None, Some("private/credentials")))
                .unwrap(),
            ResolvedCredentialStore::Filesystem(PathBuf::from("private/credentials"))
        );
    }

    #[test]
    fn filesystem_backend_uses_its_default_or_configured_path() {
        assert_eq!(
            resolve_credential_store(credential_settings(Some("filesystem"), None)).unwrap(),
            ResolvedCredentialStore::Filesystem(PathBuf::from(DEFAULT_FILE_KEY_STORE_PATH))
        );
        assert_eq!(
            resolve_credential_store(credential_settings(
                Some("filesystem"),
                Some("private/credentials"),
            ))
            .unwrap(),
            ResolvedCredentialStore::Filesystem(PathBuf::from("private/credentials"))
        );
    }

    #[test]
    fn native_backend_rejects_a_filesystem_path() {
        let error = resolve_credential_store(credential_settings(
            Some("native"),
            Some("private/credentials"),
        ))
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Startup);
    }

    #[test]
    fn credential_backend_rejects_invalid_or_empty_settings() {
        let backend_error =
            resolve_credential_store(credential_settings(Some("automatic"), None)).unwrap_err();
        assert_eq!(backend_error.kind(), ErrorKind::Startup);

        let path_error =
            resolve_credential_store(credential_settings(Some("filesystem"), Some("")))
                .unwrap_err();
        assert_eq!(path_error.kind(), ErrorKind::Startup);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn explicit_native_credentials_are_unavailable_without_fallback_on_linux() {
        let resolved = resolve_credential_store(credential_settings(Some("native"), None)).unwrap();
        assert_eq!(resolved, ResolvedCredentialStore::Native);

        let error = OsKeyStore::new().unwrap_err();
        assert_eq!(error.kind(), key_store::ErrorKind::Unavailable);
        let master_error = key_store_error("native credential store is unavailable", error);
        assert_eq!(master_error.kind(), ErrorKind::Unavailable);
    }

    type TestRepositoryFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

    impl SessionRepository for NonCloneRepository {
        type Error = NonCloneRepositoryError;

        fn create<'a>(&'a self, _: Session) -> TestRepositoryFuture<'a, Result<(), Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn load_created<'a>(
            &'a self,
            _: IdempotencyKey,
        ) -> TestRepositoryFuture<'a, Result<Option<CreateResult>, Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn create_idempotent<'a>(
            &'a self,
            _: Session,
            _: IdempotencyKey,
        ) -> TestRepositoryFuture<'a, Result<CreateResult, Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn load<'a>(
            &'a self,
            _: SessionId,
        ) -> TestRepositoryFuture<'a, Result<Option<Session>, Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn load_page<'a>(
            &'a self,
            _: SessionId,
            _: u64,
            _: usize,
        ) -> TestRepositoryFuture<'a, Result<Option<SessionEventPage>, Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn list_sessions<'a>(
            &'a self,
            _: Option<SessionId>,
            _: usize,
        ) -> TestRepositoryFuture<'a, Result<session::SessionListPage, Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn append<'a>(
            &'a self,
            _: SessionId,
            _: EventInput,
        ) -> TestRepositoryFuture<'a, Result<Session, Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn append_idempotent<'a>(
            &'a self,
            _: SessionId,
            _: IdempotencyKey,
            _: EventInput,
        ) -> TestRepositoryFuture<'a, Result<AppendResult, Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn reserve_execution_attempt<'a>(
            &'a self,
            _: SessionId,
            _: IdempotencyKey,
        ) -> TestRepositoryFuture<'a, Result<session::ExecutionAttemptReservation, Self::Error>>
        {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn load_command_identity<'a>(
            &'a self,
            _: SessionId,
            _: RequestId,
        ) -> TestRepositoryFuture<'a, Result<Option<id_base::CommandIdentity>, Self::Error>>
        {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn load_assistant_response<'a>(
            &'a self,
            _: SessionId,
            _: RequestId,
        ) -> TestRepositoryFuture<'a, Result<Option<event_log::LogEvent>, Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }

        fn append_assistant_response<'a>(
            &'a self,
            _: SessionId,
            _: RequestId,
            _: EventInput,
        ) -> TestRepositoryFuture<'a, Result<AppendResult, Self::Error>> {
            Box::pin(async { Err(NonCloneRepositoryError) })
        }
    }

    impl SessionRepository for FailNextAssistantRepository {
        type Error = session_sqlite::Error;

        fn create<'a>(
            &'a self,
            session: Session,
        ) -> TestRepositoryFuture<'a, Result<(), Self::Error>> {
            Box::pin(self.inner.create_session(session))
        }

        fn load_created<'a>(
            &'a self,
            key: IdempotencyKey,
        ) -> TestRepositoryFuture<'a, Result<Option<CreateResult>, Self::Error>> {
            Box::pin(self.inner.load_created_session(key))
        }

        fn create_idempotent<'a>(
            &'a self,
            session: Session,
            key: IdempotencyKey,
        ) -> TestRepositoryFuture<'a, Result<CreateResult, Self::Error>> {
            Box::pin(self.inner.create_session_idempotent(session, key))
        }

        fn load<'a>(
            &'a self,
            session_id: SessionId,
        ) -> TestRepositoryFuture<'a, Result<Option<Session>, Self::Error>> {
            Box::pin(self.inner.load_session(session_id))
        }

        fn load_page<'a>(
            &'a self,
            session_id: SessionId,
            next_sequence: u64,
            page_events: usize,
        ) -> TestRepositoryFuture<'a, Result<Option<SessionEventPage>, Self::Error>> {
            Box::pin(
                self.inner
                    .load_event_page(session_id, next_sequence, page_events),
            )
        }

        fn list_sessions<'a>(
            &'a self,
            after: Option<SessionId>,
            page_sessions: usize,
        ) -> TestRepositoryFuture<'a, Result<session::SessionListPage, Self::Error>> {
            Box::pin(self.inner.list_session_summaries(after, page_sessions))
        }

        fn append<'a>(
            &'a self,
            session_id: SessionId,
            input: EventInput,
        ) -> TestRepositoryFuture<'a, Result<Session, Self::Error>> {
            Box::pin(self.inner.append_event(session_id, input))
        }

        fn append_idempotent<'a>(
            &'a self,
            session_id: SessionId,
            key: IdempotencyKey,
            input: EventInput,
        ) -> TestRepositoryFuture<'a, Result<AppendResult, Self::Error>> {
            if matches!(input.payload(), event_log::EventPayload::ExecutionResult(_))
                && self.fail_next_execution.swap(false, Ordering::SeqCst)
            {
                return Box::pin(async {
                    Err(session_sqlite::Error::new(
                        session_sqlite::ErrorKind::Database,
                        "injected execution persistence failure",
                    ))
                });
            }
            Box::pin(self.inner.append_idempotent_event(session_id, key, input))
        }

        fn reserve_execution_attempt<'a>(
            &'a self,
            session_id: SessionId,
            key: IdempotencyKey,
        ) -> TestRepositoryFuture<'a, Result<session::ExecutionAttemptReservation, Self::Error>>
        {
            Box::pin(self.inner.reserve_execution_attempt(session_id, key))
        }

        fn load_command_identity<'a>(
            &'a self,
            session_id: SessionId,
            request_id: RequestId,
        ) -> TestRepositoryFuture<'a, Result<Option<id_base::CommandIdentity>, Self::Error>>
        {
            Box::pin(
                self.inner
                    .load_command_identity_record(session_id, request_id),
            )
        }

        fn load_assistant_response<'a>(
            &'a self,
            session_id: SessionId,
            request_id: RequestId,
        ) -> TestRepositoryFuture<'a, Result<Option<event_log::LogEvent>, Self::Error>> {
            Box::pin(
                self.inner
                    .load_assistant_response_event(session_id, request_id),
            )
        }

        fn append_assistant_response<'a>(
            &'a self,
            session_id: SessionId,
            request_id: RequestId,
            input: EventInput,
        ) -> TestRepositoryFuture<'a, Result<AppendResult, Self::Error>> {
            if self.fail_next.swap(false, Ordering::SeqCst) {
                return Box::pin(async {
                    Err(session_sqlite::Error::new(
                        session_sqlite::ErrorKind::Database,
                        "injected assistant persistence failure",
                    ))
                });
            }
            Box::pin(
                self.inner
                    .append_assistant_response_event(session_id, request_id, input),
            )
        }
    }

    #[derive(Clone)]
    enum ProviderResult {
        Success(String),
        Failure {
            kind: agent::ErrorKind,
            message: String,
        },
    }

    impl ModelProvider for RecordingProvider {
        fn complete<'a>(
            &'a self,
            request: ChatRequest,
        ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
            self.calls
                .lock()
                .expect("recording provider lock is not poisoned")
                .push((
                    request.request_id(),
                    request.content().to_owned(),
                    request
                        .history()
                        .iter()
                        .map(|turn| (turn.role(), turn.content().to_owned()))
                        .collect(),
                ));
            let result = self.result.clone();
            Box::pin(async move {
                match result {
                    ProviderResult::Success(content) => {
                        AgentChatResponse::try_new(content).map(agent::ChatOutcome::Message)
                    }
                    ProviderResult::Failure { kind, message } => {
                        Err(agent::Error::new(kind, message))
                    }
                }
            })
        }
    }

    /// Deterministic provider fixture for queue-worker ordering tests. The
    /// first completion waits until the test opens the gate; subsequent calls
    /// share the same gate so no provider work can finish ahead of that
    /// explicit release.
    #[derive(Clone)]
    struct GatedRecordingProvider {
        calls: Arc<Mutex<Vec<RecordedCall>>>,
        started: Arc<::tokio::sync::Notify>,
        released: Arc<AtomicBool>,
        release: Arc<::tokio::sync::Notify>,
    }

    impl ModelProvider for GatedRecordingProvider {
        fn complete<'a>(
            &'a self,
            request: ChatRequest,
        ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
            self.calls
                .lock()
                .expect("gated recording provider lock is not poisoned")
                .push((
                    request.request_id(),
                    request.content().to_owned(),
                    request
                        .history()
                        .iter()
                        .map(|turn| (turn.role(), turn.content().to_owned()))
                        .collect(),
                ));
            self.started.notify_one();
            let released = Arc::clone(&self.released);
            let release = Arc::clone(&self.release);
            let content = request.content().to_owned();
            Box::pin(async move {
                while !released.load(Ordering::SeqCst) {
                    release.notified().await;
                }
                AgentChatResponse::try_new(format!("completed {content}"))
                    .map(agent::ChatOutcome::Message)
            })
        }
    }

    struct DuplicateToolCallProvider;

    impl ModelProvider for DuplicateToolCallProvider {
        fn complete<'a>(
            &'a self,
            _: ChatRequest,
        ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
            Box::pin(async move {
                let call = agent::ToolCall::try_new("duplicate", "count", "{}")?;
                // Deliberately bypass `try_tool_calls`, as a third-party
                // provider can construct this public enum variant directly.
                Ok(agent::ChatOutcome::ToolCalls(vec![call.clone(), call]))
            })
        }
    }

    struct CountingTool {
        definition: agent::ToolDefinition,
        invocations: Arc<AtomicUsize>,
    }

    impl agent::Tool for CountingTool {
        fn definition(&self) -> &agent::ToolDefinition {
            &self.definition
        }

        fn invoke<'a>(
            &'a self,
            call: &'a agent::ToolCall,
        ) -> agent::re_exports::BoxFuture<'a, Result<agent::ToolResult, agent::Error>> {
            self.invocations.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { agent::ToolResult::try_new(call.id().clone(), "ran") })
        }
    }

    /// A fake streaming provider: yields a fixed sequence of deltas, then
    /// either ends cleanly or hangs forever (to drive a deadline timeout).
    /// Never falls back to `complete`, so a test using it fails loudly if
    /// the master ever calls the non-streaming port instead.
    #[derive(Clone)]
    struct StreamingProvider {
        deltas: Vec<String>,
        /// Emitted as a trailing empty-text delta, if set, mirroring a
        /// provider's usage-only final SSE chunk.
        final_usage: Option<agent::ChatUsage>,
        hang_at_end: bool,
        stream_calls: Arc<Mutex<u32>>,
    }

    impl ModelProvider for StreamingProvider {
        fn complete<'a>(
            &'a self,
            _request: ChatRequest,
        ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
            Box::pin(async move {
                Err(agent::Error::new(
                    agent::ErrorKind::Internal,
                    "streaming fixture does not support non-streaming completion",
                ))
            })
        }

        fn stream<'a>(
            &'a self,
            _request: ChatRequest,
        ) -> agent::re_exports::BoxFuture<
            'a,
            Result<
                agent::re_exports::BoxStream<'a, Result<agent::ChatDelta, agent::Error>>,
                agent::Error,
            >,
        > {
            *self
                .stream_calls
                .lock()
                .expect("streaming provider lock is not poisoned") += 1;
            let mut deltas: Vec<agent::ChatDelta> = self
                .deltas
                .iter()
                .cloned()
                .map(|text| agent::ChatDelta { text, usage: None })
                .collect();
            if let Some(usage) = self.final_usage {
                deltas.push(agent::ChatDelta {
                    text: String::new(),
                    usage: Some(usage),
                });
            }
            let hang_at_end = self.hang_at_end;
            Box::pin(async move {
                let stream = futures_util::stream::unfold(
                    (0_usize, deltas, hang_at_end),
                    |(index, deltas, hang_at_end)| async move {
                        if let Some(delta) = deltas.get(index).cloned() {
                            Some((Ok(delta), (index + 1, deltas, hang_at_end)))
                        } else if hang_at_end {
                            std::future::pending::<()>().await;
                            None
                        } else {
                            None
                        }
                    },
                );
                Ok(Box::pin(stream)
                    as agent::re_exports::BoxStream<
                        '_,
                        Result<agent::ChatDelta, agent::Error>,
                    >)
            })
        }
    }

    #[::tokio::test]
    async fn duplicate_direct_provider_tool_ids_do_not_invoke_tools() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let invocations = Arc::new(AtomicUsize::new(0));
        let mut endpoint =
            MasterEndpoint::new(service, Arc::new(DuplicateToolCallProvider)).unwrap();
        endpoint.tools.insert(
            "count".to_owned(),
            Arc::new(CountingTool {
                definition: agent::ToolDefinition::try_new("count", "counts", "{}").unwrap(),
                invocations: Arc::clone(&invocations),
            }),
        );
        let request = ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap();
        let error = endpoint
            .complete_with_tools(
                &DuplicateToolCallProvider,
                RequestId::new().unwrap(),
                id_base::Id::new_v4().unwrap(),
                request,
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Model);
        assert_eq!(invocations.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn endpoint_accepts_non_clone_repositories_and_redacts_debug() {
        fn assert_serving_api<R>()
        where
            R: SessionRepository + Send + Sync + 'static,
        {
            let _serve = MasterEndpoint::<R>::serve;
            let _serve_once = MasterEndpoint::<R>::serve_once;
        }

        assert_serving_api::<NonCloneRepository>();
        let endpoint = MasterEndpoint::new(
            MasterService::new(NonCloneRepository),
            Arc::new(RecordingProvider {
                calls: Arc::new(Mutex::new(Vec::new())),
                result: ProviderResult::Success("unused".to_owned()),
            }),
        )
        .unwrap();
        let debug = format!("{endpoint:?}");
        assert!(debug.contains("MasterEndpoint"));
        assert!(debug.contains("config"));
        assert!(debug.contains("redacted"));
        assert!(!debug.contains("pairing"));
        assert!(!debug.contains("key"));
        let _cloned = endpoint.clone();
    }

    struct PendingProvider {
        state: Arc<PendingState>,
    }

    struct PendingState {
        started: ::tokio::sync::Notify,
        dropped: AtomicBool,
    }

    struct PendingCompletion {
        state: Arc<PendingState>,
    }

    impl Future for PendingCompletion {
        type Output = Result<agent::ChatOutcome, agent::Error>;

        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
            Poll::Pending
        }
    }

    impl Drop for PendingCompletion {
        fn drop(&mut self) {
            self.state.dropped.store(true, Ordering::SeqCst);
        }
    }

    impl ModelProvider for PendingProvider {
        fn complete<'a>(
            &'a self,
            _: ChatRequest,
        ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
            self.state.started.notify_one();
            Box::pin(PendingCompletion {
                state: Arc::clone(&self.state),
            })
        }
    }

    fn test_peer_identity() -> PeerIdentity {
        let mut client_handshake =
            ClientHandshake::new(ClientConfig::development().unwrap()).unwrap();
        let mut server_handshake =
            ServerHandshake::new(ServerConfig::development().unwrap()).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());
        client_handshake.finish().unwrap().peer_identity().clone()
    }

    fn fixture_deadline() -> Instant {
        Instant::now() + FIXTURE_TIMEOUT
    }

    async fn connect_test_client_until(
        address: std::net::SocketAddr,
        deadline: Instant,
    ) -> (ClientTransport, secure_channel::SecureChannel, JsonCodec) {
        let mut transport = ClientTransport::connect_until(&format!("ws://{address}"), deadline)
            .await
            .unwrap();
        let mut handshake = ClientHandshake::new(ClientConfig::development().unwrap()).unwrap();
        transport
            .send_until(handshake.start().unwrap().into(), deadline)
            .await
            .unwrap();
        let handshake_response = transport.recv_until(deadline).await.unwrap().unwrap();
        let final_handshake = handshake.receive(&handshake_response).unwrap().unwrap();
        transport
            .send_until(final_handshake.into(), deadline)
            .await
            .unwrap();
        (transport, handshake.finish().unwrap(), JsonCodec::default())
    }

    async fn roundtrip_until(
        transport: &mut ClientTransport,
        channel: &mut secure_channel::SecureChannel,
        codec: &JsonCodec,
        frame: &Frame,
        deadline: Instant,
    ) -> Frame {
        transport
            .send_until(
                channel
                    .encrypt(&codec.encode(frame).unwrap())
                    .unwrap()
                    .into(),
                deadline,
            )
            .await
            .unwrap();
        codec
            .decode_frame(
                &channel
                    .decrypt(transport.recv_until(deadline).await.unwrap().unwrap())
                    .unwrap(),
            )
            .unwrap()
    }

    /// Like [`roundtrip_until`], but for a trusted, subscribed connection
    /// that may also receive unsolicited [`Message::QueueChanged`] pushes
    /// (`request_id: None`) interleaved with correlated replies. Discards
    /// those pushes and returns the first frame that actually answers this
    /// request, mirroring how a real client discriminates pushes from
    /// replies instead of assuming one reply per request on the wire.
    async fn roundtrip_skipping_notifications(
        transport: &mut ClientTransport,
        channel: &mut secure_channel::SecureChannel,
        codec: &JsonCodec,
        frame: &Frame,
        deadline: Instant,
    ) -> Frame {
        transport
            .send_until(
                channel
                    .encrypt(&codec.encode(frame).unwrap())
                    .unwrap()
                    .into(),
                deadline,
            )
            .await
            .unwrap();
        loop {
            let received = codec
                .decode_frame(
                    &channel
                        .decrypt(transport.recv_until(deadline).await.unwrap().unwrap())
                        .unwrap(),
                )
                .unwrap();
            let is_unsolicited_push = matches!(
                &received.message,
                Message::QueueChanged(change) if change.request_id.is_none()
            );
            if !is_unsolicited_push {
                return received;
            }
        }
    }

    async fn send_frame_until(
        transport: &mut ClientTransport,
        channel: &mut secure_channel::SecureChannel,
        codec: &JsonCodec,
        frame: &Frame,
        deadline: Instant,
    ) {
        transport
            .send_until(
                channel
                    .encrypt(&codec.encode(frame).unwrap())
                    .unwrap()
                    .into(),
                deadline,
            )
            .await
            .unwrap();
    }

    async fn recv_frame_until(
        transport: &mut ClientTransport,
        channel: &mut secure_channel::SecureChannel,
        codec: &JsonCodec,
        deadline: Instant,
    ) -> Frame {
        codec
            .decode_frame(
                &channel
                    .decrypt(transport.recv_until(deadline).await.unwrap().unwrap())
                    .unwrap(),
            )
            .unwrap()
    }

    async fn join_fixture<T>(mut task: JoinHandle<T>, deadline: Instant) -> Result<T, JoinError> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match ::tokio::time::timeout(remaining, &mut task).await {
            Ok(result) => result,
            Err(_) => {
                task.abort();
                task.await
            }
        }
    }

    fn append_frame(request_id: RequestId, session_id: SessionId, content: &str) -> Frame {
        Frame::new(Message::Command(Command::AppendMessage {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            content: content.to_owned(),
        }))
    }

    #[test]
    fn rejects_resume_cursors_that_do_not_match_the_log() {
        let session_id = SessionId::new().unwrap();
        let mut log = event_log::EventLog::new(session_id);
        log.append(
            EventId::new().unwrap(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            event_log::EventPayload::SessionStarted,
        )
        .unwrap();
        let events = log.events();

        let error = validate_resume_cursor(
            events,
            Cursor {
                next_sequence: 2,
                last_hash: None,
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Protocol);
    }

    #[test]
    fn pairing_code_is_single_use_and_requires_commit() {
        let code = "a1".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
        assert!(
            !pairing
                .reserve(&"0".repeat(protocol::PAIRING_CODE_LENGTH))
                .unwrap()
        );
        assert!(pairing.reserve(&code).unwrap());
        assert!(!pairing.reserve(&code).unwrap());
        pairing.release().unwrap();
        assert!(pairing.reserve(&code).unwrap());
        pairing.commit().unwrap();
        assert!(!pairing.reserve(&code).unwrap());
    }

    #[test]
    fn pairing_code_rejects_weak_or_long_lived_configuration() {
        PairingCode::new("123456", Duration::from_secs(60)).unwrap_err();
        PairingCode::new(
            "a1".repeat(protocol::PAIRING_CODE_LENGTH / 2),
            PAIRING_CODE_MAX_LIFETIME + Duration::from_secs(1),
        )
        .unwrap_err();
    }

    #[test]
    fn pairing_code_locks_after_failed_attempts_and_expires() {
        let code = "b2".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
        let wrong = "c3".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        for _ in 0..PAIRING_CODE_MAX_FAILED_ATTEMPTS {
            assert!(!pairing.reserve(&wrong).unwrap());
        }
        assert!(!pairing.reserve(&code).unwrap());

        let expiring = PairingCode::new(code.clone(), Duration::from_millis(1)).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(!expiring.reserve(&code).unwrap());
    }

    #[test]
    fn pairing_code_debug_redacts_the_secret() {
        let code = "d4".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        let debug = format!(
            "{:?}",
            PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap()
        );
        assert!(debug.contains("PairingCode"));
        assert!(debug.contains("redacted"));
        assert!(!debug.contains(&code));
    }

    #[::tokio::test]
    async fn persistent_security_rejects_unknown_peers_until_pairing_commits() {
        let server_config = ServerConfig::development().unwrap();
        let client_config = ClientConfig::development().unwrap();
        let mut client_handshake = ClientHandshake::new(client_config).unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());
        let peer = client_handshake.finish().unwrap().peer_identity().clone();

        let root = std::env::temp_dir().join(format!(
            "tau-master-security-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let key_store: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(&root));
        let identity = ServerConfig::development().unwrap().static_key().clone();
        let security = SecurityState::persistent(
            identity,
            key_store,
            "master".to_owned(),
            vec![],
            None,
            MasterTaskOwner::new(),
        );

        assert_eq!(
            security.require_trusted(&peer).unwrap_err().kind(),
            ErrorKind::Pairing
        );
        security.trust(&peer).await.unwrap();
        security.require_trusted(&peer).unwrap();
        drop(std::fs::remove_dir_all(root));
    }

    #[test]
    fn pairing_code_is_single_use() {
        let code = "12".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
        assert!(
            !pairing
                .reserve(&"34".repeat(protocol::PAIRING_CODE_LENGTH / 2))
                .unwrap()
        );
        assert!(pairing.reserve(&code).unwrap());
        assert!(!pairing.reserve(&code).unwrap());
        pairing.commit().unwrap();
        assert!(!pairing.reserve(&code).unwrap());
    }

    #[test]
    fn pairing_reservation_releases_on_cancellation_drop() {
        let code = "56".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
        assert!(pairing.reserve(&code).unwrap());
        {
            let _reservation = PairingReservation::new(&pairing);
        }
        assert!(pairing.reserve(&code).unwrap());
    }

    #[::tokio::test]
    async fn resume_returns_bounded_pages_and_truthful_completion() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        for index in 0..(RESUME_PAGE_EVENTS + 2) {
            service
                .append_message(
                    session_id,
                    Timestamp::now_utc(),
                    format!("resume event {index}"),
                )
                .await
                .unwrap();
        }
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let mut cursor = Cursor::beginning();
        let mut sequences = Vec::new();
        for _ in 0..3 {
            let response = endpoint
                .handle_resume(ResumeRequest {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    session_id: session_id.into_uuid(),
                    cursor,
                })
                .await
                .unwrap();
            let Message::Sync(sync) = response.message else {
                panic!("expected bounded sync response");
            };
            assert!(sync.events.len() <= RESUME_PAGE_EVENTS);
            sequences.extend(sync.events.iter().map(|event| event.sequence));
            cursor = sync.cursor;
            if sync.complete {
                assert_eq!(sequences.len(), RESUME_PAGE_EVENTS + 3);
                break;
            }
        }

        assert_eq!(sequences.len(), RESUME_PAGE_EVENTS + 3);
        assert!(sequences.windows(2).all(|pair| {
            pair.first()
                .zip(pair.get(1))
                .is_some_and(|(previous, current)| *current == *previous + 1)
        }));
        assert_eq!(sequences.first(), Some(&1));
        assert_eq!(sequences.last(), Some(&(RESUME_PAGE_EVENTS as u64 + 3)));
        assert_eq!(cursor.next_sequence, RESUME_PAGE_EVENTS as u64 + 4);
    }

    #[::tokio::test]
    async fn resume_rejects_an_event_that_cannot_fit_a_frame() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        service
            .append_message(
                session_id,
                Timestamp::now_utc(),
                "x".repeat(codec_json::DEFAULT_MAX_FRAME_SIZE - 512),
            )
            .await
            .unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let error = endpoint
            .handle_resume(ResumeRequest {
                request_id: RequestId::new().unwrap().into_uuid(),
                session_id: session_id.into_uuid(),
                cursor: Cursor::beginning(),
            })
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Resource);
        assert_eq!(wire_error(&error).code, WireErrorCode::ResourceLimit);
    }

    #[::tokio::test]
    async fn resume_rejects_an_event_that_exceeds_the_text_resource_limit() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        service
            .append_message(
                session_id,
                Timestamp::now_utc(),
                "x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1),
            )
            .await
            .unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let error = endpoint
            .handle_resume(ResumeRequest {
                request_id: RequestId::new().unwrap().into_uuid(),
                session_id: session_id.into_uuid(),
                cursor: Cursor::beginning(),
            })
            .await
            .unwrap_err();

        assert_eq!(error.kind(), ErrorKind::Resource);
        assert_eq!(wire_error(&error).code, WireErrorCode::ResourceLimit);
        assert_eq!(
            wire_error(&error).message,
            "outbound protocol resource exceeds its limit"
        );
    }

    #[::tokio::test]
    async fn persistent_key_store_load_runs_off_executor_workers() {
        #[derive(Clone)]
        struct DelayedKeyStore {
            identity: NoiseKeyPair,
            delay: Duration,
            completed: Arc<AtomicBool>,
        }

        impl KeyStore for DelayedKeyStore {
            fn load_identity(&self, _: &str) -> Result<Option<NoiseKeyPair>, key_store::Error> {
                std::thread::sleep(self.delay);
                Ok(Some(self.identity.clone()))
            }

            fn save_identity(&self, _: &str, _: &NoiseKeyPair) -> Result<(), key_store::Error> {
                Ok(())
            }

            fn load_device_credential(
                &self,
                _: &str,
            ) -> Result<Option<key_store::DeviceCredential>, key_store::Error> {
                Ok(None)
            }

            fn save_device_credential(
                &self,
                _: &str,
                _: &key_store::DeviceCredential,
            ) -> Result<(), key_store::Error> {
                Ok(())
            }

            fn load_trusted_peers(&self, _: &str) -> Result<Vec<Vec<u8>>, key_store::Error> {
                std::thread::sleep(self.delay);
                self.completed.store(true, Ordering::SeqCst);
                Ok(Vec::new())
            }

            fn trust_peer(&self, _: &str, _: &[u8]) -> Result<(), key_store::Error> {
                Ok(())
            }
        }

        let service = open_master("sqlite::memory:").await.unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let identity = ServerConfig::development().unwrap().static_key().clone();
        let store = Arc::new(DelayedKeyStore {
            identity,
            delay: Duration::from_millis(100),
            completed: Arc::new(AtomicBool::new(false)),
        });
        let store_for_endpoint: Arc<dyn KeyStore> = store.clone();
        let task_owner = MasterTaskOwner::new();
        let mut endpoint = Box::pin(MasterEndpoint::with_key_store_async(
            service,
            Arc::new(provider),
            store_for_endpoint,
            "master",
            None,
            &task_owner,
        ));
        ::tokio::select! {
            _result = &mut endpoint => panic!("key-store load unexpectedly completed early"),
            _ = ::tokio::time::sleep(Duration::from_millis(20)) => {}
        }
        drop(endpoint);
        task_owner.drain(Duration::from_secs(1)).await.unwrap();
        assert!(store.completed.load(Ordering::SeqCst));
    }

    #[test]
    fn wire_errors_are_safe_and_keep_command_correlation() {
        let request_id = id_base::Id::new_v4().unwrap();
        let frame = Frame::new(Message::Command(Command::CompleteSession {
            request_id,
            session_id: id_base::Id::new_v4().unwrap(),
        }));
        let error = master_err!(Model, "provider secret must not escape");
        let response = error_frame_for_test(&frame, &error);
        let Message::Error {
            request_id: response_id,
            error,
        } = response.message
        else {
            panic!("expected wire error");
        };
        assert_eq!(response_id, Some(request_id));
        assert_eq!(error.code, WireErrorCode::Internal);
        assert_eq!(error.message, "model request failed");
        assert!(!error.message.contains("secret"));
    }

    #[test]
    fn service_and_protocol_errors_keep_semantic_wire_categories() {
        let service_error = master_services::Error::new(
            master_services::ErrorKind::InvalidRequest,
            "private session diagnostic",
        );
        let service_error = master_err!(Service, "service operation failed", service_error,);
        let wire = wire_error(&service_error);
        assert_eq!(wire.code, WireErrorCode::NotFound);
        assert_eq!(wire.message, "session was not found");

        let protocol_errors = [
            protocol::Error::new(
                protocol::ErrorKind::InvalidTimestamp,
                "private timestamp diagnostic",
            ),
            protocol::Error::new(
                protocol::ErrorKind::InvalidChatResponse,
                "private response diagnostic",
            ),
            protocol::Error::new(
                protocol::ErrorKind::InvalidCorrelation,
                "private correlation diagnostic",
            ),
            protocol::Error::new(
                protocol::ErrorKind::InvalidPairingCode,
                "private pairing diagnostic",
            ),
            protocol::Error::new(
                protocol::ErrorKind::InvalidPairingCredential,
                "private credential diagnostic",
            ),
            protocol::Error::new(
                protocol::ErrorKind::UnsupportedVersion { version: 99 },
                "private version diagnostic",
            ),
        ];
        for protocol_error in protocol_errors {
            let expected = WireError::from_protocol_error(&protocol_error);
            let master_error = master_err!(Protocol, "protocol operation failed", protocol_error,);
            assert_eq!(wire_error(&master_error), expected);
        }
    }

    #[::tokio::test]
    async fn loopback_append_correlates_exact_request_and_committed_event() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("world".to_owned()),
        };

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hello"),
            deadline,
        )
        .await;
        let Message::ChatResponse(response) = response.message else {
            panic!("expected chat response");
        };
        assert_eq!(response.request_id, request_id.into_uuid());
        assert_eq!(response.session_id, session_id.into_uuid());
        assert_eq!(response.content, "world");
        let events = verification_service.events(session_id).await.unwrap();
        assert_eq!(events.len(), 3);
        let [_, user_event, assistant_event] = events.as_slice() else {
            panic!("session has exactly three events");
        };
        assert!(matches!(
            user_event.payload(),
            event_log::EventPayload::Message { content } if content == "hello"
        ));
        assert_eq!(response.user_event, to_wire_event(user_event));
        assert!(matches!(
            assistant_event.payload(),
            event_log::EventPayload::AssistantResponse(assistant)
                if assistant.request_id() == request_id && assistant.content() == "world"
        ));
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            &[(request_id, String::from("hello"), Vec::new())]
        );

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn streaming_loopback_delivers_ordered_chunks_then_terminal_response() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let provider = StreamingProvider {
            deltas: vec!["Hel".to_owned(), "lo, ".to_owned(), "world".to_owned()],
            final_usage: Some(agent::ChatUsage {
                prompt_tokens: 3,
                completion_tokens: 5,
                total_tokens: 8,
            }),
            hang_at_end: false,
            stream_calls: Arc::new(Mutex::new(0)),
        };

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hi"),
            deadline,
        )
        .await;

        let mut chunks = Vec::new();
        let response = loop {
            let frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
            match frame.message {
                Message::ChatResponseChunk(chunk) => {
                    assert_eq!(chunk.request_id, request_id.into_uuid());
                    assert_eq!(chunk.session_id, session_id.into_uuid());
                    chunks.push(chunk);
                }
                Message::ChatResponse(response) => break response,
                other => panic!("unexpected message while streaming: {other:?}"),
            }
        };

        // The fixture also yields a trailing empty-text usage delta; it must
        // not produce a fourth chunk on the wire.
        assert_eq!(chunks.len(), 3);
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.sequence)
                .collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        let concatenated: String = chunks.iter().map(|chunk| chunk.delta.clone()).collect();
        assert_eq!(concatenated, "Hello, world");
        assert_eq!(response.content, "Hello, world");
        assert_eq!(response.request_id, request_id.into_uuid());
        assert_eq!(response.session_id, session_id.into_uuid());

        let events = verification_service.events(session_id).await.unwrap();
        let assistant = events
            .iter()
            .find_map(|event| match event.payload() {
                event_log::EventPayload::AssistantResponse(assistant) => Some(assistant),
                _ => None,
            })
            .expect("assistant response event is durable");
        assert_eq!(assistant.content(), "Hello, world");

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn streaming_durable_replay_sends_zero_chunks() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let request_id = RequestId::new().unwrap();
        let stream_calls = Arc::new(Mutex::new(0));
        let provider = StreamingProvider {
            deltas: vec!["only".to_owned(), " once".to_owned()],
            final_usage: None,
            hang_at_end: false,
            stream_calls: Arc::clone(&stream_calls),
        };

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        // First round: drains the stream and commits durably.
        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hi"),
            deadline,
        )
        .await;
        let first_response = loop {
            let frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
            match frame.message {
                Message::ChatResponseChunk(_) => {}
                Message::ChatResponse(response) => break response,
                other => panic!("unexpected message while streaming: {other:?}"),
            }
        };
        assert_eq!(first_response.content, "only once");
        assert_eq!(*stream_calls.lock().unwrap(), 1);

        // Second round: the exact same request_id/content must replay the
        // durable response as one frame, with zero chunks and no second
        // provider stream call.
        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hi"),
            deadline,
        )
        .await;
        let replay_frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
        let Message::ChatResponse(replay_response) = replay_frame.message else {
            panic!("expected a single non-streamed chat response on replay");
        };
        assert_eq!(replay_response.content, "only once");
        assert_eq!(replay_response.user_event, first_response.user_event);
        assert_eq!(*stream_calls.lock().unwrap(), 1);

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn streaming_timeout_mid_stream_sends_error_and_does_not_persist() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let provider = StreamingProvider {
            deltas: vec!["partial".to_owned(), " text".to_owned()],
            final_usage: None,
            hang_at_end: true,
            stream_calls: Arc::new(Mutex::new(0)),
        };
        let config = MasterConfig::new(4)
            .unwrap()
            .with_model_timeout(Duration::from_millis(80))
            .unwrap();

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider))
            .unwrap()
            .with_config(config);
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hi"),
            deadline,
        )
        .await;

        let mut chunks = Vec::new();
        let error = loop {
            let frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
            match frame.message {
                Message::ChatResponseChunk(chunk) => chunks.push(chunk),
                Message::Error { error, .. } => break error,
                other => panic!("unexpected message while streaming: {other:?}"),
            }
        };
        assert_eq!(chunks.len(), 2);
        assert_eq!(error.code, WireErrorCode::Internal);

        assert!(
            verification_service
                .assistant_response(session_id, request_id)
                .await
                .unwrap()
                .is_none(),
            "a timed-out generation must not be durably committed"
        );

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn streaming_response_over_limit_is_rejected_without_persistence() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let provider = StreamingProvider {
            deltas: vec!["x".repeat(protocol::MAX_CHAT_CHUNK_DELTA_BYTES + 1)],
            final_usage: None,
            hang_at_end: false,
            stream_calls: Arc::new(Mutex::new(0)),
        };

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hi"),
            deadline,
        )
        .await;

        let Message::Error { error, .. } =
            recv_frame_until(&mut transport, &mut channel, &codec, deadline)
                .await
                .message
        else {
            panic!("expected resource-limit response");
        };
        assert_eq!(error.code, WireErrorCode::ResourceLimit);
        assert!(
            verification_service
                .assistant_response(session_id, request_id)
                .await
                .unwrap()
                .is_none(),
            "an oversized stream must not be durably committed"
        );

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn streaming_terminal_response_over_secure_limit_is_not_persisted() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let provider = StreamingProvider {
            deltas: vec!["x".repeat(protocol::MAX_CHAT_CHUNK_DELTA_BYTES); 5],
            final_usage: None,
            hang_at_end: false,
            stream_calls: Arc::new(Mutex::new(0)),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hi"),
            deadline,
        )
        .await;

        let mut chunks = 0;
        let error = loop {
            let frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
            match frame.message {
                Message::ChatResponseChunk(_) => chunks += 1,
                Message::Error { error, .. } => break error,
                other => panic!("unexpected message while streaming: {other:?}"),
            }
        };
        assert_eq!(chunks, 5);
        assert_eq!(error.code, WireErrorCode::ResourceLimit);
        assert!(
            verification_service
                .assistant_response(session_id, request_id)
                .await
                .unwrap()
                .is_none(),
            "a stream whose terminal frame exceeds Noise must not be durable"
        );

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn streaming_client_disconnect_mid_stream_still_commits_durably() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let request_id = RequestId::new().unwrap();
        let provider = StreamingProvider {
            deltas: vec!["one".to_owned(), "two".to_owned(), "three".to_owned()],
            final_usage: None,
            hang_at_end: false,
            stream_calls: Arc::new(Mutex::new(0)),
        };

        let first_server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let first_address = first_server.local_addr().unwrap();
        let first_endpoint = MasterEndpoint::new(service.clone(), Arc::new(provider)).unwrap();
        let first_task = ::tokio::spawn(first_endpoint.serve_once(first_server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(first_address, deadline).await;

        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hi"),
            deadline,
        )
        .await;

        // Read exactly one chunk, then drop the connection mid-stream. The
        // master must keep draining the provider and commit the durable
        // response anyway; the terminal frame send will simply fail on the
        // now-dead connection, which the existing connection loop already
        // tolerates as an ordinary disconnect.
        let first_frame = recv_frame_until(&mut transport, &mut channel, &codec, deadline).await;
        assert!(matches!(first_frame.message, Message::ChatResponseChunk(_)));
        drop(transport);
        // The first server task will end (its final frame send fails on the
        // dropped connection); tolerate whatever it returns and just wait
        // for it to finish so persistence has had a chance to complete.
        match join_fixture(first_task, deadline).await {
            Ok(_) | Err(_) => {}
        }

        // Reconnect with a fresh client and a provider that must not be
        // called: the durable response should already be committed.
        let calls = Arc::new(Mutex::new(Vec::new()));
        let second_provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("must-not-be-used".to_owned()),
        };
        let second_server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let second_address = second_server.local_addr().unwrap();
        let second_endpoint =
            MasterEndpoint::new(service.clone(), Arc::new(second_provider)).unwrap();
        let second_task = ::tokio::spawn(second_endpoint.serve_once(second_server));
        let deadline = fixture_deadline();
        let (mut second_transport, mut second_channel, second_codec) =
            connect_test_client_until(second_address, deadline).await;

        let replay = roundtrip_until(
            &mut second_transport,
            &mut second_channel,
            &second_codec,
            &append_frame(request_id, session_id, "hi"),
            deadline,
        )
        .await;
        let Message::ChatResponse(replay_response) = replay.message else {
            panic!("expected the durable response to replay as one frame");
        };
        assert_eq!(replay_response.content, "onetwothree");
        assert!(
            calls.lock().unwrap().is_empty(),
            "reconnecting must not re-invoke the provider once the response is durable"
        );

        let events = service.events(session_id).await.unwrap();
        let assistant = events
            .iter()
            .find_map(|event| match event.payload() {
                event_log::EventPayload::AssistantResponse(assistant) => Some(assistant),
                _ => None,
            })
            .expect("assistant response event is durable");
        assert_eq!(assistant.content(), "onetwothree");

        second_transport.close_until(deadline).await.unwrap();
        join_fixture(second_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn later_turns_receive_prior_turns_as_ordered_history() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("reply".to_owned()),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let peer = test_peer_identity();

        for content in ["first", "second", "third"] {
            endpoint
                .handle_command(
                    Command::AppendMessage {
                        request_id: RequestId::new().unwrap().into_uuid(),
                        session_id: session_id.into_uuid(),
                        content: content.to_owned(),
                    },
                    &peer,
                )
                .await
                .unwrap();
        }

        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        let [first_call, second_call, third_call] = calls.as_slice() else {
            panic!("expected exactly three recorded calls");
        };
        assert_eq!(first_call.2, Vec::new());
        assert_eq!(
            second_call.2,
            vec![
                (ChatRole::User, "first".to_owned()),
                (ChatRole::Assistant, "reply".to_owned())
            ]
        );
        assert_eq!(
            third_call.2,
            vec![
                (ChatRole::User, "first".to_owned()),
                (ChatRole::Assistant, "reply".to_owned()),
                (ChatRole::User, "second".to_owned()),
                (ChatRole::Assistant, "reply".to_owned()),
            ]
        );
    }

    #[::tokio::test]
    async fn history_is_bounded_to_the_recent_event_window() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("reply".to_owned()),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let peer = test_peer_identity();

        for round in 0..25 {
            endpoint
                .handle_command(
                    Command::AppendMessage {
                        request_id: RequestId::new().unwrap().into_uuid(),
                        session_id: session_id.into_uuid(),
                        content: format!("turn {round}"),
                    },
                    &peer,
                )
                .await
                .unwrap();
        }

        let calls = calls.lock().unwrap();
        let last_history = &calls.last().unwrap().2;
        assert!(last_history.len() <= HISTORY_WINDOW_EVENTS);
        assert!(!last_history.contains(&(ChatRole::User, "turn 0".to_owned())));
        assert!(last_history.contains(&(ChatRole::User, "turn 23".to_owned())));
    }

    #[::tokio::test]
    async fn stalled_fixture_receive_times_out_and_join_is_drained() {
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let deadline = Instant::now() + Duration::from_millis(100);
        let server_task = ::tokio::spawn(async move {
            let _connection = server.accept_until(deadline).await.unwrap();
            std::future::pending::<()>().await;
        });
        let mut transport = ClientTransport::connect_until(&format!("ws://{address}"), deadline)
            .await
            .unwrap();

        let error = transport.recv_until(deadline).await.unwrap_err();
        assert!(matches!(error.kind(), TransportErrorKind::Timeout));
        let join_result = join_fixture(server_task, deadline).await;
        assert!(matches!(join_result, Err(error) if error.is_cancelled()));
    }

    #[::tokio::test]
    async fn stage5_loopback_client_replica_proves_committed_user_event() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let content = "stage 5 message";
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("stage 5 model response".to_owned()),
        };
        let replica_store = SqliteReplicaStore::connect("sqlite::memory:")
            .await
            .unwrap();
        let mut client = Client::load(replica_store.clone(), session_id)
            .await
            .unwrap();

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = Instant::now() + Duration::from_secs(5);
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client.resume_frame(RequestId::new().unwrap()),
            deadline,
        )
        .await;
        let Message::Sync(sync) = response.message else {
            panic!("expected session resume response");
        };
        assert_eq!(client.apply_sync(sync).await.unwrap(), 1);
        assert_eq!(client.snapshot().event_count(), 1);

        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client.append_message_command(request_id, content),
            deadline,
        )
        .await;
        let Message::ChatResponse(response) = response.message else {
            panic!("expected chat response");
        };
        assert_eq!(RequestId::from(response.request_id), request_id);
        assert_eq!(SessionId::from(response.session_id), session_id);
        assert_eq!(response.content, "stage 5 model response");
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            &[(request_id, content.to_owned(), Vec::new())]
        );

        let server_events = verification_service.events(session_id).await.unwrap();
        assert_eq!(server_events.len(), 3);
        let [start_event, user_event, assistant_event] = server_events.as_slice() else {
            panic!("session has exactly three events");
        };
        assert!(matches!(
            start_event.payload(),
            event_log::EventPayload::SessionStarted
        ));
        assert!(matches!(
            user_event.payload(),
            event_log::EventPayload::Message { content: event_content }
                if event_content == content
        ));
        assert_eq!(response.user_event, to_wire_event(user_event));
        assert!(matches!(
            assistant_event.payload(),
            event_log::EventPayload::AssistantResponse(assistant)
                if assistant.request_id() == request_id
                    && assistant.content() == "stage 5 model response"
        ));
        assert_eq!(
            client
                .apply_received_event(response.user_event)
                .await
                .unwrap(),
            client_core::ApplyResult::Applied
        );
        assert_eq!(client.snapshot().event_count(), 2);

        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client.resume_frame(RequestId::new().unwrap()),
            deadline,
        )
        .await;
        let Message::Sync(sync) = response.message else {
            panic!("expected assistant response sync");
        };
        assert_eq!(client.apply_sync(sync).await.unwrap(), 1);
        assert_eq!(client.snapshot().assistant_responses().len(), 1);

        let replica_events = replica_store.load_events(session_id).await.unwrap();
        assert_eq!(replica_events, server_events);
        assert_eq!(replica_events.len(), 3);
        let [
            replica_start_event,
            replica_user_event,
            replica_assistant_event,
        ] = replica_events.as_slice()
        else {
            panic!("replica has exactly three events");
        };
        assert!(matches!(
            replica_start_event.payload(),
            event_log::EventPayload::SessionStarted
        ));
        assert!(matches!(
            replica_user_event.payload(),
            event_log::EventPayload::Message { content: event_content }
                if event_content == content
        ));
        assert_eq!(replica_assistant_event, assistant_event);

        // A second message sent right after the first, without the
        // intervening resync above, would see its user event as a sequence
        // gap: the master commits an assistant-response event after every
        // user event, but only the user event rides back on the chat
        // response, so a client that never resyncs falls one event behind
        // on every turn.
        let second_request_id = RequestId::new().unwrap();
        let second_content = "stage 5 second message";
        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client.append_message_command(second_request_id, second_content),
            deadline,
        )
        .await;
        let Message::ChatResponse(second_response) = response.message else {
            panic!("expected a second chat response");
        };
        assert_eq!(
            client
                .apply_received_event(second_response.user_event)
                .await
                .unwrap(),
            client_core::ApplyResult::Applied
        );

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn clean_database_creates_session_and_applies_a_followup_command() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let verification_service = service.clone();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let replica_store = SqliteReplicaStore::connect("sqlite::memory:")
            .await
            .unwrap();
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        let create_request = RequestId::new().unwrap();
        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client_core::create_session_frame(create_request),
            deadline,
        )
        .await;
        let Message::CommandEvent(created) = response.message else {
            panic!(
                "expected correlated create-session event: {:?}",
                response.message
            );
        };
        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client_core::create_session_frame(create_request),
            deadline,
        )
        .await;
        let Message::CommandEvent(replayed) = response.message else {
            panic!(
                "expected replayed create-session event: {:?}",
                response.message
            );
        };
        assert_eq!(replayed, created);
        let created_session_id = created.session_id;
        let mut client =
            Client::from_created_response(replica_store.clone(), create_request, created)
                .await
                .unwrap();
        assert_eq!(client.snapshot().event_count(), 1);

        // A distinct request id now creates a second, distinct session
        // instead of conflicting with the first: multi-session support means
        // "no cached id" no longer implies "the database already has one".
        let second_create = RequestId::new().unwrap();
        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client_core::create_session_frame(second_create),
            deadline,
        )
        .await;
        let Message::CommandEvent(second_created) = response.message else {
            panic!(
                "expected correlated create-session event: {:?}",
                response.message
            );
        };
        assert_ne!(second_created.session_id, created_session_id);

        let checkpoint_request = RequestId::new().unwrap();
        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client.create_checkpoint_command(checkpoint_request, "bootstrapped"),
            deadline,
        )
        .await;
        let Message::CommandEvent(checkpoint) = response.message else {
            panic!("expected correlated checkpoint event");
        };
        client
            .apply_command_event(checkpoint_request, checkpoint)
            .await
            .unwrap();
        assert_eq!(client.snapshot().event_count(), 2);
        assert_eq!(
            client
                .snapshot()
                .checkpoints()
                .first()
                .expect("checkpoint is projected")
                .label(),
            "bootstrapped"
        );

        let session_id = client.session_id();
        let durable = verification_service.events(session_id).await.unwrap();
        assert_eq!(durable.len(), 2);
        assert!(matches!(
            durable.get(1).expect("checkpoint event is durable").payload(),
            event_log::EventPayload::Checkpoint { label } if label == "bootstrapped"
        ));
        assert_eq!(
            replica_store.load_events(session_id).await.unwrap(),
            durable
        );

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn loopback_provider_failure_is_safe_and_user_event_is_durable() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Failure {
                kind: agent::ErrorKind::RequestFailed,
                message: "provider secret sentinel".to_owned(),
            },
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hello"),
            deadline,
        )
        .await;
        let Message::Error {
            request_id: response_id,
            error,
        } = response.message
        else {
            panic!("expected provider error");
        };
        assert_eq!(response_id, Some(request_id.into_uuid()));
        assert_eq!(error.code, WireErrorCode::Internal);
        assert_eq!(error.message, "model request failed");
        assert!(!error.message.contains("sentinel"));
        assert_eq!(
            verification_service.events(session_id).await.unwrap().len(),
            2
        );

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn invalid_model_input_is_rejected_before_durable_append() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("must not be returned".to_owned()),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;
        let empty_request_id = RequestId::new().unwrap();
        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(empty_request_id, session_id, ""),
            deadline,
        )
        .await;
        let Message::Error {
            request_id: response_id,
            error,
        } = response.message
        else {
            panic!("expected invalid model error");
        };
        assert_eq!(response_id, Some(empty_request_id.into_uuid()));
        assert_eq!(error.code, WireErrorCode::Internal);
        assert_eq!(error.message, "model request failed");

        assert!(calls.lock().unwrap().is_empty());
        assert_eq!(
            verification_service.events(session_id).await.unwrap().len(),
            1
        );
        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn oversized_model_input_is_rejected_before_durable_append() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("must not be returned".to_owned()),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let peer = test_peer_identity();
        let request_id = RequestId::new().unwrap();
        let error = endpoint
            .handle_command(
                Command::AppendMessage {
                    request_id: request_id.into_uuid(),
                    session_id: session_id.into_uuid(),
                    content: "x".repeat(64 * 1024 + 1),
                },
                &peer,
            )
            .await
            .unwrap_err();

        assert_eq!(error.kind(), ErrorKind::Model);
        assert!(calls.lock().unwrap().is_empty());
        assert_eq!(
            verification_service.events(session_id).await.unwrap().len(),
            1
        );
    }

    #[::tokio::test]
    async fn list_sessions_returns_created_sessions_in_order() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let peer = test_peer_identity();

        let first_create = endpoint
            .handle_command(
                Command::CreateSession {
                    request_id: RequestId::new().unwrap().into_uuid(),
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::CommandEvent(first) = first_create.message else {
            panic!("expected correlated create-session event");
        };
        let second_create = endpoint
            .handle_command(
                Command::CreateSession {
                    request_id: RequestId::new().unwrap().into_uuid(),
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::CommandEvent(second) = second_create.message else {
            panic!("expected correlated create-session event");
        };
        assert_ne!(first.session_id, second.session_id);

        let list_request_id = RequestId::new().unwrap();
        let response = endpoint
            .handle_command(
                Command::ListSessions {
                    request_id: list_request_id.into_uuid(),
                    after: id_base::Id::nil(),
                    page_sessions: 10,
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::SessionList(list) = response.message else {
            panic!("expected session list response: {:?}", response.message);
        };
        assert_eq!(list.request_id, list_request_id.into_uuid());
        assert!(!list.has_more);
        let ids: Vec<_> = list
            .sessions
            .iter()
            .map(|summary| summary.session_id)
            .collect();
        assert_eq!(ids, [first.session_id, second.session_id]);
    }

    #[::tokio::test]
    async fn untrusted_peer_is_rejected_for_list_sessions() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let root = std::env::temp_dir().join(format!(
            "tau-master-list-sessions-security-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let key_store: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(&root));
        let endpoint =
            MasterEndpoint::with_key_store(service, Arc::new(provider), key_store, "master", None)
                .unwrap();
        let peer = test_peer_identity();
        let error = endpoint
            .handle_command(
                Command::ListSessions {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    after: id_base::Id::nil(),
                    page_sessions: 10,
                },
                &peer,
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Pairing);
        drop(std::fs::remove_dir_all(root));
    }

    #[cfg(target_os = "linux")]
    async fn git_fixture(root: &std::path::Path, arguments: &[&str]) {
        let status = ::tokio::time::timeout(
            FIXTURE_TIMEOUT,
            ::tokio::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(arguments)
                .env("GIT_TERMINAL_PROMPT", "0")
                .status(),
        )
        .await
        .expect("git fixture deadline")
        .expect("git fixture spawn");
        assert!(
            status.success(),
            "git fixture command failed: {arguments:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[::tokio::test]
    async fn execution_persistence_failure_reservation_prevents_rerun() {
        let root = std::env::temp_dir().join(format!(
            "tau-execution-reservation-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let repository = root.join("repository");
        let worktrees = root.join("worktrees");
        ::tokio::fs::create_dir_all(&repository).await.unwrap();
        git_fixture(&repository, &["init", "-b", "main"]).await;
        git_fixture(
            &repository,
            &["config", "user.email", "tau@example.invalid"],
        )
        .await;
        git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
        ::tokio::fs::write(repository.join("README"), b"fixture")
            .await
            .unwrap();
        git_fixture(&repository, &["add", "README"]).await;
        git_fixture(&repository, &["commit", "-m", "fixture"]).await;

        let session_id = SessionId::new().unwrap();
        let inner = session_sqlite::SqliteSessionRepository::connect("sqlite::memory:")
            .await
            .unwrap();
        let service = MasterService::new(FailNextAssistantRepository {
            inner,
            fail_next: Arc::new(AtomicBool::new(false)),
            fail_next_execution: Arc::new(AtomicBool::new(true)),
        });
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(RecordingProvider {
                calls: Arc::new(Mutex::new(Vec::new())),
                result: ProviderResult::Success("unused".into()),
            }),
        )
        .unwrap()
        .with_local_execution("main", repository, worktrees, root.join("blobs"), 1)
        .unwrap();
        let counter = root.join("invocations");
        let request_id = RequestId::new().unwrap();
        let command = Command::Execute {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            workspace: "main".into(),
            revision: "HEAD".into(),
            program: "/bin/sh".into(),
            arguments: vec!["-c".into(), format!("printf x >> {}", counter.display())],
            directory: None,
            environment: std::collections::BTreeMap::new(),
            timeout_ms: 5_000,
            output_limit: 1024,
        };
        let peer = test_peer_identity();
        let error = endpoint
            .handle_command(command.clone(), &peer)
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Service);
        assert_eq!(::tokio::fs::read(&counter).await.unwrap(), b"x");

        let retry = endpoint.handle_command(command, &peer).await.unwrap_err();
        assert_eq!(retry.kind(), ErrorKind::Service);
        assert!(retry.message().contains("outcome is uncertain"));
        assert_eq!(::tokio::fs::read(&counter).await.unwrap(), b"x");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[::tokio::test]
    async fn local_execution_persists_artifacts_replays_and_cleans_worktree() {
        async fn git(root: &std::path::Path, arguments: &[&str]) {
            git_fixture(root, arguments).await;
        }

        let root = std::env::temp_dir().join(format!(
            "tau-execute-e2e-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let repository = root.join("repository");
        let worktrees = root.join("worktrees");
        let blobs = root.join("blobs");
        ::tokio::fs::create_dir_all(&repository).await.unwrap();
        git(&repository, &["init", "-b", "main"]).await;
        git(
            &repository,
            &["config", "user.email", "tau@example.invalid"],
        )
        .await;
        git(&repository, &["config", "user.name", "Tau Test"]).await;
        ::tokio::fs::write(repository.join("README"), b"fixture")
            .await
            .unwrap();
        git(&repository, &["add", "README"]).await;
        git(&repository, &["commit", "-m", "fixture"]).await;

        let session_id = SessionId::new().unwrap();
        let database_url = format!("sqlite://{}?mode=rwc", root.join("session.db").display());
        let service = open_master(&database_url).await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let endpoint = MasterEndpoint::new(
            service.clone(),
            Arc::new(RecordingProvider {
                calls: Arc::new(Mutex::new(Vec::new())),
                result: ProviderResult::Success("unused".into()),
            }),
        )
        .unwrap()
        .with_local_execution(
            "main",
            repository.clone(),
            worktrees.clone(),
            blobs.clone(),
            2,
        )
        .unwrap();
        let peer = test_peer_identity();
        let reserved_request = RequestId::new().unwrap();
        service
            .create_checkpoint_command(
                session_id,
                reserved_request,
                Command::CreateCheckpoint {
                    request_id: reserved_request.into_uuid(),
                    session_id: session_id.into_uuid(),
                    label: "reserved".into(),
                }
                .identity(),
                Timestamp::now_utc(),
                "reserved",
            )
            .await
            .unwrap();
        let preflight_error = endpoint
            .handle_command(
                Command::Execute {
                    request_id: reserved_request.into_uuid(),
                    session_id: session_id.into_uuid(),
                    workspace: "main".into(),
                    revision: "HEAD".into(),
                    program: "/usr/bin/printf".into(),
                    arguments: vec!["must-not-run".into()],
                    directory: None,
                    environment: std::collections::BTreeMap::new(),
                    timeout_ms: 5_000,
                    output_limit: 1024,
                },
                &peer,
            )
            .await
            .unwrap_err();
        assert_eq!(preflight_error.kind(), ErrorKind::Service);
        assert!(
            !::tokio::fs::try_exists(worktrees.join(reserved_request.into_uuid().to_string()))
                .await
                .unwrap()
        );
        let request_id = RequestId::new().unwrap();
        let command = Command::Execute {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            workspace: "main".into(),
            revision: "HEAD".into(),
            program: "/usr/bin/printf".into(),
            arguments: vec!["tau-output".into()],
            directory: None,
            environment: std::collections::BTreeMap::new(),
            timeout_ms: 5_000,
            output_limit: 1024,
        };
        let first = endpoint
            .handle_command(command.clone(), &peer)
            .await
            .unwrap();
        let Message::ExecutionResponse(first) = first.message else {
            panic!("expected execution response");
        };
        let digest = first.stdout_artifact.expect("stdout artifact");
        let digest_text: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            ::tokio::fs::read(blobs.join(digest_text)).await.unwrap(),
            b"tau-output"
        );
        assert!(
            !::tokio::fs::try_exists(worktrees.join(request_id.into_uuid().to_string()))
                .await
                .unwrap()
        );

        drop(endpoint);
        drop(service);
        let replay_service = open_master(&database_url).await.unwrap();
        let replay_endpoint = MasterEndpoint::new(
            replay_service.clone(),
            Arc::new(RecordingProvider {
                calls: Arc::new(Mutex::new(Vec::new())),
                result: ProviderResult::Success("unused".into()),
            }),
        )
        .unwrap()
        .with_local_execution("main", repository, worktrees, blobs, 2)
        .unwrap();
        let replay = replay_endpoint
            .handle_command(command, &peer)
            .await
            .unwrap();
        let Message::ExecutionResponse(replay) = replay.message else {
            panic!("expected replay response");
        };
        assert_eq!(replay.event.sequence, first.event.sequence);
        let conflict = replay_endpoint
            .handle_command(
                Command::Execute {
                    request_id: request_id.into_uuid(),
                    session_id: session_id.into_uuid(),
                    workspace: "main".into(),
                    revision: "HEAD".into(),
                    program: "/usr/bin/false".into(),
                    arguments: Vec::new(),
                    directory: None,
                    environment: std::collections::BTreeMap::new(),
                    timeout_ms: 5_000,
                    output_limit: 1024,
                },
                &peer,
            )
            .await
            .unwrap_err();
        assert_eq!(conflict.kind(), ErrorKind::Service);
        let timeout_request = RequestId::new().unwrap();
        let timeout = replay_endpoint
            .handle_command(
                Command::Execute {
                    request_id: timeout_request.into_uuid(),
                    session_id: session_id.into_uuid(),
                    workspace: "main".into(),
                    revision: "HEAD".into(),
                    program: "/usr/bin/sleep".into(),
                    arguments: vec!["2".into()],
                    directory: None,
                    environment: std::collections::BTreeMap::new(),
                    timeout_ms: 30,
                    output_limit: 1024,
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::ExecutionResponse(timeout) = timeout.message else {
            panic!("expected timeout response");
        };
        assert_eq!(timeout.outcome, protocol::ExecutionOutcome::TimedOut);
        assert!(
            !::tokio::fs::try_exists(
                replay_endpoint
                    .execution
                    .as_ref()
                    .unwrap()
                    .worktree_root
                    .join(timeout_request.into_uuid().to_string())
            )
            .await
            .unwrap()
        );
        assert_eq!(replay_service.events(session_id).await.unwrap().len(), 4);
        drop(replay_endpoint);
        drop(replay_service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[::tokio::test]
    async fn direct_execution_cancellation_drains_descendants_and_cleans_worktree() {
        let root = std::env::temp_dir().join(format!(
            "tau-direct-cancellation-e2e-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let repository = root.join("repository");
        let worktrees = root.join("worktrees");
        let blobs = root.join("blobs");
        let pid_file = root.join("descendant.pid");
        ::tokio::fs::create_dir_all(&repository).await.unwrap();
        git_fixture(&repository, &["init", "-b", "main"]).await;
        git_fixture(
            &repository,
            &["config", "user.email", "tau@example.invalid"],
        )
        .await;
        git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
        ::tokio::fs::write(repository.join("README"), b"fixture")
            .await
            .unwrap();
        git_fixture(&repository, &["add", "README"]).await;
        git_fixture(&repository, &["commit", "-m", "fixture"]).await;

        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(RecordingProvider {
                calls: Arc::new(Mutex::new(Vec::new())),
                result: ProviderResult::Success("unused".to_owned()),
            }),
        )
        .unwrap()
        .with_config(
            MasterConfig::new(1)
                .unwrap()
                .with_shutdown_timeout(Duration::from_nanos(1))
                .unwrap(),
        )
        .with_local_execution("main", repository, worktrees.clone(), blobs, 1)
        .unwrap();
        let request_id = RequestId::new().unwrap();
        let command = Command::Execute {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            workspace: "main".to_owned(),
            revision: "HEAD".to_owned(),
            program: "/bin/sh".to_owned(),
            arguments: vec![
                "-c".to_owned(),
                format!("sleep 300 & echo $! > {} ; wait", pid_file.display()),
            ],
            directory: None,
            environment: BTreeMap::new(),
            timeout_ms: 120_000,
            output_limit: 1024,
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task =
            ::tokio::spawn(endpoint.clone().serve_with_shutdown(server, async move {
                drop(shutdown_receiver.await);
            }));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;
        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &Frame::new(Message::Command(command)),
            deadline,
        )
        .await;
        ::tokio::time::timeout(Duration::from_secs(2), async {
            while !::tokio::fs::try_exists(&pid_file).await.unwrap() {
                ::tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("direct execution fixture should record its descendant");
        shutdown_sender.send(()).unwrap();
        let shutdown_error = join_fixture(server_task, deadline)
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(shutdown_error.kind(), ErrorKind::Lifecycle);
        ::tokio::time::timeout(Duration::from_secs(2), async {
            while ::tokio::fs::try_exists(worktrees.join(request_id.into_uuid().to_string()))
                .await
                .unwrap()
            {
                ::tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("timed-out shutdown must transfer worktree cleanup to supervision");
        let pid = ::tokio::fs::read_to_string(&pid_file)
            .await
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            assert_eq!(status.split_whitespace().nth(2), Some("Z"));
        }
        assert!(
            !::tokio::fs::try_exists(worktrees.join(request_id.into_uuid().to_string()))
                .await
                .unwrap()
        );
        drop(transport);

        let abrupt_request = RequestId::new().unwrap();
        let abrupt_pid_file = root.join("abrupt-descendant.pid");
        let abrupt_command = Command::Execute {
            request_id: abrupt_request.into_uuid(),
            session_id: session_id.into_uuid(),
            workspace: "main".to_owned(),
            revision: "HEAD".to_owned(),
            program: "/bin/sh".to_owned(),
            arguments: vec![
                "-c".to_owned(),
                format!("sleep 300 & echo $! > {} ; wait", abrupt_pid_file.display()),
            ],
            directory: None,
            environment: BTreeMap::new(),
            timeout_ms: 120_000,
            output_limit: 1024,
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let server_task = ::tokio::spawn(
            endpoint
                .clone()
                .serve_with_shutdown(server, std::future::pending()),
        );
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;
        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &Frame::new(Message::Command(abrupt_command)),
            deadline,
        )
        .await;
        ::tokio::time::timeout(Duration::from_secs(2), async {
            while !::tokio::fs::try_exists(&abrupt_pid_file).await.unwrap() {
                ::tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("abrupt execution fixture should record its descendant");
        server_task.abort();
        let join_result = join_fixture(server_task, deadline).await;
        assert!(matches!(join_result, Err(error) if error.is_cancelled()));
        ::tokio::time::timeout(Duration::from_secs(2), async {
            while ::tokio::fs::try_exists(worktrees.join(abrupt_request.into_uuid().to_string()))
                .await
                .unwrap()
            {
                ::tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("abrupt serving cancellation should clean the worktree");
        let abrupt_pid = ::tokio::fs::read_to_string(&abrupt_pid_file)
            .await
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        if let Ok(status) = std::fs::read_to_string(format!("/proc/{abrupt_pid}/stat")) {
            assert_eq!(status.split_whitespace().nth(2), Some("Z"));
        }
        drop(transport);
        drop(endpoint);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[::tokio::test]
    async fn graceful_shutdown_after_model_tool_cancellation_succeeds() {
        let root = std::env::temp_dir().join(format!(
            "tau-model-tool-shutdown-e2e-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let repository = root.join("repository");
        let worktrees = root.join("worktrees");
        ::tokio::fs::create_dir_all(&repository).await.unwrap();
        git_fixture(&repository, &["init", "-b", "main"]).await;
        git_fixture(
            &repository,
            &["config", "user.email", "tau@example.invalid"],
        )
        .await;
        git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
        ::tokio::fs::write(repository.join("README"), b"fixture")
            .await
            .unwrap();
        git_fixture(&repository, &["add", "README"]).await;
        git_fixture(&repository, &["commit", "-m", "fixture"]).await;
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(TimeoutToolProvider {
                command: "sleep 300".to_owned(),
            }),
        )
        .unwrap()
        .with_local_execution("main", repository, worktrees.clone(), root.join("blobs"), 1)
        .unwrap();
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task =
            ::tokio::spawn(endpoint.clone().serve_with_shutdown(server, async move {
                drop(shutdown_receiver.await);
            }));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;
        send_frame_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(RequestId::new().unwrap(), session_id, "run the tool"),
            deadline,
        )
        .await;
        ::tokio::time::timeout(Duration::from_secs(2), async {
            while !::tokio::fs::try_exists(worktrees.join("tool-timeout-call"))
                .await
                .unwrap()
            {
                ::tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("model tool should create a worktree");
        shutdown_sender.send(()).unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
        assert!(
            !::tokio::fs::try_exists(worktrees.join("tool-timeout-call"))
                .await
                .unwrap()
        );
        drop(transport);
        drop(endpoint);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A fake provider that requests one `run_command` tool call on its
    /// first invocation for a given request id, then returns a final message
    /// once that request carries tool activity. Records every request it
    /// sees so a test can inspect what tool result master fed back.
    #[derive(Clone, Default)]
    struct ToolCallingProvider {
        calls: Arc<Mutex<Vec<ChatRequest>>>,
    }

    impl ModelProvider for ToolCallingProvider {
        fn complete<'a>(
            &'a self,
            request: ChatRequest,
        ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
            let has_tool_activity = !request.tool_activity().is_empty();
            self.calls
                .lock()
                .expect("tool calling provider lock is not poisoned")
                .push(request);
            Box::pin(async move {
                if has_tool_activity {
                    agent::ChatResponse::try_new("final answer").map(agent::ChatOutcome::Message)
                } else {
                    let call = agent::ToolCall::try_new(
                        "call-1",
                        "run_command",
                        r#"{"command":"printf tau-tool-output"}"#,
                    )
                    .unwrap();
                    agent::ChatOutcome::try_tool_calls(vec![call])
                }
            })
        }
    }

    #[derive(Clone)]
    struct TimeoutToolProvider {
        command: String,
    }

    impl ModelProvider for TimeoutToolProvider {
        fn complete<'a>(
            &'a self,
            request: ChatRequest,
        ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
            let has_tool_activity = !request.tool_activity().is_empty();
            let command = self.command.clone();
            Box::pin(async move {
                if has_tool_activity {
                    agent::ChatResponse::try_new("must not persist")
                        .map(agent::ChatOutcome::Message)
                } else {
                    let encoded_command = String::from_utf8(
                        json_base::serde_json::to_vec(&command).map_err(|error| {
                            agent::Error::new(
                                agent::ErrorKind::Internal,
                                format!("fixture tool arguments are invalid: {error}"),
                            )
                        })?,
                    )
                    .map_err(|error| {
                        agent::Error::new(
                            agent::ErrorKind::Internal,
                            format!("fixture tool arguments are not UTF-8: {error}"),
                        )
                    })?;
                    let arguments = format!(r#"{{"command":{encoded_command}}}"#);
                    let call = agent::ToolCall::try_new("timeout-call", "run_command", arguments)?;
                    agent::ChatOutcome::try_tool_calls(vec![call])
                }
            })
        }
    }

    #[cfg(target_os = "linux")]
    #[::tokio::test]
    async fn tool_call_runs_a_command_and_resolves_to_a_final_message() {
        let root = std::env::temp_dir().join(format!(
            "tau-tool-call-e2e-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let repository = root.join("repository");
        let worktrees = root.join("worktrees");
        let blobs = root.join("blobs");
        ::tokio::fs::create_dir_all(&repository).await.unwrap();
        git_fixture(&repository, &["init", "-b", "main"]).await;
        git_fixture(
            &repository,
            &["config", "user.email", "tau@example.invalid"],
        )
        .await;
        git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
        ::tokio::fs::write(repository.join("README"), b"fixture")
            .await
            .unwrap();
        git_fixture(&repository, &["add", "README"]).await;
        git_fixture(&repository, &["commit", "-m", "fixture"]).await;

        let session_id = SessionId::new().unwrap();
        let database_url = format!("sqlite://{}?mode=rwc", root.join("session.db").display());
        let service = open_master(&database_url).await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let provider = ToolCallingProvider::default();
        let endpoint = MasterEndpoint::new(service.clone(), Arc::new(provider.clone()))
            .unwrap()
            .with_local_execution("main", repository.clone(), worktrees, blobs, 2)
            .unwrap();
        let peer = test_peer_identity();
        let request_id = RequestId::new().unwrap();
        let response = endpoint
            .handle_command(
                Command::AppendMessage {
                    request_id: request_id.into_uuid(),
                    session_id: session_id.into_uuid(),
                    content: "please run a command".into(),
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::ChatResponse(response) = response.message else {
            panic!("expected a chat response: {:?}", response.message);
        };
        assert_eq!(response.content, "final answer");

        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let first_round = calls.first().expect("first round request");
        assert!(
            first_round
                .tools()
                .iter()
                .any(|tool| tool.name() == "run_command")
        );
        assert!(first_round.tool_activity().is_empty());
        let second_round = calls.get(1).expect("second round request");
        let activity = second_round
            .tool_activity()
            .first()
            .expect("second round carries the resolved tool activity");
        let result = activity.results().first().expect("one tool result");
        assert_eq!(result.call_id().as_str(), "call-1");
        assert!(result.content().contains("tau-tool-output"));
        drop(calls);

        drop(endpoint);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[::tokio::test]
    async fn model_timeout_cancels_tool_descendants_and_cleans_the_worktree() {
        let root = std::env::temp_dir().join(format!(
            "tau-tool-timeout-e2e-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let repository = root.join("repository");
        let worktrees = root.join("worktrees");
        let blobs = root.join("blobs");
        let pid_file = root.join("descendant.pid");
        ::tokio::fs::create_dir_all(&repository).await.unwrap();
        git_fixture(&repository, &["init", "-b", "main"]).await;
        git_fixture(
            &repository,
            &["config", "user.email", "tau@example.invalid"],
        )
        .await;
        git_fixture(&repository, &["config", "user.name", "Tau Test"]).await;
        ::tokio::fs::write(repository.join("README"), b"fixture")
            .await
            .unwrap();
        git_fixture(&repository, &["add", "README"]).await;
        git_fixture(&repository, &["commit", "-m", "fixture"]).await;

        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let config = MasterConfig::new(1)
            .unwrap()
            .with_model_timeout(Duration::from_secs(1))
            .unwrap();
        let command = format!("sleep 300 & echo $! > {} ; wait", pid_file.display());
        let endpoint =
            MasterEndpoint::new(service.clone(), Arc::new(TimeoutToolProvider { command }))
                .unwrap()
                .with_config(config)
                .with_local_execution("main", repository, worktrees.clone(), blobs, 1)
                .unwrap();
        let request_id = RequestId::new().unwrap();
        let error = endpoint
            .handle_command(
                Command::AppendMessage {
                    request_id: request_id.into_uuid(),
                    session_id: session_id.into_uuid(),
                    content: "run the fixture command".into(),
                },
                &test_peer_identity(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Model, "{error:?}");
        let pid = ::tokio::fs::read_to_string(&pid_file)
            .await
            .expect("tool descendant PID is recorded")
            .trim()
            .parse::<u32>()
            .expect("tool descendant PID parses");
        let status = std::fs::read_to_string(format!("/proc/{pid}/stat"));
        if let Ok(status) = status {
            assert_eq!(
                status.split_whitespace().nth(2),
                Some("Z"),
                "cancelled tool descendant must not remain running"
            );
        }
        assert!(
            !::tokio::fs::try_exists(worktrees.join("tool-timeout-call"))
                .await
                .unwrap(),
            "cancelled tool worktree must be removed"
        );
        assert!(
            service
                .assistant_response(session_id, request_id)
                .await
                .unwrap()
                .is_none(),
            "cancelled tool execution must not persist an assistant response"
        );
        drop(endpoint);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oversized_wire_text_maps_to_resource_limit_before_endpoint_dispatch() {
        let frame = append_frame(
            RequestId::new().unwrap(),
            SessionId::new().unwrap(),
            &"x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1),
        );
        let codec = JsonCodec::default();
        let plaintext = codec.encode(&frame).unwrap();

        let IncomingFrame::TextResourceLimit(error) =
            decode_incoming_frame(&codec, &plaintext).unwrap()
        else {
            panic!("expected oversized text to stop before frame dispatch");
        };
        assert_eq!(error.code, WireErrorCode::ResourceLimit);
        assert_eq!(error.message, "text resource exceeds protocol limit");
    }

    #[test]
    fn outbound_resource_failures_map_to_a_stable_wire_error() {
        let codec = JsonCodec::default();
        let oversized_text = Frame::new(Message::Error {
            request_id: None,
            error: WireError::new(
                WireErrorCode::Internal,
                "x".repeat(protocol::MAX_TEXT_RESOURCE_BYTES + 1),
            ),
        });
        let error = encode_outbound_frame(&codec, &oversized_text).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Resource);
        assert_eq!(wire_error(&error).code, WireErrorCode::ResourceLimit);

        let oversized_plaintext = Frame::new(Message::Error {
            request_id: None,
            error: WireError::new(
                WireErrorCode::Internal,
                "x".repeat(secure_channel::MAX_PLAINTEXT_SIZE),
            ),
        });
        let error = encode_outbound_frame(&codec, &oversized_plaintext).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Resource);
        assert_eq!(wire_error(&error).code, WireErrorCode::ResourceLimit);
    }

    #[::tokio::test]
    async fn same_request_replay_returns_durable_response_without_provider_recall() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("world".to_owned()),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;
        let command = append_frame(request_id, session_id, "hello");

        let first = roundtrip_until(&mut transport, &mut channel, &codec, &command, deadline).await;
        let second =
            roundtrip_until(&mut transport, &mut channel, &codec, &command, deadline).await;
        let Message::ChatResponse(first) = first.message else {
            panic!("expected first chat response");
        };
        let Message::ChatResponse(second) = second.message else {
            panic!("expected replay chat response");
        };
        assert_eq!(first, second);
        assert_eq!(
            verification_service.events(session_id).await.unwrap().len(),
            3
        );
        assert_eq!(calls.lock().unwrap().len(), 1);

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn concurrent_duplicate_messages_share_one_provider_completion() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(RecordingProvider {
                calls: Arc::clone(&calls),
                result: ProviderResult::Success("world".to_owned()),
            }),
        )
        .unwrap();
        let command = Command::AppendMessage {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            content: "hello".to_owned(),
        };
        let peer = test_peer_identity();
        let second_endpoint = endpoint.clone();
        let (first, second) = ::tokio::join!(
            endpoint.handle_command(command.clone(), &peer),
            second_endpoint.handle_command(command, &peer),
        );
        assert_eq!(first.unwrap(), second.unwrap());
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(
            verification_service.events(session_id).await.unwrap().len(),
            3
        );
    }

    #[::tokio::test]
    async fn provider_success_then_persist_failure_is_recoverable_but_may_recall_provider() {
        let session_id = SessionId::new().unwrap();
        let inner = session_sqlite::SqliteSessionRepository::connect("sqlite::memory:")
            .await
            .unwrap();
        let verification = inner.clone();
        let service = MasterService::new(FailNextAssistantRepository {
            inner,
            fail_next: Arc::new(AtomicBool::new(true)),
            fail_next_execution: Arc::new(AtomicBool::new(false)),
        });
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let request_id = RequestId::new().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(RecordingProvider {
                calls: Arc::clone(&calls),
                result: ProviderResult::Success("world".to_owned()),
            }),
        )
        .unwrap();
        let command = Command::AppendMessage {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            content: "hello".to_owned(),
        };
        let peer = test_peer_identity();

        let error = endpoint
            .handle_command(command.clone(), &peer)
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Service);
        assert_eq!(
            verification
                .load_session(session_id)
                .await
                .unwrap()
                .unwrap()
                .events()
                .len(),
            2
        );

        let recovered = endpoint
            .handle_command(command.clone(), &peer)
            .await
            .unwrap();
        assert!(matches!(recovered.message, Message::ChatResponse(_)));
        assert_eq!(calls.lock().unwrap().len(), 2);
        assert_eq!(
            verification
                .load_session(session_id)
                .await
                .unwrap()
                .unwrap()
                .events()
                .len(),
            3
        );

        endpoint.handle_command(command, &peer).await.unwrap();
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    #[::tokio::test]
    async fn invalid_provider_response_is_safe_and_correlated() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let request_id = RequestId::new().unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Failure {
                kind: agent::ErrorKind::InvalidResponse,
                message: "oversized provider response sentinel".to_owned(),
            },
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hello"),
            deadline,
        )
        .await;
        let Message::Error {
            request_id: response_id,
            error,
        } = response.message
        else {
            panic!("expected invalid provider response error");
        };
        assert_eq!(response_id, Some(request_id.into_uuid()));
        assert_eq!(error.code, WireErrorCode::Internal);
        assert_eq!(error.message, "model request failed");
        assert!(!error.message.contains("oversized"));

        transport.close_until(deadline).await.unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn idle_accept_timeout_does_not_stop_the_endpoint() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let config = MasterConfig::new(4)
            .unwrap()
            .with_io_timeout(Duration::from_millis(20))
            .unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider))
            .unwrap()
            .with_config(config);
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
            drop(shutdown_receiver.await);
        }));
        let deadline = fixture_deadline();

        ::tokio::time::sleep(Duration::from_millis(80)).await;
        let (mut transport, _, _) = connect_test_client_until(address, deadline).await;
        transport.close_until(deadline).await.unwrap();
        shutdown_sender.send(()).unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn expected_peer_fault_does_not_stop_other_clients() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("survived".to_owned()),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
            drop(shutdown_receiver.await);
        }));
        let deadline = fixture_deadline();

        let (mut invalid_transport, _, _) = connect_test_client_until(address, deadline).await;
        invalid_transport
            .send_until(vec![0_u8].into(), deadline)
            .await
            .unwrap();
        drop(invalid_transport);

        let (mut valid_transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;
        let response = roundtrip_until(
            &mut valid_transport,
            &mut channel,
            &codec,
            &append_frame(RequestId::new().unwrap(), session_id, "still serving"),
            deadline,
        )
        .await;
        assert!(matches!(response.message, Message::ChatResponse(_)));

        valid_transport.close_until(deadline).await.unwrap();
        shutdown_sender.send(()).unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn unexpected_handler_cancellation_is_supervised_as_fatal() {
        let task = ::tokio::spawn(std::future::pending::<Result<(), Error>>());
        task.abort();
        let result = supervised_handler_result(task.await);
        assert!(matches!(result, Err(error) if error.kind() == ErrorKind::Lifecycle));
    }

    #[::tokio::test]
    async fn timed_out_handler_cleanup_failure_is_supervised() {
        while take_process_supervisor_error().unwrap().is_some() {}
        let root = std::env::temp_dir().join(format!(
            "tau-handler-supervisor-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let service = open_master("sqlite::memory:").await.unwrap();
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(RecordingProvider {
                calls: Arc::new(Mutex::new(Vec::new())),
                result: ProviderResult::Success("unused".to_owned()),
            }),
        )
        .unwrap()
        .with_local_execution(
            "main",
            root.join("repository"),
            root.join("worktrees"),
            root.join("blobs"),
            1,
        )
        .unwrap();
        let execution = endpoint.execution.clone().unwrap();
        let cancellation = Cancellation::default();
        let _registration = execution
            .install_execution_cancellation("supervisor-test".to_owned(), cancellation.clone())
            .unwrap();
        let mut owner = HandlerTaskOwner::new(Some(execution));
        owner.handlers.spawn(async move {
            while !cancellation.is_cancelled() {
                ::tokio::task::yield_now().await;
            }
            Err(master_err!(Lifecycle, "injected handler cleanup failure"))
        });
        let drain = drain_handlers(&mut owner.handlers, Duration::from_nanos(1)).await;
        assert!(drain.timed_out);
        drop(owner);

        let error = ::tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Some(error) = take_process_supervisor_error().unwrap() {
                    break error;
                }
                ::tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("cleanup supervisor should report the handler failure");
        assert_eq!(error.kind(), ErrorKind::Lifecycle);
        assert_eq!(error.message(), "injected handler cleanup failure");
    }

    #[::tokio::test]
    async fn owned_blocking_tasks_are_joined_during_drain() {
        let owner = BlockingTaskOwner::new();
        let completed = Arc::new(AtomicBool::new(false));
        let task_completed = Arc::clone(&completed);
        let task = ::tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(20));
            task_completed.store(true, Ordering::SeqCst);
        });
        owner.track(task).unwrap();
        assert!(owner.drain(Duration::from_secs(1)).await.is_none());
        assert!(completed.load(Ordering::SeqCst));
    }

    #[::tokio::test]
    async fn successful_owned_profile_tasks_do_not_accumulate_handles() {
        let owner = MasterTaskOwner::new();
        for value in 0..8 {
            assert_eq!(
                run_owned_profile_task(&owner, move || Ok(value))
                    .await
                    .unwrap(),
                value
            );
            assert_eq!(owner.blocking_tasks.task_count(), 0);
        }
    }

    #[::tokio::test]
    async fn cancelled_owned_profile_task_remains_owned_for_drain() {
        let owner = MasterTaskOwner::new();
        let task_owner = owner.clone();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let task_barrier = Arc::clone(&barrier);
        let (started_sender, started_receiver) = ::tokio::sync::oneshot::channel();
        let waiter = ::tokio::spawn(async move {
            run_owned_profile_task(&task_owner, move || {
                let _send_result = started_sender.send(());
                task_barrier.wait();
                Ok(())
            })
            .await
        });
        started_receiver.await.unwrap();
        waiter.abort();
        let join = waiter.await;
        assert!(matches!(join, Err(error) if error.is_cancelled()));
        assert_eq!(owner.blocking_tasks.task_count(), 1);
        barrier.wait();
        owner.drain(Duration::from_secs(1)).await.unwrap();
        assert_eq!(owner.blocking_tasks.task_count(), 0);
    }

    #[::tokio::test]
    async fn blocking_task_drain_reports_first_failure_and_joins_remaining_tasks() {
        let owner = BlockingTaskOwner::new();
        let completed = Arc::new(AtomicBool::new(false));
        let task_completed = Arc::clone(&completed);
        let completing = ::tokio::task::spawn_blocking(move || {
            task_completed.store(true, Ordering::SeqCst);
        });
        let panicking = ::tokio::task::spawn_blocking(|| {
            panic!("blocking task failure fixture");
        });
        owner.track(completing).unwrap();
        owner.track(panicking).unwrap();

        let error = owner
            .drain(Duration::from_secs(1))
            .await
            .expect("panicking blocking task should be reported");
        assert_eq!(error.kind(), ErrorKind::Lifecycle);
        assert!(completed.load(Ordering::SeqCst));
        assert!(owner.drain(Duration::from_secs(1)).await.is_none());
    }

    #[::tokio::test]
    async fn poisoned_blocking_registry_retains_task_for_drain() {
        let owner = Arc::new(BlockingTaskOwner::new());
        let poisoned_owner = Arc::clone(&owner);
        let _panic = std::thread::spawn(move || {
            let _guard = poisoned_owner.tasks.lock().unwrap();
            panic!("poison blocking task registry fixture");
        })
        .join();
        let completed = Arc::new(AtomicBool::new(false));
        let task_completed = Arc::clone(&completed);
        let task = ::tokio::task::spawn_blocking(move || {
            task_completed.store(true, Ordering::SeqCst);
        });

        let error = owner.track(task).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Lifecycle);
        assert!(owner.drain(Duration::from_secs(1)).await.is_some());
        assert!(completed.load(Ordering::SeqCst));
    }

    #[::tokio::test]
    async fn blocking_task_timeout_retains_handles_for_follow_up_drain() {
        let owner = BlockingTaskOwner::new();
        let completed = Arc::new(AtomicBool::new(false));
        let task_completed = Arc::clone(&completed);
        let task = ::tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(100));
            task_completed.store(true, Ordering::SeqCst);
        });
        owner.track(task).unwrap();

        let error = owner
            .drain(Duration::from_millis(10))
            .await
            .expect("short blocking drain should time out");
        assert_eq!(error.kind(), ErrorKind::Lifecycle);
        assert!(!completed.load(Ordering::SeqCst));
        assert!(owner.drain(Duration::from_secs(1)).await.is_none());
        assert!(completed.load(Ordering::SeqCst));
    }

    #[::tokio::test]
    async fn security_drain_returns_at_its_finite_deadline() {
        let security = SecurityState::development().unwrap();
        let completed = Arc::new(AtomicBool::new(false));
        let task_completed = Arc::clone(&completed);
        let task = ::tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(150));
            task_completed.store(true, Ordering::SeqCst);
        });
        security.task_owner.blocking_tasks.track(task).unwrap();

        let started = Instant::now();
        let error = security
            .drain_blocking_tasks(Duration::from_millis(10))
            .await
            .expect("finite security drain should report its timeout");
        assert_eq!(error.kind(), ErrorKind::Lifecycle);
        assert!(started.elapsed() < Duration::from_millis(100));
        assert!(!completed.load(Ordering::SeqCst));

        security
            .task_owner
            .drain(Duration::from_secs(1))
            .await
            .unwrap();
        assert!(completed.load(Ordering::SeqCst));
    }

    #[::tokio::test]
    async fn blocking_task_failure_after_timeout_remains_observable() {
        let owner = BlockingTaskOwner::new();
        let task = ::tokio::task::spawn_blocking(|| {
            std::thread::sleep(Duration::from_millis(40));
            panic!("blocking task failure after timeout fixture");
        });
        owner.track(task).unwrap();

        let timeout_error = owner
            .drain(Duration::from_millis(5))
            .await
            .expect("short blocking drain should time out");
        assert_eq!(timeout_error.kind(), ErrorKind::Lifecycle);
        ::tokio::time::sleep(Duration::from_millis(60)).await;

        let failure = owner
            .drain(Duration::from_secs(1))
            .await
            .expect("follow-up drain should report the task failure");
        assert_eq!(failure.kind(), ErrorKind::Lifecycle);
    }

    #[::tokio::test]
    async fn dropped_owner_reports_blocking_failure_to_process_supervisor() {
        let owner = MasterTaskOwner::new();
        let task = ::tokio::task::spawn_blocking(|| {
            panic!("process supervisor failure fixture");
        });
        owner.blocking_tasks.track(task).unwrap();
        drop(owner);

        let error = ::tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Some(error) = take_process_supervisor_error().unwrap() {
                    break error;
                }
                ::tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("process supervisor should report the blocking failure");
        assert_eq!(error.kind(), ErrorKind::Lifecycle);
    }

    #[::tokio::test]
    async fn dropped_owner_transfers_blocking_join_to_process_supervisor() {
        let completed = Arc::new(AtomicBool::new(false));
        let task_completed = Arc::clone(&completed);
        let owner = MasterTaskOwner::new();
        let task = ::tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(40));
            task_completed.store(true, Ordering::SeqCst);
        });
        owner.blocking_tasks.track(task).unwrap();
        drop(owner);

        ::tokio::time::timeout(Duration::from_secs(1), async {
            while !completed.load(Ordering::SeqCst) {
                ::tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("process supervisor should drain a cancelled owner");
        assert!(completed.load(Ordering::SeqCst));
    }

    #[::tokio::test]
    async fn shutdown_cancels_stalled_handshake() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("world".to_owned()),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
            drop(shutdown_receiver.await);
        }));
        let deadline = fixture_deadline();
        let transport = ClientTransport::connect_until(&format!("ws://{address}"), deadline)
            .await
            .unwrap();
        shutdown_sender.send(()).unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
        drop(transport);
    }

    #[::tokio::test]
    async fn shutdown_cancels_pending_provider() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new().unwrap();
        let state = Arc::new(PendingState {
            started: ::tokio::sync::Notify::new(),
            dropped: AtomicBool::new(false),
        });
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(PendingProvider {
                state: Arc::clone(&state),
            }),
        )
        .unwrap();
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
            drop(shutdown_receiver.await);
        }));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;
        transport
            .send_until(
                channel
                    .encrypt(
                        &codec
                            .encode(&append_frame(request_id, session_id, "hello"))
                            .unwrap(),
                    )
                    .unwrap()
                    .into(),
                deadline,
            )
            .await
            .unwrap();
        state.started.notified().await;
        shutdown_sender.send(()).unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
        assert!(state.dropped.load(Ordering::SeqCst));
        let events = verification_service.events(session_id).await.unwrap();
        assert_eq!(events.len(), 2);
        assert!(!events.iter().any(|event| matches!(
            event.payload(),
            event_log::EventPayload::AssistantResponse(response)
                if response.request_id() == request_id
        )));
        drop(transport);
    }

    #[::tokio::test]
    async fn cancelled_serving_future_supervises_pending_handler() {
        let session_id = SessionId::new().unwrap();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new().unwrap(), Timestamp::now_utc())
            .await
            .unwrap();
        let state = Arc::new(PendingState {
            started: ::tokio::sync::Notify::new(),
            dropped: AtomicBool::new(false),
        });
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(PendingProvider {
                state: Arc::clone(&state),
            }),
        )
        .unwrap();
        let server_task =
            ::tokio::spawn(endpoint.serve_with_shutdown(server, std::future::pending::<()>()));
        let deadline = fixture_deadline();
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;
        transport
            .send_until(
                channel
                    .encrypt(
                        &codec
                            .encode(&append_frame(
                                RequestId::new().unwrap(),
                                session_id,
                                "hello",
                            ))
                            .unwrap(),
                    )
                    .unwrap()
                    .into(),
                deadline,
            )
            .await
            .unwrap();
        state.started.notified().await;
        server_task.abort();
        let join_result = join_fixture(server_task, deadline).await;
        assert!(matches!(join_result, Err(error) if error.is_cancelled()));

        ::tokio::time::timeout(Duration::from_secs(1), async {
            while !state.dropped.load(Ordering::SeqCst) {
                ::tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("cancelled serving should supervise handler cleanup");
        drop(transport);
    }

    async fn queue_test_endpoint() -> (MasterEndpoint<SqliteSessionRepository>, PeerIdentity) {
        let service = open_master("sqlite::memory:").await.unwrap();
        let queue_repository = service.repository();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider))
            .unwrap()
            .with_queue_repository(queue_repository);
        (endpoint, test_peer_identity())
    }

    async fn create_test_session(
        endpoint: &MasterEndpoint<SqliteSessionRepository>,
        peer: &PeerIdentity,
    ) -> id_base::Id {
        let response = endpoint
            .handle_command(
                Command::CreateSession {
                    request_id: RequestId::new().unwrap().into_uuid(),
                },
                peer,
            )
            .await
            .unwrap();
        let Message::CommandEvent(created) = response.message else {
            panic!("expected correlated create-session event");
        };
        created.session_id
    }

    #[::tokio::test]
    async fn trusted_peer_lists_an_empty_queue() {
        let (endpoint, peer) = queue_test_endpoint().await;
        let request_id = RequestId::new().unwrap().into_uuid();
        let response = endpoint
            .handle_command(
                Command::ListQueue {
                    request_id,
                    after: None,
                    page_items: 10,
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::QueueSnapshot(snapshot) = response.message else {
            panic!("expected queue snapshot: {:?}", response.message);
        };
        assert_eq!(snapshot.request_id, request_id);
        assert!(snapshot.items.is_empty());
        assert_eq!(snapshot.queue_revision, 1);
        assert!(!snapshot.has_more);
    }

    #[::tokio::test]
    async fn trusted_peer_enqueue_message_is_accepted_without_waiting_for_provider() {
        let (endpoint, peer) = queue_test_endpoint().await;
        let session_id = create_test_session(&endpoint, &peer).await;
        let request_id = RequestId::new().unwrap().into_uuid();

        let response = endpoint
            .handle_command(
                Command::EnqueueMessage {
                    request_id,
                    session_id,
                    content: "queued".to_owned(),
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::QueueAccepted(accepted) = response.message else {
            panic!("expected queue accepted response");
        };
        assert_eq!(accepted.request_id, Some(request_id));
        assert!(!accepted.replayed);
        assert_eq!(accepted.item.state, protocol::WireQueueItemState::Queued);

        let replay = endpoint
            .handle_command(
                Command::EnqueueMessage {
                    request_id,
                    session_id,
                    content: "queued".to_owned(),
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::QueueAccepted(replayed) = replay.message else {
            panic!("expected replayed queue accepted response");
        };
        assert!(replayed.replayed);
        assert_eq!(replayed.item.item_id, accepted.item.item_id);
    }

    #[::tokio::test]
    async fn claimed_message_is_completed_by_the_queue_worker() {
        let (endpoint, peer) = queue_test_endpoint().await;
        let session_id = create_test_session(&endpoint, &peer).await;
        endpoint
            .handle_command(
                Command::EnqueueMessage {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    session_id,
                    content: "queued work".to_owned(),
                },
                &peer,
            )
            .await
            .unwrap();
        let now = Timestamp::now_utc();
        let claim = endpoint
            .queue
            .claim_next(
                session::QueueWorkerId::new("test-worker").unwrap(),
                Timestamp::from_unix_timestamp(now.unix_timestamp() + 60).unwrap(),
            )
            .await
            .unwrap()
            .expect("enqueued work must be claimable");
        let (_shutdown_sender, mut shutdown) = ::tokio::sync::watch::channel(false);
        endpoint
            .execute_queue_claim(&claim, &mut shutdown)
            .await
            .unwrap();

        let page = endpoint.queue.list(None, 10).await.unwrap();
        assert_eq!(page.items().len(), 1);
        let item = page
            .items()
            .first()
            .expect("completed queue item must be listed");
        assert_eq!(item.state(), session::QueueItemState::Succeeded);
        assert!(item.terminal_event_sequence().is_some());
    }

    #[::tokio::test]
    async fn queued_message_generation_receives_prior_bounded_history() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let queue_repository = service.repository();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(RecordingProvider {
                calls: Arc::clone(&calls),
                result: ProviderResult::Success("assistant reply".to_owned()),
            }),
        )
        .unwrap()
        .with_queue_repository(queue_repository);
        let peer = test_peer_identity();
        let session_id = create_test_session(&endpoint, &peer).await;

        for content in ["first request", "second request"] {
            endpoint
                .handle_command(
                    Command::EnqueueMessage {
                        request_id: RequestId::new().unwrap().into_uuid(),
                        session_id,
                        content: content.to_owned(),
                    },
                    &peer,
                )
                .await
                .unwrap();
            let now = Timestamp::now_utc();
            let claim = endpoint
                .queue
                .claim_next(
                    session::QueueWorkerId::new(format!("history-{content}")).unwrap(),
                    Timestamp::from_unix_timestamp(now.unix_timestamp() + 60).unwrap(),
                )
                .await
                .unwrap()
                .expect("queued message must be claimable");
            let (_shutdown_sender, mut shutdown) = ::tokio::sync::watch::channel(false);
            endpoint
                .execute_queue_claim(&claim, &mut shutdown)
                .await
                .unwrap();
        }

        let calls = calls.lock().unwrap();
        let (_request_id, content, history) = calls.last().unwrap();
        assert_eq!(content, "second request");
        assert_eq!(
            history,
            &vec![
                (ChatRole::User, "first request".to_owned()),
                (ChatRole::Assistant, "assistant reply".to_owned()),
            ]
        );
    }

    #[::tokio::test]
    async fn queue_changes_are_broadcast_to_connected_subscribers() {
        let (endpoint, peer) = queue_test_endpoint().await;
        let session_id = create_test_session(&endpoint, &peer).await;
        let mut subscriber = endpoint.subscribe_queue_changes(&peer).unwrap();

        endpoint
            .handle_command(
                Command::EnqueueMessage {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    session_id,
                    content: "notify collaborators".to_owned(),
                },
                &peer,
            )
            .await
            .unwrap();

        let notification = ::tokio::time::timeout(Duration::from_secs(1), subscriber.recv())
            .await
            .expect("queue notification must be bounded")
            .expect("registered subscriber must remain connected");
        let Message::QueueChanged(change) = notification else {
            panic!("expected unsolicited queue change: {notification:?}");
        };
        assert!(change.request_id.is_none());
        assert_eq!(change.item.state, protocol::WireQueueItemState::Queued);
        assert_eq!(change.sequence, change.item.queue_revision - 1);
    }

    #[::tokio::test]
    async fn authenticated_clients_accept_fifo_work_while_the_head_model_call_is_blocked() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let queue_repository = service.repository();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(::tokio::sync::Notify::new());
        let released = Arc::new(AtomicBool::new(false));
        let release = Arc::new(::tokio::sync::Notify::new());
        let provider = GatedRecordingProvider {
            calls: Arc::clone(&calls),
            started: Arc::clone(&started),
            released: Arc::clone(&released),
            release: Arc::clone(&release),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider))
            .unwrap()
            .with_queue_repository(queue_repository);
        let first_peer = test_peer_identity();
        let second_peer = test_peer_identity();
        let session_id = create_test_session(&endpoint, &first_peer).await;
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::watch::channel(false);
        let worker_endpoint = endpoint.clone();
        let worker =
            ::tokio::spawn(
                async move { worker_endpoint.run_queue_worker(shutdown_receiver).await },
            );

        let first_request = RequestId::new().unwrap();
        let first = endpoint
            .handle_command(
                Command::AppendMessage {
                    request_id: first_request.into_uuid(),
                    session_id,
                    content: "first".to_owned(),
                },
                &first_peer,
            )
            .await
            .unwrap();
        let Message::QueueAccepted(first_accepted) = first.message else {
            panic!("a queued message must acknowledge immediately");
        };
        assert_eq!(
            first_accepted.item.state,
            protocol::WireQueueItemState::Queued
        );
        ::tokio::time::timeout(FIXTURE_TIMEOUT, started.notified())
            .await
            .expect("head queue item should enter the provider within the fixture deadline");

        let second_request = RequestId::new().unwrap();
        let second = endpoint
            .handle_command(
                Command::AppendMessage {
                    request_id: second_request.into_uuid(),
                    session_id,
                    content: "second".to_owned(),
                },
                &second_peer,
            )
            .await
            .unwrap();
        let Message::QueueAccepted(second_accepted) = second.message else {
            panic!("a queued message must acknowledge immediately");
        };
        assert_eq!(
            second_accepted.item.state,
            protocol::WireQueueItemState::Queued
        );
        assert_eq!(
            calls.lock().unwrap().len(),
            1,
            "only the FIFO head may execute"
        );

        released.store(true, Ordering::SeqCst);
        release.notify_waiters();
        let mut finished = false;
        for _ in 0..100 {
            let page = endpoint.queue.list(None, 10).await.unwrap();
            if page.items().len() == 2
                && page
                    .items()
                    .iter()
                    .all(|item| item.state() == session::QueueItemState::Succeeded)
            {
                finished = true;
                break;
            }
            ::tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            finished,
            "both accepted items should complete after releasing the head"
        );
        let observed: Vec<_> = calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_request_id, content, _history)| content.clone())
            .collect();
        assert_eq!(observed, ["first", "second"]);

        shutdown_sender.send(true).unwrap();
        ::tokio::time::timeout(FIXTURE_TIMEOUT, worker)
            .await
            .expect("queue worker should drain within the fixture deadline")
            .unwrap()
            .unwrap();
    }

    #[::tokio::test]
    async fn restart_recovery_keeps_a_possibly_run_execution_unknown_and_idempotent() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let queue_repository = service.repository();
        let endpoint = MasterEndpoint::new(
            service.clone(),
            Arc::new(RecordingProvider {
                calls: Arc::new(Mutex::new(Vec::new())),
                result: ProviderResult::Success("unused".to_owned()),
            }),
        )
        .unwrap()
        .with_queue_repository(queue_repository);
        let peer = test_peer_identity();
        let session_id = create_test_session(&endpoint, &peer).await;
        let request_id = RequestId::new().unwrap().into_uuid();
        let command = Command::EnqueueExecute {
            request_id,
            session_id,
            workspace: "workspace".to_owned(),
            revision: "HEAD".to_owned(),
            program: "true".to_owned(),
            arguments: Vec::new(),
            directory: None,
            environment: BTreeMap::new(),
            timeout_ms: 1_000,
            output_limit: 1_024,
        };
        let first = endpoint
            .handle_command(command.clone(), &peer)
            .await
            .unwrap();
        let Message::QueueAccepted(first) = first.message else {
            panic!("queued execution must acknowledge immediately");
        };
        let replay = endpoint.handle_command(command, &peer).await.unwrap();
        let Message::QueueAccepted(replay) = replay.message else {
            panic!("duplicate queued execution must replay its item");
        };
        assert!(replay.replayed);
        assert_eq!(replay.item.item_id, first.item.item_id);
        assert_eq!(
            endpoint.queue.list(None, 10).await.unwrap().items().len(),
            1
        );

        let now = Timestamp::now_utc();
        let claim = endpoint
            .queue
            .claim_next(
                session::QueueWorkerId::new("recovery-test").unwrap(),
                Timestamp::from_unix_timestamp(now.unix_timestamp() + 1).unwrap(),
            )
            .await
            .unwrap()
            .expect("accepted execution must be claimable");
        assert_eq!(claim.item().summary().id().into_uuid(), first.item.item_id);

        // A fresh endpoint models process restart. The expired direct
        // execution is deliberately never handed to a new executor: its
        // external effect may already have happened before the crash.
        let restarted_repository = service.repository();
        let restarted = MasterEndpoint::new(
            service,
            Arc::new(RecordingProvider {
                calls: Arc::new(Mutex::new(Vec::new())),
                result: ProviderResult::Success("unused".to_owned()),
            }),
        )
        .unwrap()
        .with_queue_repository(restarted_repository);
        let changes = restarted
            .queue
            .recover_expired_claims(
                Timestamp::from_unix_timestamp(now.unix_timestamp() + 2).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(
            changes
                .first()
                .expect("recovery should report the claimed execution")
                .item()
                .state(),
            session::QueueItemState::Unknown,
            "a possibly-run execution must not be retried after restart"
        );
        assert!(
            restarted
                .queue
                .claim_next(
                    session::QueueWorkerId::new("must-not-rerun").unwrap(),
                    Timestamp::from_unix_timestamp(now.unix_timestamp() + 60).unwrap(),
                )
                .await
                .unwrap()
                .is_none(),
            "unknown execution is terminal and cannot be claimed again"
        );
    }

    #[::tokio::test]
    async fn trusted_peer_moves_replaces_and_cancels_seeded_queue_items() {
        let (endpoint, peer) = queue_test_endpoint().await;
        let session_id = create_test_session(&endpoint, &peer).await;

        let first = endpoint
            .queue
            .enqueue_message(
                SessionId::from_uuid(session_id),
                RequestId::new().unwrap(),
                id_base::CommandIdentity::from_bytes([1; 32]),
                Timestamp::now_utc(),
                "first",
            )
            .await
            .unwrap();
        let second = endpoint
            .queue
            .enqueue_message(
                SessionId::from_uuid(session_id),
                RequestId::new().unwrap(),
                id_base::CommandIdentity::from_bytes([2; 32]),
                Timestamp::now_utc(),
                "second",
            )
            .await
            .unwrap();

        let response = endpoint
            .handle_command(
                Command::ListQueue {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    after: None,
                    page_items: 10,
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::QueueSnapshot(snapshot) = response.message else {
            panic!("expected queue snapshot: {:?}", response.message);
        };
        assert_eq!(snapshot.items.len(), 2);
        let [first_item, second_item] = <[_; 2]>::try_from(snapshot.items).unwrap();
        assert_eq!(first_item.item_id, first.item().summary().id().into_uuid());
        assert_eq!(
            second_item.item_id,
            second.item().summary().id().into_uuid()
        );

        // Move the second item ahead of the first.
        let move_request_id = RequestId::new().unwrap().into_uuid();
        let response = endpoint
            .handle_command(
                Command::MoveQueueItem {
                    request_id: move_request_id,
                    item_id: second_item.item_id,
                    expected_queue_revision: second_item.queue_revision,
                    expected_item_revision: second_item.item_revision,
                    position: 1,
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::QueueChanged(moved) = response.message else {
            panic!("expected queue changed: {:?}", response.message);
        };
        assert_eq!(moved.request_id, Some(move_request_id));
        assert_eq!(moved.item.item_id, second_item.item_id);
        assert_eq!(moved.item.position, 1);
        assert_eq!(moved.item.item_revision, second_item.item_revision + 1);
        assert!(moved.item.queue_revision > second_item.queue_revision);

        // Replace the first item's payload.
        let response = endpoint
            .handle_command(
                Command::ReplaceQueueItem {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    item_id: first_item.item_id,
                    expected_queue_revision: moved.item.queue_revision,
                    expected_item_revision: first_item.item_revision,
                    payload: protocol::WireQueueItemPayload::Message {
                        content: "replaced".to_owned(),
                    },
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::QueueChanged(replaced) = response.message else {
            panic!("expected queue changed: {:?}", response.message);
        };
        assert_eq!(replaced.item.item_id, first_item.item_id);
        assert_eq!(replaced.item.state, protocol::WireQueueItemState::Queued);
        assert_eq!(replaced.item.item_revision, first_item.item_revision + 1);

        // Cancel the replaced item.
        let response = endpoint
            .handle_command(
                Command::CancelQueueItem {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    item_id: first_item.item_id,
                    expected_queue_revision: replaced.item.queue_revision,
                    expected_item_revision: replaced.item.item_revision,
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::QueueChanged(cancelled) = response.message else {
            panic!("expected queue changed: {:?}", response.message);
        };
        assert_eq!(
            cancelled.item.state,
            protocol::WireQueueItemState::Cancelled
        );
    }

    #[::tokio::test]
    async fn queue_edit_rejects_a_stale_revision_over_the_wire() {
        let (endpoint, peer) = queue_test_endpoint().await;
        let session_id = create_test_session(&endpoint, &peer).await;
        let enqueued = endpoint
            .queue
            .enqueue_message(
                SessionId::from_uuid(session_id),
                RequestId::new().unwrap(),
                id_base::CommandIdentity::from_bytes([3; 32]),
                Timestamp::now_utc(),
                "hello",
            )
            .await
            .unwrap();
        let summary = enqueued.item().summary();
        let item_id = summary.id().into_uuid();
        let stale_queue_revision = summary.queue_revision().value();
        let stale_item_revision = summary.item_revision().value();

        // The first move succeeds and advances both revisions.
        endpoint
            .handle_command(
                Command::MoveQueueItem {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    item_id,
                    expected_queue_revision: stale_queue_revision,
                    expected_item_revision: stale_item_revision,
                    position: 5,
                },
                &peer,
            )
            .await
            .unwrap();

        // Retrying against the now-stale revisions is rejected.
        let error = endpoint
            .handle_command(
                Command::CancelQueueItem {
                    request_id: RequestId::new().unwrap().into_uuid(),
                    item_id,
                    expected_queue_revision: stale_queue_revision,
                    expected_item_revision: stale_item_revision,
                },
                &peer,
            )
            .await
            .unwrap_err();
        assert_eq!(wire_error(&error).code, WireErrorCode::Conflict);
    }

    /// End-to-end smoke test: a real master (real transport, real queue
    /// worker loop) driven by two independent client connections over the
    /// wire protocol, editing the same queue concurrently.
    #[::tokio::test]
    async fn concurrent_clients_edit_the_queue_while_the_real_worker_drains_it() {
        fn enqueue_frame(session_id: id_base::Id, content: &str) -> Frame {
            Frame::new(Message::Command(Command::EnqueueMessage {
                request_id: RequestId::new().unwrap().into_uuid(),
                session_id,
                content: content.to_owned(),
            }))
        }

        fn queue_item(
            snapshot: &protocol::QueueSnapshotResponse,
            item_id: id_base::Id,
        ) -> protocol::WireQueueItemSummary {
            snapshot
                .items
                .iter()
                .find(|item| item.item_id == item_id)
                .cloned()
                .expect("queue snapshot must contain the requested item")
        }

        let service = open_master("sqlite::memory:").await.unwrap();
        let queue_repository = service.repository();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(::tokio::sync::Notify::new());
        let released = Arc::new(AtomicBool::new(false));
        let release = Arc::new(::tokio::sync::Notify::new());
        let provider = GatedRecordingProvider {
            calls: Arc::clone(&calls),
            started: Arc::clone(&started),
            released: Arc::clone(&released),
            release: Arc::clone(&release),
        };
        let endpoint = MasterEndpoint::new(service, Arc::new(provider))
            .unwrap()
            .with_queue_repository(queue_repository);

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        // `serve_with_shutdown` spawns the real queue worker loop and accepts
        // real client connections, unlike calling `claim_next`/
        // `execute_queue_claim` directly at the service layer.
        let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
            drop(shutdown_receiver.await);
        }));

        let deadline = fixture_deadline();
        let (mut client_a, mut channel_a, codec_a) =
            connect_test_client_until(address, deadline).await;
        let (mut client_b, mut channel_b, codec_b) =
            connect_test_client_until(address, deadline).await;

        // Client A creates the session both clients enqueue work against.
        let created = roundtrip_skipping_notifications(
            &mut client_a,
            &mut channel_a,
            &codec_a,
            &Frame::new(Message::Command(Command::CreateSession {
                request_id: RequestId::new().unwrap().into_uuid(),
            })),
            deadline,
        )
        .await;
        let Message::CommandEvent(created) = created.message else {
            panic!(
                "expected correlated create-session event: {:?}",
                created.message
            );
        };
        let session_id = created.session_id;

        // Interleave enqueues from both clients rather than batching one
        // client's edits before the other's.
        let accepted_alpha = roundtrip_skipping_notifications(
            &mut client_a,
            &mut channel_a,
            &codec_a,
            &enqueue_frame(session_id, "alpha"),
            deadline,
        )
        .await;
        let accepted_bravo = roundtrip_skipping_notifications(
            &mut client_b,
            &mut channel_b,
            &codec_b,
            &enqueue_frame(session_id, "bravo"),
            deadline,
        )
        .await;
        let accepted_charlie = roundtrip_skipping_notifications(
            &mut client_a,
            &mut channel_a,
            &codec_a,
            &enqueue_frame(session_id, "charlie"),
            deadline,
        )
        .await;
        let accepted_delta = roundtrip_skipping_notifications(
            &mut client_b,
            &mut channel_b,
            &codec_b,
            &enqueue_frame(session_id, "delta"),
            deadline,
        )
        .await;
        let Message::QueueAccepted(bravo) = accepted_bravo.message else {
            panic!("expected queue accepted: {:?}", accepted_bravo.message);
        };
        let Message::QueueAccepted(charlie) = accepted_charlie.message else {
            panic!("expected queue accepted: {:?}", accepted_charlie.message);
        };
        let Message::QueueAccepted(delta) = accepted_delta.message else {
            panic!("expected queue accepted: {:?}", accepted_delta.message);
        };
        let _ = accepted_alpha;
        let bravo_id = bravo.item.item_id;
        let charlie_id = charlie.item.item_id;
        let delta_id = delta.item.item_id;

        // The real worker loop has already claimed "alpha" (the FIFO head)
        // and is blocked in the gated provider; the remaining three items
        // are still queued and safe to edit concurrently.
        ::tokio::time::timeout(FIXTURE_TIMEOUT, started.notified())
            .await
            .expect("the real worker loop should claim the queue head");

        let snapshot_response = roundtrip_skipping_notifications(
            &mut client_a,
            &mut channel_a,
            &codec_a,
            &Frame::new(Message::Command(Command::ListQueue {
                request_id: RequestId::new().unwrap().into_uuid(),
                after: None,
                page_items: 10,
            })),
            deadline,
        )
        .await;
        let Message::QueueSnapshot(snapshot) = snapshot_response.message else {
            panic!("expected queue snapshot: {:?}", snapshot_response.message);
        };
        let mut queue_revision = snapshot.queue_revision;
        let bravo_item = queue_item(&snapshot, bravo_id);
        let charlie_item = queue_item(&snapshot, charlie_id);
        let delta_item = queue_item(&snapshot, delta_id);

        // Client B reorders "delta" ahead of "bravo".
        let moved = roundtrip_skipping_notifications(
            &mut client_b,
            &mut channel_b,
            &codec_b,
            &Frame::new(Message::Command(Command::MoveQueueItemRelative {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id: delta_id,
                expected_queue_revision: queue_revision,
                expected_item_revision: delta_item.item_revision,
                anchor: protocol::WireQueueMoveAnchor::Before { item_id: bravo_id },
            })),
            deadline,
        )
        .await;
        let Message::QueueChanged(moved) = moved.message else {
            panic!("expected queue changed: {:?}", moved.message);
        };
        assert_eq!(moved.item.item_id, delta_id);
        queue_revision = moved.item.queue_revision;

        // Client A cancels "bravo".
        let cancelled = roundtrip_skipping_notifications(
            &mut client_a,
            &mut channel_a,
            &codec_a,
            &Frame::new(Message::Command(Command::CancelQueueItem {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id: bravo_id,
                expected_queue_revision: queue_revision,
                expected_item_revision: bravo_item.item_revision,
            })),
            deadline,
        )
        .await;
        let Message::QueueChanged(cancelled) = cancelled.message else {
            panic!("expected queue changed: {:?}", cancelled.message);
        };
        assert_eq!(
            cancelled.item.state,
            protocol::WireQueueItemState::Cancelled
        );
        assert!(cancelled.item.terminal_event_sequence.is_none());
        queue_revision = cancelled.item.queue_revision;

        // Client B replaces "charlie"'s payload.
        let replaced = roundtrip_skipping_notifications(
            &mut client_b,
            &mut channel_b,
            &codec_b,
            &Frame::new(Message::Command(Command::ReplaceQueueItem {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id: charlie_id,
                expected_queue_revision: queue_revision,
                expected_item_revision: charlie_item.item_revision,
                payload: protocol::WireQueueItemPayload::Message {
                    content: "charlie-replaced".to_owned(),
                },
            })),
            deadline,
        )
        .await;
        let Message::QueueChanged(replaced) = replaced.message else {
            panic!("expected queue changed: {:?}", replaced.message);
        };
        assert_eq!(replaced.item.state, protocol::WireQueueItemState::Queued);

        // Release the gated provider: the worker can now drain "alpha", then
        // "delta", then the replaced "charlie" one at a time; "bravo" must
        // never execute.
        released.store(true, Ordering::SeqCst);
        release.notify_waiters();

        let final_snapshot = ::tokio::time::timeout(FIXTURE_TIMEOUT, async {
            loop {
                let response = roundtrip_skipping_notifications(
                    &mut client_a,
                    &mut channel_a,
                    &codec_a,
                    &Frame::new(Message::Command(Command::ListQueue {
                        request_id: RequestId::new().unwrap().into_uuid(),
                        after: None,
                        page_items: 10,
                    })),
                    deadline,
                )
                .await;
                let Message::QueueSnapshot(snapshot) = response.message else {
                    panic!("expected queue snapshot: {:?}", response.message);
                };
                let running = snapshot
                    .items
                    .iter()
                    .filter(|item| item.state == protocol::WireQueueItemState::Running)
                    .count();
                assert!(
                    running <= 1,
                    "the single worker must never run two items at once"
                );
                let all_terminal = snapshot.items.iter().all(|item| {
                    matches!(
                        item.state,
                        protocol::WireQueueItemState::Succeeded
                            | protocol::WireQueueItemState::Failed
                            | protocol::WireQueueItemState::Cancelled
                    )
                });
                if all_terminal {
                    break snapshot;
                }
                ::tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the real worker loop should drain the queue to terminal states");

        assert_eq!(final_snapshot.items.len(), 4);
        for item in &final_snapshot.items {
            let expected_state = if item.item_id == bravo_id {
                protocol::WireQueueItemState::Cancelled
            } else {
                protocol::WireQueueItemState::Succeeded
            };
            assert_eq!(
                item.state, expected_state,
                "unexpected terminal state for item {:?}",
                item.item_id
            );
        }

        // The real worker executed items strictly one at a time, in FIFO
        // order as edited: the original head "alpha", then the reordered
        // "delta", then the replaced "charlie"; the cancelled "bravo" never
        // reached the provider.
        let recorded_content: Vec<String> = calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_request_id, content, _history)| content.clone())
            .collect();
        assert_eq!(
            recorded_content,
            vec![
                "alpha".to_owned(),
                "delta".to_owned(),
                "charlie-replaced".to_owned(),
            ]
        );

        client_a.close_until(deadline).await.unwrap();
        client_b.close_until(deadline).await.unwrap();
        shutdown_sender.send(()).unwrap();
        join_fixture(server_task, deadline).await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn resume_queue_round_trips_committed_changes() {
        let (endpoint, peer) = queue_test_endpoint().await;
        let session_id = create_test_session(&endpoint, &peer).await;
        endpoint
            .queue
            .enqueue_message(
                SessionId::from_uuid(session_id),
                RequestId::new().unwrap(),
                id_base::CommandIdentity::from_bytes([4; 32]),
                Timestamp::now_utc(),
                "hello",
            )
            .await
            .unwrap();

        let response = endpoint
            .handle_resume_queue(ResumeQueueRequest {
                request_id: RequestId::new().unwrap().into_uuid(),
                after: 0,
                page_items: 10,
            })
            .await
            .unwrap();
        let Message::QueueSync(sync) = response.message else {
            panic!("expected queue sync: {:?}", response.message);
        };
        assert_eq!(sync.changes.len(), 1);
        assert!(!sync.snapshot_required);
        assert!(!sync.has_more);
        assert_eq!(sync.cursor, sync.changes.first().unwrap().sequence);

        let next_cursor = sync.cursor;
        let response = endpoint
            .handle_resume_queue(ResumeQueueRequest {
                request_id: RequestId::new().unwrap().into_uuid(),
                after: next_cursor,
                page_items: 10,
            })
            .await
            .unwrap();
        let Message::QueueSync(sync) = response.message else {
            panic!("expected queue sync: {:?}", response.message);
        };
        assert!(sync.changes.is_empty());
        assert_eq!(sync.cursor, next_cursor);
        assert!(!sync.snapshot_required);
    }

    #[::tokio::test]
    async fn legacy_control_commands_are_admitted_to_the_queue() {
        let (endpoint, peer) = queue_test_endpoint().await;
        let session_id = create_test_session(&endpoint, &peer).await;
        let request_id = RequestId::new().unwrap().into_uuid();
        let response = endpoint
            .handle_command(
                Command::CreateCheckpoint {
                    request_id,
                    session_id,
                    label: "queued checkpoint".to_owned(),
                },
                &peer,
            )
            .await
            .unwrap();
        let Message::QueueAccepted(accepted) = response.message else {
            panic!("expected queue acceptance: {:?}", response.message);
        };
        assert_eq!(accepted.request_id, Some(request_id));
        assert_eq!(
            accepted.item.kind,
            protocol::WireQueueItemKind::CreateCheckpoint
        );
        assert_eq!(accepted.item.state, protocol::WireQueueItemState::Queued);
        let events = endpoint
            .service
            .events(SessionId::from_uuid(session_id))
            .await
            .unwrap();
        assert_eq!(events.len(), 1, "admission must not append session events");
    }

    #[::tokio::test]
    async fn untrusted_peer_is_rejected_for_all_queue_commands() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let queue_repository = service.repository();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let root = std::env::temp_dir().join(format!(
            "tau-master-queue-security-{}",
            id_base::Id::new_v4().unwrap()
        ));
        let key_store: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(&root));
        let endpoint =
            MasterEndpoint::with_key_store(service, Arc::new(provider), key_store, "master", None)
                .unwrap()
                .with_queue_repository(queue_repository);
        let peer = test_peer_identity();

        let commands = [
            Command::EnqueueMessage {
                request_id: RequestId::new().unwrap().into_uuid(),
                session_id: id_base::Id::new_v4().unwrap(),
                content: "hi".to_owned(),
            },
            Command::EnqueueExecute {
                request_id: RequestId::new().unwrap().into_uuid(),
                session_id: id_base::Id::new_v4().unwrap(),
                workspace: "workspace".to_owned(),
                revision: "HEAD".to_owned(),
                program: "true".to_owned(),
                arguments: Vec::new(),
                directory: None,
                environment: BTreeMap::new(),
                timeout_ms: 1,
                output_limit: 1,
            },
            Command::ListQueue {
                request_id: RequestId::new().unwrap().into_uuid(),
                after: None,
                page_items: 10,
            },
            Command::MoveQueueItem {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id: id_base::Id::new_v4().unwrap(),
                expected_queue_revision: 1,
                expected_item_revision: 1,
                position: 1,
            },
            Command::ReplaceQueueItem {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id: id_base::Id::new_v4().unwrap(),
                expected_queue_revision: 1,
                expected_item_revision: 1,
                payload: protocol::WireQueueItemPayload::Message {
                    content: "hi".to_owned(),
                },
            },
            Command::CancelQueueItem {
                request_id: RequestId::new().unwrap().into_uuid(),
                item_id: id_base::Id::new_v4().unwrap(),
                expected_queue_revision: 1,
                expected_item_revision: 1,
            },
            Command::ResumeQueue(ResumeQueueRequest {
                request_id: RequestId::new().unwrap().into_uuid(),
                after: 0,
                page_items: 10,
            }),
        ];
        for command in commands {
            let error = endpoint.handle_command(command, &peer).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Pairing);
        }
        drop(std::fs::remove_dir_all(root));
    }
}
