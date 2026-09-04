#![forbid(unsafe_code)]

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use crypto::NoiseKeyPair;

pub use os_store::OsKeyStore;

const IDENTITY_MAGIC: &[u8; 4] = b"TAUI";
const CREDENTIAL_MAGIC: &[u8; 4] = b"TAUC";
const TRUSTED_PEERS_MAGIC: &[u8; 4] = b"TAUT";
const FORMAT_VERSION: u8 = 1;
const KEY_SIZE: usize = 32;
const MAX_TRUSTED_PEERS: usize = 1024;
const MAX_KEY_STORE_FILE_SIZE: usize = 9 + MAX_TRUSTED_PEERS * KEY_SIZE;
static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
const MAX_TRUSTED_FILE_SIZE: u64 = MAX_KEY_STORE_FILE_SIZE as u64;

error_base::define_error!(
    Error,
    ErrorKind,
    key_store_err {
        InvalidAlias,
        InvalidData,
        Io,
        Crypto,
        Unavailable,
        Locked,
        AccessDenied
    }
);

/// The public part of a paired device credential.
///
/// The device's Noise private key is kept separately as its identity. This
/// credential records the two public keys a client must pin after pairing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceCredential {
    device_static_key: Vec<u8>,
    master_static_key: Vec<u8>,
}

impl DeviceCredential {
    /// Creates a credential from the device and master Noise static keys.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidData`] when either key is not exactly 32
    /// bytes. The input vectors are consumed only after both keys validate;
    /// no credential is returned on error.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed key material.
    pub fn new(device_static_key: Vec<u8>, master_static_key: Vec<u8>) -> Result<Self, Error> {
        validate_key(&device_static_key)?;
        validate_key(&master_static_key)?;
        Ok(Self {
            device_static_key,
            master_static_key,
        })
    }

    /// Returns the device's public Noise static key.
    pub fn device_static_key(&self) -> &[u8] {
        &self.device_static_key
    }

    /// Returns the master's public Noise static key.
    pub fn master_static_key(&self) -> &[u8] {
        &self.master_static_key
    }
}

/// Boundary for long-lived identities and paired-device credentials.
///
/// Implementations are synchronous and may perform filesystem or platform
/// secret-store I/O on the caller's thread. Callers own any deadline and must
/// arrange their own isolation when an implementation can block. Each method
/// validates aliases and persisted values at the boundary. Read methods do
/// not mutate persisted state; save methods either publish a complete record
/// or return an error, although a failed file-backed save may leave a
/// temporary file for later cleanup. No method is cancellation-aware.
/// Native implementations may additionally return [`ErrorKind::Unavailable`]
/// when the platform service cannot be used, [`ErrorKind::Locked`] when user
/// interaction or unlocking is required, and [`ErrorKind::AccessDenied`] when
/// the operating system denies access. These failures expose no secret data.
pub trait KeyStore: Send + Sync {
    /// Loads the persisted identity for `alias`, if present.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidAlias`] for an invalid alias,
    /// [`ErrorKind::InvalidData`] for a malformed or oversized record,
    /// [`ErrorKind::Io`] for storage failures, or [`ErrorKind::Crypto`] for
    /// key material rejected by the crypto boundary. Errors leave persisted
    /// state unchanged and return no identity.
    ///
    /// # Panics
    ///
    /// This operation does not panic for malformed input or storage errors.
    fn load_identity(&self, alias: &str) -> Result<Option<NoiseKeyPair>, Error>;

    /// Persists the validated identity for `alias`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidAlias`] for an invalid alias,
    /// [`ErrorKind::InvalidData`] for invalid key material,
    /// [`ErrorKind::Io`] for directory, permission, temporary-file, or
    /// replacement failures, or [`ErrorKind::Crypto`] when an implementation
    /// rejects the identity. A successful save publishes one complete
    /// record; an error does not promise that a newly created temporary file
    /// was removed.
    ///
    /// # Panics
    ///
    /// This operation does not panic for malformed input or filesystem errors.
    fn save_identity(&self, alias: &str, identity: &NoiseKeyPair) -> Result<(), Error>;

