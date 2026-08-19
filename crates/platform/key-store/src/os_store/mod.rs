use crate::prelude::*;

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard},
};

use zeroize::Zeroizing;

const DEFAULT_SERVICE: &str = "dev.tau.credentials";
const MAX_SERVICE_LEN: usize = 128;
const MAX_ACCOUNT_LEN: usize = 256;

/// A credential store backed by the operating system's native secret service.
///
/// macOS uses the user's Keychain through Security Framework. Other currently
/// supported build targets return [`ErrorKind::Unavailable`] from
/// [`OsKeyStore::new`]; Tau never silently falls back to plaintext storage.
/// [`FileKeyStore`] remains available as an explicit development adapter.
///
/// Operations are synchronous because native stores can block while the OS
/// unlocks or authorizes access. Callers must move them off async executor
/// workers and apply any deadline outside this API. Dropping a blocked caller
/// does not cancel an OS prompt. Each save creates or replaces one complete
/// record. Reads are bounded before records are decoded, and temporary native
/// buffers are zeroized. The native platform API owns encryption, permissions,
/// and inter-process record serialization. Tau serializes compound operations
/// within this process; distinct processes must not update the same alias
/// concurrently.
#[derive(Clone)]
pub struct OsKeyStore {
    service: Arc<str>,
    backend: Arc<dyn SecretBackend>,
    operation_lock: Arc<Mutex<()>>,
}

impl OsKeyStore {
    /// Opens Tau's default native credential service.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Unavailable`] when this build has no supported
    /// native adapter. Construction performs no secret-store I/O and does not
    /// fall back to [`FileKeyStore`].
    ///
    /// # Panics
    ///
    /// This constructor does not panic.
    pub fn new() -> Result<Self, Error> {
        Self::with_service(DEFAULT_SERVICE)
    }

    /// Opens a namespaced native credential service.
    ///
    /// `service` is public metadata visible to the operating system and must
    /// be a non-empty ASCII identifier of at most 128 bytes containing only
    /// letters, digits, `.`, `-`, or `_`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidAlias`] for an invalid service identifier,
    /// or [`ErrorKind::Unavailable`] when this build has no native adapter.
    /// No native record is read or changed on error.
    ///
    /// # Panics
    ///
    /// This constructor does not panic.
    pub fn with_service(service: impl Into<String>) -> Result<Self, Error> {
        let service = service.into();
        validate_service(&service)?;
        let backend = native_backend()?;
        Ok(Self {
            service: Arc::from(service),
            backend,
            operation_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Reports whether this build includes a native credential-store adapter.
    ///
    /// Runtime conditions such as a locked keychain can still make an
    /// otherwise supported adapter temporarily unavailable.
    #[must_use]
    pub const fn is_supported() -> bool {
        cfg!(target_os = "macos")
    }

    #[cfg(test)]
    fn with_backend(service: &str, backend: Arc<dyn SecretBackend>) -> Result<Self, Error> {
        validate_service(service)?;
        Ok(Self {
            service: Arc::from(service),
            backend,
            operation_lock: Arc::new(Mutex::new(())),
        })
    }

    fn account(alias: &str, record: Record) -> Result<String, Error> {
        super::validate_alias(alias)?;
        let suffix = record.suffix();
        let length = alias
            .len()
            .checked_add(suffix.len() + 1)
            .ok_or_else(|| key_store_err!(InvalidAlias, "key-store alias is too long"))?;
        if length > MAX_ACCOUNT_LEN {
            return Err(key_store_err!(InvalidAlias, "key-store alias is too long"));
        }
        Ok(format!("{alias}:{suffix}"))
    }

    fn get(&self, alias: &str, record: Record) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        let account = Self::account(alias, record)?;
        match self.backend.get(&self.service, &account) {
            Ok(Some(bytes)) if bytes.len() > super::MAX_KEY_STORE_FILE_SIZE => Err(key_store_err!(
                InvalidData,
                "native key-store record exceeds the configured limit"
            )),
            Ok(value) => Ok(value.map(Zeroizing::new)),
            Err(error) => Err(platform_error(error)),
        }
    }

    fn set(&self, alias: &str, record: Record, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > super::MAX_KEY_STORE_FILE_SIZE {
            return Err(key_store_err!(
                InvalidData,
                "native key-store record exceeds the configured limit"
            ));
        }
        let account = Self::account(alias, record)?;
        self.backend
            .set(&self.service, &account, bytes)
            .map_err(platform_error)
    }

    fn lock_operations(&self) -> Result<MutexGuard<'_, ()>, Error> {
        self.operation_lock.lock().map_err(|error| {
            let source = std::io::Error::other(error.to_string());
            key_store_err!(Unavailable, "native credential coordination failed", source,)
        })
    }
}

impl fmt::Debug for OsKeyStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OsKeyStore")
            .field("service", &self.service)
            .field("backend", &"<native credential store>")
            .finish()
    }
}

