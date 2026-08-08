#![forbid(unsafe_code)]

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crypto::NoiseKeyPair;

const IDENTITY_MAGIC: &[u8; 4] = b"TAUI";
const CREDENTIAL_MAGIC: &[u8; 4] = b"TAUC";
const TRUSTED_PEERS_MAGIC: &[u8; 4] = b"TAUT";
const FORMAT_VERSION: u8 = 1;
const KEY_SIZE: usize = 32;

error_base::define_error!(
    Error,
    ErrorKind,
    key_store_err {
        InvalidAlias,
        InvalidData,
        Io,
        Crypto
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
    pub fn new(device_static_key: Vec<u8>, master_static_key: Vec<u8>) -> Result<Self, Error> {
        validate_key(&device_static_key)?;
        validate_key(&master_static_key)?;
        Ok(Self {
            device_static_key,
            master_static_key,
        })
    }

    pub fn device_static_key(&self) -> &[u8] {
        &self.device_static_key
    }

    pub fn master_static_key(&self) -> &[u8] {
        &self.master_static_key
    }
}

/// Boundary for long-lived identities and paired-device credentials.
pub trait KeyStore: Send + Sync {
    fn load_identity(&self, alias: &str) -> Result<Option<NoiseKeyPair>, Error>;

    fn save_identity(&self, alias: &str, identity: &NoiseKeyPair) -> Result<(), Error>;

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

    fn load_device_credential(&self, alias: &str) -> Result<Option<DeviceCredential>, Error>;

    fn save_device_credential(
        &self,
        alias: &str,
        credential: &DeviceCredential,
    ) -> Result<(), Error>;

    fn load_trusted_peers(&self, alias: &str) -> Result<Vec<Vec<u8>>, Error>;

    fn trust_peer(&self, alias: &str, static_key: &[u8]) -> Result<(), Error>;
}

/// A small file-backed development key store.
///
/// Files are restricted to the current user where the platform supports file
/// modes. Production integrations should replace this implementation with an
/// OS-backed secret store; this implementation is intentionally explicit about
/// being a plaintext development fallback.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileKeyStore {
    root: PathBuf,
}

impl FileKeyStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, alias: &str, suffix: &str) -> Result<PathBuf, Error> {
        validate_alias(alias)?;
        Ok(self.root.join(format!("{alias}.{suffix}")))
    }

    fn read(&self, alias: &str, suffix: &str) -> Result<Option<Vec<u8>>, Error> {
        let path = self.path(alias, suffix)?;
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error(error)),
        }
    }

    fn write(&self, alias: &str, suffix: &str, bytes: &[u8]) -> Result<(), Error> {
        validate_alias(alias)?;
        fs::create_dir_all(&self.root).map_err(io_error)?;
        set_private_mode(&self.root, true)?;
        let path = self.path(alias, suffix)?;
        let temporary = path.with_extension(format!("{suffix}.{}.tmp", std::process::id()));
        fs::write(&temporary, bytes).map_err(io_error)?;
        set_private_mode(&temporary, false)?;
        fs::rename(&temporary, &path).map_err(io_error)
    }
}

impl KeyStore for FileKeyStore {
    fn load_identity(&self, alias: &str) -> Result<Option<NoiseKeyPair>, Error> {
        let Some(bytes) = self.read(alias, "identity")? else {
            return Ok(None);
        };
        if bytes.len() != 4 + 1 + KEY_SIZE + KEY_SIZE
            || &bytes[..4] != IDENTITY_MAGIC
            || bytes[4] != FORMAT_VERSION
        {
            return Err(key_store_err!(
                InvalidData,
                "persisted identity has an invalid format"
            ));
        }
        NoiseKeyPair::new(
            bytes[5..5 + KEY_SIZE].to_vec(),
            bytes[5 + KEY_SIZE..].to_vec(),
        )
        .map(Some)
        .map_err(|error| key_store_err!(Crypto, "persisted identity contains invalid keys", error,))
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
        if bytes.len() != 4 + 1 + KEY_SIZE + KEY_SIZE
            || &bytes[..4] != CREDENTIAL_MAGIC
            || bytes[4] != FORMAT_VERSION
        {
            return Err(key_store_err!(
                InvalidData,
                "paired device credential has an invalid format"
            ));
        }
        DeviceCredential::new(
            bytes[5..5 + KEY_SIZE].to_vec(),
            bytes[5 + KEY_SIZE..].to_vec(),
        )
        .map(Some)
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
        if bytes.len() < 4 + 1 + 4
            || &bytes[..4] != TRUSTED_PEERS_MAGIC
            || bytes[4] != FORMAT_VERSION
        {
            return Err(key_store_err!(
                InvalidData,
                "trusted peer file has an invalid format"
            ));
        }
        let count = u32::from_be_bytes(bytes[5..9].try_into().expect("checked header length"));
        let expected =
            9usize
                .checked_add((count as usize).checked_mul(KEY_SIZE).ok_or_else(|| {
                    key_store_err!(InvalidData, "trusted peer count is too large")
                })?)
                .ok_or_else(|| key_store_err!(InvalidData, "trusted peer file is too large"))?;
        if bytes.len() != expected {
            return Err(key_store_err!(
                InvalidData,
                "trusted peer file is truncated"
            ));
        }
        Ok(bytes[9..]
            .chunks_exact(KEY_SIZE)
            .map(ToOwned::to_owned)
            .collect())
    }

    fn trust_peer(&self, alias: &str, static_key: &[u8]) -> Result<(), Error> {
        validate_key(static_key)?;
        let mut peers = self.load_trusted_peers(alias)?;
        if peers.iter().any(|peer| peer == static_key) {
            return Ok(());
        }
        peers.push(static_key.to_vec());
        let count = u32::try_from(peers.len())
            .map_err(|_| key_store_err!(InvalidData, "too many trusted peers"))?;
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

pub mod prelude {
    pub use crate::{DeviceCredential, Error, ErrorKind, FileKeyStore, KeyStore};
}

pub mod re_exports {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_ROOT: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn identities_credentials_and_trust_are_persistent() {
        let root = std::env::temp_dir().join(format!(
            "tau-key-store-{}-{}",
            std::process::id(),
            NEXT_TEST_ROOT.fetch_add(1, Ordering::Relaxed)
        ));
        let store = FileKeyStore::new(&root);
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

        let reopened = FileKeyStore::new(&root);
        assert_eq!(
            reopened.load_device_credential("client").unwrap(),
            Some(credential)
        );
        assert_eq!(
            reopened.load_trusted_peers("master").unwrap(),
            vec![identity.public_key().to_vec()]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn aliases_cannot_escape_the_store_root() {
        let store = FileKeyStore::new("/tmp/tau-key-store-test");
        assert_eq!(
            store.load_identity("../outside").unwrap_err().kind(),
            ErrorKind::InvalidAlias
        );
    }
}