    /// Loads an identity or generates and persists one when absent.
    ///
    /// # Errors
    ///
    /// Propagates the load and save errors described by [`KeyStore::load_identity`]
    /// and [`KeyStore::save_identity`], and returns [`ErrorKind::Crypto`] when
    /// entropy or key generation fails. If generation or saving fails, no
    /// identity is returned; concurrent callers are not coordinated by this
    /// trait and may race to create the record.
    ///
    /// # Panics
    ///
    /// This operation does not panic for storage, entropy, or malformed-input
    /// failures.
    fn load_or_create_identity(&self, alias: &str) -> Result<NoiseKeyPair, Error> {
        if let Some(identity) = self.load_identity(alias)? {
            return Ok(identity);
        }
        let identity = crypto::generate_noise_keypair().map_err(|error| {
            key_store_err!(Crypto, "failed to generate a persisted identity", error,)
        })?;
        self.save_identity(alias, &identity)?;
        Ok(identity)
    }

    /// Loads the paired-device credential for `alias`, if present.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidAlias`] for an invalid alias,
    /// [`ErrorKind::InvalidData`] for malformed, oversized, or invalid key
    /// records, or [`ErrorKind::Io`] for storage failures. A failure leaves
    /// persisted state unchanged and returns no credential.
    ///
    /// # Panics
    ///
    /// This operation does not panic for malformed input or storage errors.
    fn load_device_credential(&self, alias: &str) -> Result<Option<DeviceCredential>, Error>;

    /// Persists a paired-device credential for `alias`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidAlias`] for an invalid alias,
    /// [`ErrorKind::InvalidData`] for invalid credential data, or
    /// [`ErrorKind::Io`] for directory, permission, temporary-file, or
    /// replacement failures. A successful save publishes one complete
    /// credential; an error does not promise that a temporary file was
    /// removed.
    ///
    /// # Panics
    ///
    /// This operation does not panic for malformed input or filesystem errors.
    fn save_device_credential(
        &self,
        alias: &str,
        credential: &DeviceCredential,
    ) -> Result<(), Error>;

    /// Loads all distinct trusted peer public keys for `alias`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidAlias`] for an invalid alias,
    /// [`ErrorKind::InvalidData`] for malformed, duplicate, oversized, or
    /// invalid records, or [`ErrorKind::Io`] for storage failures. The result
    /// is assembled before it is returned, so an error exposes no partial
    /// peer list and does not mutate persisted state.
    ///
    /// # Panics
    ///
    /// This operation does not panic for malformed input or storage errors.
    fn load_trusted_peers(&self, alias: &str) -> Result<Vec<Vec<u8>>, Error>;

    /// Adds a trusted peer public key for `alias` if it is not already present.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidAlias`] for an invalid alias,
    /// [`ErrorKind::InvalidData`] for an invalid key or a full trust set, or
    /// [`ErrorKind::Io`] for storage failures. Re-adding an existing key is
    /// idempotent. A successful call publishes the complete updated record;
    /// an error leaves the previously published record unchanged, although a
    /// file-backed implementation may leave a temporary file.
    ///
    /// # Panics
    ///
    /// This operation does not panic for malformed input or filesystem errors.
    fn trust_peer(&self, alias: &str, static_key: &[u8]) -> Result<(), Error>;
}

/// A small file-backed development key store.
///
/// Files are restricted to the current user where the platform supports file
/// modes. Production integrations should replace this implementation with an
/// OS-backed secret store; this implementation is intentionally explicit about
/// being a plaintext development fallback.
///
/// The configured root and its parent must be controlled by the caller. This
/// adapter rejects paths observed as symlinks, but standard portable filesystem
/// APIs cannot prevent replacement between metadata inspection and opening a
/// path. Use an OS-backed store when an untrusted local actor can modify those
/// directories.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileKeyStore {
    root: PathBuf,
}

mod os_store;