impl KeyStore for OsKeyStore {
    fn load_identity(&self, alias: &str) -> Result<Option<crypto::NoiseKeyPair>, Error> {
        let Some(bytes) = self.get(alias, Record::Identity)? else {
            return Ok(None);
        };
        let (private, public) = super::parse_key_pair_record(
            &bytes,
            super::IDENTITY_MAGIC,
            "persisted identity has an invalid format",
        )?;
        crypto::NoiseKeyPair::new(private, public)
            .map(Some)
            .map_err(|error| {
                key_store_err!(Crypto, "persisted identity contains invalid keys", error,)
            })
    }

    fn save_identity(&self, alias: &str, identity: &crypto::NoiseKeyPair) -> Result<(), Error> {
        super::validate_key(identity.private_key())?;
        super::validate_key(identity.public_key())?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(4 + 1 + super::KEY_SIZE * 2));
        bytes.extend_from_slice(super::IDENTITY_MAGIC);
        bytes.push(super::FORMAT_VERSION);
        bytes.extend_from_slice(identity.private_key());
        bytes.extend_from_slice(identity.public_key());
        self.set(alias, Record::Identity, &bytes)
    }

    fn load_or_create_identity(&self, alias: &str) -> Result<crypto::NoiseKeyPair, Error> {
        let _guard = self.lock_operations()?;
        if let Some(identity) = self.load_identity(alias)? {
            return Ok(identity);
        }
        let identity = crypto::generate_noise_keypair().map_err(|error| {
            key_store_err!(Crypto, "failed to generate a persisted identity", error,)
        })?;
        self.save_identity(alias, &identity)?;
        Ok(identity)
    }

    fn load_device_credential(&self, alias: &str) -> Result<Option<DeviceCredential>, Error> {
        let Some(bytes) = self.get(alias, Record::Credential)? else {
            return Ok(None);
        };
        let (device, master) = super::parse_key_pair_record(
            &bytes,
            super::CREDENTIAL_MAGIC,
            "paired device credential has an invalid format",
        )?;
        DeviceCredential::new(device, master).map(Some)
    }

    fn save_device_credential(
        &self,
        alias: &str,
        credential: &DeviceCredential,
    ) -> Result<(), Error> {
        let mut bytes = Vec::with_capacity(4 + 1 + super::KEY_SIZE * 2);
        bytes.extend_from_slice(super::CREDENTIAL_MAGIC);
        bytes.push(super::FORMAT_VERSION);
        bytes.extend_from_slice(credential.device_static_key());
        bytes.extend_from_slice(credential.master_static_key());
        self.set(alias, Record::Credential, &bytes)
    }

    fn load_trusted_peers(&self, alias: &str) -> Result<Vec<Vec<u8>>, Error> {
        let Some(bytes) = self.get(alias, Record::TrustedPeers)? else {
            return Ok(Vec::new());
        };
        parse_trusted_peers(&bytes)
    }

    fn trust_peer(&self, alias: &str, static_key: &[u8]) -> Result<(), Error> {
        super::validate_key(static_key)?;
        let _guard = self.lock_operations()?;
        let mut peers = self.load_trusted_peers(alias)?;
        if peers.iter().any(|peer| peer == static_key) {
            return Ok(());
        }
        if peers.len() >= super::MAX_TRUSTED_PEERS {
            return Err(key_store_err!(
                InvalidData,
                "trusted peer count exceeds the configured limit"
            ));
        }
        peers.push(static_key.to_vec());
        let count = u32::try_from(peers.len())
            .map_err(|error| key_store_err!(InvalidData, "too many trusted peers", error,))?;
        let mut bytes = Vec::with_capacity(9 + peers.len() * super::KEY_SIZE);
        bytes.extend_from_slice(super::TRUSTED_PEERS_MAGIC);
        bytes.push(super::FORMAT_VERSION);
        bytes.extend_from_slice(&count.to_be_bytes());
        for peer in peers {
            bytes.extend_from_slice(&peer);
        }
        self.set(alias, Record::TrustedPeers, &bytes)
    }
}