impl FileKeyStore {
    /// Creates a plaintext development store rooted at `root`.
    ///
    /// The directory is not created and no filesystem access occurs until a
    /// save operation is called. This constructor is synchronous and does
    /// not establish locking or an external deadline policy.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Returns the configured filesystem root without performing I/O.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, alias: &str, suffix: &str) -> Result<PathBuf, Error> {
        validate_alias(alias)?;
        Ok(self.root.join(format!("{alias}.{suffix}")))
    }

    fn read(&self, alias: &str, suffix: &str) -> Result<Option<Vec<u8>>, Error> {
        if !self.validate_existing_root()? {
            return Ok(None);
        }
        let path = self.path(alias, suffix)?;
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(error)),
        };
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            return Err(key_store_err!(
                InvalidData,
                "key-store file is not a regular file"
            ));
        }
        if metadata.len() > MAX_KEY_STORE_FILE_SIZE as u64 {
            return Err(key_store_err!(
                InvalidData,
                "key-store file exceeds the configured limit"
            ));
        }
        let file = File::open(path).map_err(io_error)?;
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        let mut bounded = file.take((MAX_KEY_STORE_FILE_SIZE as u64) + 1);
        bounded.read_to_end(&mut bytes).map_err(io_error)?;
        if bytes.len() > MAX_KEY_STORE_FILE_SIZE {
            return Err(key_store_err!(
                InvalidData,
                "key-store file exceeds the configured limit"
            ));
        }
        Ok(Some(bytes))
    }

    fn write(&self, alias: &str, suffix: &str, bytes: &[u8]) -> Result<(), Error> {
        validate_alias(alias)?;
        if bytes.len() > MAX_KEY_STORE_FILE_SIZE {
            return Err(key_store_err!(
                InvalidData,
                "key-store file exceeds the configured limit"
            ));
        }
        self.ensure_private_root()?;
        let path = self.path(alias, suffix)?;
        let (temporary, mut file) = self.create_private_temporary(&path, suffix)?;
        let write_result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, &path)?;
            sync_directory(&self.root)
        })();
        if write_result.is_err() {
            let _cleanup_result = fs::remove_file(&temporary);
        }
        write_result.map_err(io_error)
    }

    fn ensure_private_root(&self) -> Result<(), Error> {
        create_missing_root_directories(&self.root)?;
        let _root_exists = self.validate_existing_root()?;
        set_private_mode(&self.root, true)?;
        // Persist the root's permissions and, when newly created, its
        // directory metadata after every parent-entry sync below.
        sync_directory(&self.root).map_err(io_error)
    }

    fn validate_existing_root(&self) -> Result<bool, Error> {
        let metadata = match fs::symlink_metadata(&self.root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io_error(error)),
        };
        validate_directory_metadata(&metadata)?;
        Ok(true)
    }

    fn create_private_temporary(
        &self,
        path: &Path,
        suffix: &str,
    ) -> Result<(PathBuf, File), Error> {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| key_store_err!(InvalidAlias, "key-store path is invalid"))?;
        for _attempt in 0..32 {
            let counter = TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed);
            let temporary = self.root.join(format!(
                ".{file_name}.{suffix}.{}.{}.tmp",
                std::process::id(),
                counter
            ));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            set_private_file_options(&mut options);
            match options.open(&temporary) {
                Ok(file) => return Ok((temporary, file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error(error)),
            }
        }
        Err(key_store_err!(
            Io,
            "unable to allocate a private temporary key-store file"
        ))
    }
}

impl KeyStore for FileKeyStore {
    fn load_identity(&self, alias: &str) -> Result<Option<NoiseKeyPair>, Error> {
        let Some(bytes) = self.read(alias, "identity")? else {
            return Ok(None);
        };
        let (private, public) = parse_key_pair_record(
            &bytes,
            IDENTITY_MAGIC,
            "persisted identity has an invalid format",
        )?;
        NoiseKeyPair::new(private, public)
            .map(Some)
            .map_err(|error| {
                key_store_err!(Crypto, "persisted identity contains invalid keys", error,)
            })
    }

    fn save_identity(&self, alias: &str, identity: &NoiseKeyPair) -> Result<(), Error> {
        validate_key(identity.private_key())?;
        validate_key(identity.public_key())?;
        let mut bytes = Vec::with_capacity(4 + 1 + KEY_SIZE + KEY_SIZE);
        bytes.extend_from_slice(IDENTITY_MAGIC);
        bytes.push(FORMAT_VERSION);
        bytes.extend_from_slice(identity.private_key());
        bytes.extend_from_slice(identity.public_key());
        self.write(alias, "identity", &bytes)
    }

    fn load_device_credential(&self, alias: &str) -> Result<Option<DeviceCredential>, Error> {
        let Some(bytes) = self.read(alias, "credential")? else {
            return Ok(None);
        };
        let (device_static_key, master_static_key) = parse_key_pair_record(
            &bytes,
            CREDENTIAL_MAGIC,
            "paired device credential has an invalid format",
        )?;
        DeviceCredential::new(device_static_key, master_static_key).map(Some)
    }

    fn save_device_credential(
        &self,
        alias: &str,
        credential: &DeviceCredential,
    ) -> Result<(), Error> {
        let mut bytes = Vec::with_capacity(4 + 1 + KEY_SIZE + KEY_SIZE);
        bytes.extend_from_slice(CREDENTIAL_MAGIC);
        bytes.push(FORMAT_VERSION);
        bytes.extend_from_slice(credential.device_static_key());
        bytes.extend_from_slice(credential.master_static_key());
        self.write(alias, "credential", &bytes)
    }

    fn load_trusted_peers(&self, alias: &str) -> Result<Vec<Vec<u8>>, Error> {
        let Some(bytes) = self.read(alias, "trusted")? else {
            return Ok(Vec::new());
        };
        parse_trusted_peers(&bytes)
    }

    fn trust_peer(&self, alias: &str, static_key: &[u8]) -> Result<(), Error> {
        validate_key(static_key)?;
        let mut peers = self.load_trusted_peers(alias)?;
        if peers.iter().any(|peer| peer == static_key) {
            return Ok(());
        }
        if peers.len() >= MAX_TRUSTED_PEERS {
            return Err(key_store_err!(
                InvalidData,
                "trusted peer count exceeds the configured limit"
            ));
        }
        peers.push(static_key.to_vec());
        let count = u32::try_from(peers.len())
            .map_err(|error| key_store_err!(InvalidData, "too many trusted peers", error,))?;
        let mut bytes = Vec::with_capacity(9 + peers.len() * KEY_SIZE);
        bytes.extend_from_slice(TRUSTED_PEERS_MAGIC);
        bytes.push(FORMAT_VERSION);
        bytes.extend_from_slice(&count.to_be_bytes());
        for peer in peers {
            bytes.extend_from_slice(&peer);
        }
        self.write(alias, "trusted", &bytes)
    }
}

/// Parses the trusted-peers binary record format: a magic/version/count
/// header followed by fixed-size keys.
fn parse_trusted_peers(bytes: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let Some(header) = bytes.get(..9) else {
        return Err(key_store_err!(
            InvalidData,
            "trusted peer file has an invalid format"
        ));
    };
    if header.get(..4) != Some(TRUSTED_PEERS_MAGIC.as_slice())
        || header.get(4) != Some(&FORMAT_VERSION)
    {
        return Err(key_store_err!(
            InvalidData,
            "trusted peer file has an invalid format"
        ));
    }
    let count_bytes = header
        .get(5..9)
        .ok_or_else(|| key_store_err!(InvalidData, "trusted peer file has an invalid format"))?;
    let count_bytes: [u8; 4] = count_bytes.try_into().map_err(|error| {
        key_store_err!(
            InvalidData,
            "trusted peer file has an invalid format",
            error,
        )
    })?;
    let count = u32::from_be_bytes(count_bytes);
    if count as usize > MAX_TRUSTED_PEERS {
        return Err(key_store_err!(
            InvalidData,
            "trusted peer count exceeds the configured limit"
        ));
    }
    let expected = 9usize
        .checked_add(
            (count as usize)
                .checked_mul(KEY_SIZE)
                .ok_or_else(|| key_store_err!(InvalidData, "trusted peer count is too large"))?,
        )
        .ok_or_else(|| key_store_err!(InvalidData, "trusted peer file is too large"))?;
    if bytes.len() != expected {
        return Err(key_store_err!(
            InvalidData,
            "trusted peer file is truncated"
        ));
    }
    let mut peers: Vec<Vec<u8>> = Vec::with_capacity(count as usize);
    for index in 0..count as usize {
        let start = 9usize
            .checked_add(
                index
                    .checked_mul(KEY_SIZE)
                    .ok_or_else(|| key_store_err!(InvalidData, "trusted peer file is too large"))?,
            )
            .ok_or_else(|| key_store_err!(InvalidData, "trusted peer file is too large"))?;
        let end = start
            .checked_add(KEY_SIZE)
            .ok_or_else(|| key_store_err!(InvalidData, "trusted peer file is too large"))?;
        let peer = bytes
            .get(start..end)
            .ok_or_else(|| key_store_err!(InvalidData, "trusted peer file is truncated"))?;
        if peers.iter().any(|known| known.as_slice() == peer) {
            return Err(key_store_err!(
                InvalidData,
                "trusted peer file contains a duplicate key"
            ));
        }
        peers.push(peer.to_vec());
    }
    Ok(peers)
}