#[derive(Clone, Copy)]
enum Record {
    Identity,
    Credential,
    TrustedPeers,
}

impl Record {
    const fn suffix(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Credential => "credential",
            Self::TrustedPeers => "trusted",
        }
    }
}

trait SecretBackend: Send + Sync {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, BackendError>;
    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), BackendError>;
}

#[derive(Debug)]
#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(
        dead_code,
        reason = "native error variants are constructed by platform adapters"
    )
)]
enum BackendError {
    Locked(Box<dyn std::error::Error + Send + Sync>),
    Unavailable(Box<dyn std::error::Error + Send + Sync>),
    AccessDenied(Box<dyn std::error::Error + Send + Sync>),
    Other(Box<dyn std::error::Error + Send + Sync>),
}

impl fmt::Display for BackendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Locked(_) => "native credential store is locked",
            Self::Unavailable(_) => "native credential store is unavailable",
            Self::AccessDenied(_) => "native credential access was denied",
            Self::Other(_) => "native credential operation failed",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for BackendError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        let source = match self {
            Self::Locked(source)
            | Self::Unavailable(source)
            | Self::AccessDenied(source)
            | Self::Other(source) => source,
        };
        Some(source.as_ref())
    }
}

fn platform_error(error: BackendError) -> Error {
    match error {
        error @ BackendError::Locked(_) => {
            key_store_err!(Locked, "native credential store is locked", error,)
        }
        error @ BackendError::Unavailable(_) => {
            key_store_err!(Unavailable, "native credential store is unavailable", error,)
        }
        error @ BackendError::AccessDenied(_) => {
            key_store_err!(AccessDenied, "native credential access was denied", error,)
        }
        error @ BackendError::Other(_) => {
            key_store_err!(Io, "native credential operation failed", error,)
        }
    }
}

fn validate_service(service: &str) -> Result<(), Error> {
    if service.is_empty()
        || service.len() > MAX_SERVICE_LEN
        || !service
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(key_store_err!(
            InvalidAlias,
            "credential service must be a simple identifier"
        ));
    }
    Ok(())
}

fn parse_trusted_peers(bytes: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let Some(header) = bytes.get(..9) else {
        return Err(key_store_err!(
            InvalidData,
            "trusted peer record has an invalid format"
        ));
    };
    if header.get(..4) != Some(super::TRUSTED_PEERS_MAGIC.as_slice())
        || header.get(4) != Some(&super::FORMAT_VERSION)
    {
        return Err(key_store_err!(
            InvalidData,
            "trusted peer record has an invalid format"
        ));
    }
    let count_bytes: [u8; 4] = header
        .get(5..9)
        .ok_or_else(|| key_store_err!(InvalidData, "trusted peer record has an invalid format"))?
        .try_into()
        .map_err(|error| {
            key_store_err!(
                InvalidData,
                "trusted peer record has an invalid format",
                error,
            )
        })?;
    let count = usize::try_from(u32::from_be_bytes(count_bytes))
        .map_err(|error| key_store_err!(InvalidData, "trusted peer count is too large", error,))?;
    if count > super::MAX_TRUSTED_PEERS {
        return Err(key_store_err!(
            InvalidData,
            "trusted peer count exceeds the configured limit"
        ));
    }
    let expected = 9usize
        .checked_add(
            count
                .checked_mul(super::KEY_SIZE)
                .ok_or_else(|| key_store_err!(InvalidData, "trusted peer record is too large"))?,
        )
        .ok_or_else(|| key_store_err!(InvalidData, "trusted peer record is too large"))?;
    if bytes.len() != expected {
        return Err(key_store_err!(
            InvalidData,
            "trusted peer record is truncated"
        ));
    }
    let mut peers: Vec<Vec<u8>> = Vec::with_capacity(count);
    for peer in bytes
        .get(9..)
        .unwrap_or_default()
        .chunks_exact(super::KEY_SIZE)
    {
        if peers.iter().any(|known| known.as_slice() == peer) {
            return Err(key_store_err!(
                InvalidData,
                "trusted peer record contains a duplicate key"
            ));
        }
        peers.push(peer.to_vec());
    }
    Ok(peers)
}