fn validate_alias(alias: &str) -> Result<(), Error> {
    if alias.is_empty()
        || !alias
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(key_store_err!(
            InvalidAlias,
            "key-store aliases must be simple names"
        ));
    }
    Ok(())
}

fn validate_key(key: &[u8]) -> Result<(), Error> {
    if key.len() != KEY_SIZE {
        return Err(key_store_err!(
            InvalidData,
            "Noise static keys must contain 32 bytes"
        ));
    }
    Ok(())
}

fn parse_key_pair_record(
    bytes: &[u8],
    magic: &[u8; 4],
    invalid_format_message: &'static str,
) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let expected_len = 4 + 1 + KEY_SIZE + KEY_SIZE;
    if bytes.len() != expected_len {
        return Err(key_store_err!(InvalidData, invalid_format_message));
    }
    let Some(header) = bytes.get(..5) else {
        return Err(key_store_err!(InvalidData, invalid_format_message));
    };
    if header.get(..4) != Some(magic.as_slice()) || header.get(4) != Some(&FORMAT_VERSION) {
        return Err(key_store_err!(InvalidData, invalid_format_message));
    }
    let private = bytes
        .get(5..5 + KEY_SIZE)
        .ok_or_else(|| key_store_err!(InvalidData, invalid_format_message))?;
    let public = bytes
        .get(5 + KEY_SIZE..expected_len)
        .ok_or_else(|| key_store_err!(InvalidData, invalid_format_message))?;
    Ok((private.to_vec(), public.to_vec()))
}

/// Fuzz-only access to private record parsers, gated behind the `fuzzing`
/// feature so it never ships in the production API.
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzz_support {
    use super::{FORMAT_VERSION, IDENTITY_MAGIC, parse_key_pair_record, parse_trusted_peers};

    /// Mirrors `load_identity`/`load_device_credential`'s record parse.
    pub fn parse_key_pair_record_bytes(bytes: &[u8]) {
        let _result =
            parse_key_pair_record(bytes, IDENTITY_MAGIC, "identity has an invalid format");
    }

    /// Mirrors `load_trusted_peers`'s record parse.
    pub fn parse_trusted_peers_bytes(bytes: &[u8]) {
        let _result = parse_trusted_peers(bytes);
    }

    /// The on-disk format version, for harnesses that want to craft
    /// otherwise-valid records.
    pub const FORMAT_VERSION_BYTE: u8 = FORMAT_VERSION;
}

/// Creates missing root components one at a time. Each successful creation is
/// followed by syncing its parent, so a successful first write does not
/// acknowledge a newly created root entry before it is durable on Unix.
fn create_missing_root_directories(root: &Path) -> Result<(), Error> {
    let mut missing = Vec::new();
    let mut current = root;
    loop {
        match fs::symlink_metadata(current) {
            Ok(metadata) => {
                validate_directory_metadata(&metadata)?;
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(current.to_path_buf());
                current = current
                    .parent()
                    .ok_or_else(|| key_store_err!(InvalidData, "key-store root has no parent"))?;
            }
            Err(error) => return Err(io_error(error)),
        }
    }
    for directory in missing.iter().rev() {
        match fs::create_dir(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let metadata = fs::symlink_metadata(directory).map_err(io_error)?;
                validate_directory_metadata(&metadata)?;
            }
            Err(error) => return Err(io_error(error)),
        }
        let parent = directory
            .parent()
            .ok_or_else(|| key_store_err!(InvalidData, "key-store root has no parent"))?;
        sync_directory(parent).map_err(io_error)?;
    }
    Ok(())
}

fn validate_directory_metadata(metadata: &fs::Metadata) -> Result<(), Error> {
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(key_store_err!(
            InvalidData,
            "key-store root is not a directory"
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> io::Result<()> {
    // std does not expose a portable directory fsync on non-Unix targets.
    Ok(())
}

#[cfg(unix)]
fn set_private_file_options(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;

    options.mode(0o600);
}

#[cfg(not(unix))]
fn set_private_file_options(_options: &mut OpenOptions) {}

fn io_error(error: io::Error) -> Error {
    key_store_err!(Io, "key-store filesystem operation failed", error)
}

fn set_private_mode(path: &Path, directory: bool) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if directory { 0o700 } else { 0o600 };
        let mut permissions = fs::metadata(path).map_err(io_error)?.permissions();
        permissions.set_mode(mode);
        fs::set_permissions(path, permissions).map_err(io_error)?;
    }
    #[cfg(not(unix))]
    let _ = (path, directory);
    Ok(())
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_TEST_ROOT: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            loop {
                let path = std::env::temp_dir().join(format!(
                    "tau-key-store-{}-{}",
                    std::process::id(),
                    NEXT_TEST_ROOT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self { path },
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("failed to create key-store test directory: {error}"),
                }
            }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.path) {
                eprintln!(
                    "failed to clean up key-store test directory {}: {error}",
                    self.path.display()
                );
            }
        }
    }

    fn identity_record(identity: &NoiseKeyPair) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(4 + 1 + KEY_SIZE + KEY_SIZE);
        bytes.extend_from_slice(IDENTITY_MAGIC);
        bytes.push(FORMAT_VERSION);
        bytes.extend_from_slice(identity.private_key());
        bytes.extend_from_slice(identity.public_key());
        bytes
    }

    fn credential_record(credential: &DeviceCredential) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(4 + 1 + KEY_SIZE + KEY_SIZE);
        bytes.extend_from_slice(CREDENTIAL_MAGIC);
        bytes.push(FORMAT_VERSION);
        bytes.extend_from_slice(credential.device_static_key());
        bytes.extend_from_slice(credential.master_static_key());
        bytes
    }

    fn trusted_record(peers: &[&[u8]]) -> Vec<u8> {
        let count = u32::try_from(peers.len()).unwrap();
        let mut bytes = Vec::with_capacity(9 + peers.len() * KEY_SIZE);
        bytes.extend_from_slice(TRUSTED_PEERS_MAGIC);
        bytes.push(FORMAT_VERSION);
        bytes.extend_from_slice(&count.to_be_bytes());
        for peer in peers {
            bytes.extend_from_slice(peer);
        }
        bytes
    }

    fn write_fixture(store: &FileKeyStore, alias: &str, suffix: &str, bytes: &[u8]) {
        fs::write(store.path(alias, suffix).unwrap(), bytes).unwrap();
    }

    #[test]
    fn identities_credentials_and_trust_are_persistent() {
        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        let identity = store.load_or_create_identity("client").unwrap();
        assert_eq!(
            store
                .load_or_create_identity("client")
                .unwrap()
                .public_key(),
            identity.public_key()
        );

        let credential =
            DeviceCredential::new(identity.public_key().to_vec(), vec![7; KEY_SIZE]).unwrap();
        store.save_device_credential("client", &credential).unwrap();
        store
            .trust_peer("master", credential.device_static_key())
            .unwrap();

        let reopened = FileKeyStore::new(fixture.path());
        assert_eq!(
            reopened.load_device_credential("client").unwrap(),
            Some(credential)
        );
        assert_eq!(
            reopened.load_trusted_peers("master").unwrap(),
            vec![identity.public_key().to_vec()]
        );
    }

    #[test]
    fn aliases_cannot_escape_the_store_root() {
        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        for alias in ["", "../outside", "a/b", ".", "..", "space name", "a.n"] {
            assert_eq!(
                store.load_identity(alias).unwrap_err().kind(),
                ErrorKind::InvalidAlias,
                "alias should be rejected: {alias:?}"
            );
        }
    }

    #[test]
    fn first_write_creates_nested_root() {
        let fixture = TempDir::new();
        let root = fixture.path().join("first").join("second");
        let store = FileKeyStore::new(&root);

        let identity = store
            .load_or_create_identity("client")
            .expect("first identity write");
        assert!(root.is_dir(), "nested root was created");
        assert_eq!(
            store
                .load_identity("client")
                .expect("read nested identity")
                .expect("identity is present"),
            identity
        );
        // This verifies the creation path reaches publication. Power-loss
        // durability is provided by the Unix parent-directory syncs, not by
        // ordinary process-level tests.
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_root_is_rejected() {
        let fixture = TempDir::new();
        let root = fixture.path().join("key-store");
        let outside = fixture.path().join("outside");
        fs::create_dir(&outside).expect("create outside fixture");
        std::os::unix::fs::symlink(&outside, &root).expect("create root symlink fixture");
        let store = FileKeyStore::new(root);

        assert_eq!(
            store
                .load_identity("client")
                .expect_err("root symlink rejected")
                .kind(),
            ErrorKind::InvalidData
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_records_are_rejected() {
        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        let target = fixture.path().join("outside");
        fs::write(&target, b"not a key-store record").expect("write target fixture");
        std::os::unix::fs::symlink(&target, store.path("client", "identity").unwrap())
            .expect("create symlink fixture");

        assert_eq!(
            store
                .load_identity("client")
                .expect_err("symlink rejected")
                .kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn malformed_identity_records_are_rejected_without_panicking() {
        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        let identity = crypto::generate_noise_keypair().unwrap();
        let valid = identity_record(&identity);

        let mut bad_magic = valid.clone();
        bad_magic
            .get_mut(..4)
            .expect("identity record has a complete header")
            .copy_from_slice(b"BAD!");
        let mut bad_version = valid.clone();
        *bad_version
            .get_mut(4)
            .expect("identity record has a version byte") = FORMAT_VERSION + 1;
        let truncated = valid
            .get(..valid.len() - 1)
            .expect("identity record is non-empty")
            .to_vec();

        for (name, bytes) in [
            ("bad magic", bad_magic),
            ("bad version", bad_version),
            ("truncated", truncated),
        ] {
            write_fixture(&store, "client", "identity", &bytes);
            let result = catch_unwind(AssertUnwindSafe(|| store.load_identity("client")));
            assert!(result.is_ok(), "{name} identity record panicked");
            assert_eq!(
                result.unwrap().unwrap_err().kind(),
                ErrorKind::InvalidData,
                "{name} identity record should be invalid"
            );
        }
    }

    #[test]
    fn persisted_mismatched_identity_is_rejected_without_installing_state() {
        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        let identity = crypto::generate_noise_keypair().unwrap();
        let mut tampered = identity_record(&identity);
        *tampered
            .get_mut(5 + KEY_SIZE)
            .expect("identity record has a public key") ^= 1;
        write_fixture(&store, "client", "identity", &tampered);

        let path = store.path("client", "identity").unwrap();
        let before = fs::read(&path).unwrap();
        let result = catch_unwind(AssertUnwindSafe(|| store.load_or_create_identity("client")));
        assert!(result.is_ok(), "mismatched identity record panicked");
        assert_eq!(result.unwrap().unwrap_err().kind(), ErrorKind::Crypto);
        assert_eq!(fs::read(path).unwrap(), before);
    }

    #[test]
    fn malformed_credentials_are_rejected_without_panicking() {
        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        let credential = DeviceCredential::new(vec![1; KEY_SIZE], vec![2; KEY_SIZE]).unwrap();
        let valid = credential_record(&credential);

        let mut bad_magic = valid.clone();
        bad_magic
            .get_mut(..4)
            .expect("credential record has a complete header")
            .copy_from_slice(b"BAD!");
        let mut bad_version = valid.clone();
        *bad_version
            .get_mut(4)
            .expect("credential record has a version byte") = FORMAT_VERSION + 1;
        let truncated = valid
            .get(..valid.len() - 1)
            .expect("credential record is non-empty")
            .to_vec();

        for (name, bytes) in [
            ("bad magic", bad_magic),
            ("bad version", bad_version),
            ("truncated", truncated),
        ] {
            write_fixture(&store, "client", "credential", &bytes);
            let result = catch_unwind(AssertUnwindSafe(|| store.load_device_credential("client")));
            assert!(result.is_ok(), "{name} credential record panicked");
            assert_eq!(
                result.unwrap().unwrap_err().kind(),
                ErrorKind::InvalidData,
                "{name} credential record should be invalid"
            );
        }
    }

    #[test]
    fn malformed_trusted_peer_records_are_rejected_without_partial_state() {
        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        let peer = vec![3; KEY_SIZE];
        let valid = trusted_record(&[peer.as_slice()]);

        let mut bad_magic = valid.clone();
        bad_magic
            .get_mut(..4)
            .expect("trusted peer record has a complete header")
            .copy_from_slice(b"BAD!");
        let mut bad_version = valid.clone();
        *bad_version
            .get_mut(4)
            .expect("trusted peer record has a version byte") = FORMAT_VERSION + 1;
        let truncated = valid
            .get(..8)
            .expect("trusted peer record has a header")
            .to_vec();
        let mut oversized_count = TRUSTED_PEERS_MAGIC.to_vec();
        oversized_count.push(FORMAT_VERSION);
        oversized_count.extend_from_slice(&u32::MAX.to_be_bytes());
        let duplicate = trusted_record(&[peer.as_slice(), peer.as_slice()]);

        for (name, bytes) in [
            ("bad magic", bad_magic),
            ("bad version", bad_version),
            ("truncated", truncated),
            ("oversized count", oversized_count),
            ("duplicate", duplicate),
        ] {
            write_fixture(&store, "master", "trusted", &bytes);
            let result = catch_unwind(AssertUnwindSafe(|| store.load_trusted_peers("master")));
            assert!(result.is_ok(), "{name} trusted-peer record panicked");
            assert_eq!(
                result.unwrap().unwrap_err().kind(),
                ErrorKind::InvalidData,
                "{name} trusted-peer record should be invalid"
            );

            let before = fs::read(store.path("master", "trusted").unwrap()).unwrap();
            let trust_result = catch_unwind(AssertUnwindSafe(|| store.trust_peer("master", &peer)));
            assert!(trust_result.is_ok(), "{name} trust operation panicked");
            assert_eq!(
                trust_result.unwrap().unwrap_err().kind(),
                ErrorKind::InvalidData
            );
            assert_eq!(
                fs::read(store.path("master", "trusted").unwrap()).unwrap(),
                before,
                "{name} failure should not rewrite the trusted-peer file"
            );
        }
    }

    #[test]
    fn oversized_key_store_files_are_rejected_before_unbounded_read() {
        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        write_fixture(
            &store,
            "client",
            "identity",
            &vec![0; MAX_KEY_STORE_FILE_SIZE + 1],
        );

        assert_eq!(
            store.load_identity("client").unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn oversized_trusted_peer_files_are_rejected_before_decoding() {
        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        write_fixture(
            &store,
            "master",
            "trusted",
            &vec![0_u8; MAX_TRUSTED_FILE_SIZE as usize + 1],
        );

        let result = catch_unwind(AssertUnwindSafe(|| store.load_trusted_peers("master")));
        assert!(result.is_ok());
        assert_eq!(result.unwrap().unwrap_err().kind(), ErrorKind::InvalidData);
    }

    #[cfg(unix)]
    #[test]
    fn persisted_key_store_files_are_private() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = TempDir::new();
        let store = FileKeyStore::new(fixture.path());
        let identity = store.load_or_create_identity("client").unwrap();
        let credential =
            DeviceCredential::new(identity.public_key().to_vec(), vec![7; KEY_SIZE]).unwrap();
        store.save_device_credential("client", &credential).unwrap();
        store
            .trust_peer("master", credential.device_static_key())
            .unwrap();

        let directory_mode = fs::metadata(fixture.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(directory_mode, 0o700);
        for (alias, suffix) in [
            ("client", "identity"),
            ("client", "credential"),
            ("master", "trusted"),
        ] {
            let mode = fs::metadata(store.path(alias, suffix).unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "unexpected mode for {alias}.{suffix}");
        }
        assert!(
            fs::read_dir(fixture.path())
                .expect("read private fixture")
                .all(|entry| !entry
                    .expect("fixture entry")
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")),
            "successful writes clean up their owned temporary files"
        );
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            /// A non-empty alias made only of ASCII alphanumerics, `-`, and
            /// `_` is accepted and resolves to a path that stays a direct
            /// child of the store root.
            #[test]
            fn simple_aliases_are_accepted_and_stay_inside_the_root(
                alias in "[a-zA-Z0-9_-]{1,64}",
            ) {
                prop_assert!(validate_alias(&alias).is_ok());

                let fixture = TempDir::new();
                let store = FileKeyStore::new(fixture.path());
                let path = store.path(&alias, "identity").unwrap();
                prop_assert_eq!(path.parent(), Some(fixture.path()));
            }

            /// Any alias containing a character outside that set (including
            /// a path separator or `.`) is rejected.
            #[test]
            fn aliases_with_disallowed_characters_are_rejected(
                prefix in "[a-zA-Z0-9_-]{0,16}",
                bad_char in prop::char::range('\u{0}', '\u{7f}')
                    .prop_filter("must be disallowed in an alias", |c| {
                        !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                    }),
                suffix in "[a-zA-Z0-9_-]{0,16}",
            ) {
                let alias = format!("{prefix}{bad_char}{suffix}");
                prop_assert_eq!(
                    validate_alias(&alias).unwrap_err().kind(),
                    ErrorKind::InvalidAlias
                );
            }
        }
    }
}