#[cfg(target_os = "macos")]
fn native_backend() -> Result<Arc<dyn SecretBackend>, Error> {
    Ok(Arc::new(MacOsKeychain))
}

#[cfg(not(target_os = "macos"))]
fn native_backend() -> Result<Arc<dyn SecretBackend>, Error> {
    Err(key_store_err!(
        Unavailable,
        "native credential storage is unavailable on this platform"
    ))
}

#[cfg(target_os = "macos")]
struct MacOsKeychain;

#[cfg(target_os = "macos")]
impl SecretBackend for MacOsKeychain {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, BackendError> {
        use security_framework::passwords::get_generic_password;
        match get_generic_password(service, account) {
            Ok(secret) => Ok(Some(secret)),
            Err(error) if error.code() == -25_300 => Ok(None),
            Err(error) => Err(classify_macos_error(error)),
        }
    }

    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), BackendError> {
        security_framework::passwords::set_generic_password(service, account, secret)
            .map_err(classify_macos_error)
    }
}

#[cfg(target_os = "macos")]
fn classify_macos_error(error: security_framework::base::Error) -> BackendError {
    match error.code() {
        -25_308 => BackendError::Locked(Box::new(error)),
        -25_293 | -128 => BackendError::AccessDenied(Box::new(error)),
        -25_295..=-25_294 | -25_291 => BackendError::Unavailable(Box::new(error)),
        _ => BackendError::Other(Box::new(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        io,
        sync::{
            Barrier, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::Duration,
    };

    #[derive(Default)]
    struct MemoryBackend {
        records: Mutex<BTreeMap<(String, String), Vec<u8>>>,
        failure: Mutex<Option<Failure>>,
        delay_missing: AtomicBool,
        sets: AtomicUsize,
    }

    #[derive(Clone, Copy)]
    enum Failure {
        Locked,
        Unavailable,
        AccessDenied,
        Other,
    }

    impl MemoryBackend {
        fn fail(&self, failure: Failure) {
            *self
                .failure
                .lock()
                .expect("test backend lock is not poisoned") = Some(failure);
        }

        fn error(&self) -> Option<BackendError> {
            self.failure
                .lock()
                .expect("test backend lock is not poisoned")
                .take()
                .map(|failure| {
                    let source = || Box::new(io::Error::other("injected native failure"));
                    match failure {
                        Failure::Locked => BackendError::Locked(source()),
                        Failure::Unavailable => BackendError::Unavailable(source()),
                        Failure::AccessDenied => BackendError::AccessDenied(source()),
                        Failure::Other => BackendError::Other(source()),
                    }
                })
        }
    }

    impl SecretBackend for MemoryBackend {
        fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, BackendError> {
            if let Some(error) = self.error() {
                return Err(error);
            }
            let value = self
                .records
                .lock()
                .map_err(|error| {
                    BackendError::Other(Box::new(io::Error::other(error.to_string())))
                })?
                .get(&(service.to_owned(), account.to_owned()))
                .cloned();
            if value.is_none() && self.delay_missing.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(value)
        }

        fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), BackendError> {
            if let Some(error) = self.error() {
                return Err(error);
            }
            self.records
                .lock()
                .map_err(|error| {
                    BackendError::Other(Box::new(io::Error::other(error.to_string())))
                })?
                .insert((service.to_owned(), account.to_owned()), secret.to_vec());
            self.sets.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn store() -> (OsKeyStore, Arc<MemoryBackend>) {
        let backend = Arc::new(MemoryBackend::default());
        let store = OsKeyStore::with_backend("dev.tau.test", backend.clone())
            .expect("test service is valid");
        (store, backend)
    }

    #[test]
    fn native_records_round_trip_without_exposing_backend_in_debug() {
        let (store, _) = store();
        let identity = crypto::generate_noise_keypair().expect("test entropy is available");
        store
            .save_identity("client", &identity)
            .expect("identity saves");
        let credential = DeviceCredential::new(identity.public_key().to_vec(), vec![7; 32])
            .expect("test keys are valid");
        store
            .save_device_credential("client", &credential)
            .expect("credential saves");
        store
            .trust_peer("master", identity.public_key())
            .expect("peer saves");

        assert_eq!(
            store
                .load_identity("client")
                .expect("identity loads")
                .expect("identity exists")
                .public_key(),
            identity.public_key()
        );
        assert_eq!(
            store
                .load_device_credential("client")
                .expect("credential loads"),
            Some(credential)
        );
        assert_eq!(
            store.load_trusted_peers("master").expect("peers load"),
            vec![identity.public_key().to_vec()]
        );
        let debug = format!("{store:?}");
        assert!(debug.contains("OsKeyStore"));
        assert!(debug.contains("native credential store"));
        assert!(!debug.contains(&format!("{:?}", identity.private_key())));
    }

    #[test]
    fn backend_failures_have_semantic_kinds_and_sources() {
        let (store, backend) = store();
        for (failure, expected) in [
            (Failure::Locked, ErrorKind::Locked),
            (Failure::Unavailable, ErrorKind::Unavailable),
            (Failure::AccessDenied, ErrorKind::AccessDenied),
            (Failure::Other, ErrorKind::Io),
        ] {
            backend.fail(failure);
            let error = store
                .load_identity("client")
                .expect_err("failure is returned");
            assert_eq!(error.kind(), expected);
            assert!(std::error::Error::source(&error).is_some());
            assert!(!error.to_string().contains("client"));
        }
    }

    #[test]
    fn malformed_and_oversized_native_records_are_rejected() {
        let (store, backend) = store();
        backend
            .records
            .lock()
            .expect("test backend lock is not poisoned")
            .insert(
                ("dev.tau.test".to_owned(), "client:identity".to_owned()),
                vec![0; super::super::MAX_KEY_STORE_FILE_SIZE + 1],
            );
        assert_eq!(
            store
                .load_identity("client")
                .expect_err("record is oversized")
                .kind(),
            ErrorKind::InvalidData
        );

        backend
            .records
            .lock()
            .expect("test backend lock is not poisoned")
            .insert(
                ("dev.tau.test".to_owned(), "client:identity".to_owned()),
                b"malformed".to_vec(),
            );
        assert_eq!(
            store
                .load_identity("client")
                .expect_err("record is malformed")
                .kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn services_and_accounts_are_bounded_and_validated() {
        assert_eq!(
            OsKeyStore::with_backend("bad service", Arc::new(MemoryBackend::default()))
                .expect_err("service is invalid")
                .kind(),
            ErrorKind::InvalidAlias
        );
        let (store, _) = store();
        assert_eq!(
            store
                .load_identity(&"a".repeat(MAX_ACCOUNT_LEN))
                .expect_err("account is too long")
                .kind(),
            ErrorKind::InvalidAlias
        );
    }

    #[test]
    fn os_store_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<OsKeyStore>();
    }

    #[test]
    fn concurrent_identity_creation_publishes_once_for_clones() {
        let (store, backend) = store();
        backend.delay_missing.store(true, Ordering::SeqCst);
        let barrier = Arc::new(Barrier::new(3));
        let mut threads = Vec::new();
        for _ in 0..2 {
            let worker = store.clone();
            let barrier = barrier.clone();
            threads.push(std::thread::spawn(move || {
                barrier.wait();
                worker
                    .load_or_create_identity("client")
                    .expect("concurrent identity creation succeeds")
                    .public_key()
                    .to_vec()
            }));
        }
        barrier.wait();
        let first = threads
            .pop()
            .expect("first worker exists")
            .join()
            .expect("first worker does not panic");
        let second = threads
            .pop()
            .expect("second worker exists")
            .join()
            .expect("second worker does not panic");
        assert_eq!(first, second);
        assert_eq!(backend.sets.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn poisoned_coordination_lock_is_a_sourced_unavailable_error() {
        let (store, _) = store();
        let operation_lock = store.operation_lock.clone();
        let result = std::thread::spawn(move || {
            let _guard = operation_lock
                .lock()
                .expect("test operation lock starts healthy");
            panic!("poison test operation lock");
        })
        .join();
        assert!(result.is_err());

        let error = store
            .load_or_create_identity("client")
            .expect_err("poisoned coordination fails");
        assert_eq!(error.kind(), ErrorKind::Unavailable);
        assert!(std::error::Error::source(&error).is_some());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn unsupported_platform_fails_without_plaintext_fallback() {
        assert!(!OsKeyStore::is_supported());
        assert_eq!(
            OsKeyStore::new()
                .expect_err("platform is unsupported")
                .kind(),
            ErrorKind::Unavailable
        );
    }
}
