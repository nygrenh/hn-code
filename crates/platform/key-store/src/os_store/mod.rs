use crate::prelude::*;

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard},
};

use zeroize::Zeroizing;

use crate::{
    record::{MAX_RECORD_LEN, RecordBytes},
    store::{WriteMode, sealed::Backend},
};

use backend::{BackendError, SecretBackend, native_backend};

mod backend;
#[cfg(test)]
mod tests;

const MAX_IDENTIFIER_LEN: usize = 128;

/// A [`KeyStore`] backed by the operating system's secret service.
///
/// macOS uses the user's Keychain. Other targets return
/// [`ErrorKind::Unavailable`] from [`OsKeyStore::new`]; hn-code never falls back to
/// plaintext silently. Records live under `service` with account
/// `<namespace>/<alias>` (the master uses service `hn-code-master` and its
/// `master_id` hex as namespace).
///
/// Blocking: calls may wait on an OS unlock prompt; run them on a blocking
/// pool. Dropping a blocked caller does not cancel the prompt. Create-if-absent
/// is serialized within this process only; separate processes must not create
/// the same alias concurrently.
#[derive(Clone)]
pub struct OsKeyStore {
    service: Arc<str>,
    namespace: Arc<str>,
    backend: Arc<dyn SecretBackend>,
    create_lock: Arc<Mutex<()>>,
}

impl OsKeyStore {
    /// Opens the native secret service.
    ///
    /// `service` is a non-empty ASCII identifier (letters, digits, `.`, `-`,
    /// `_`, at most 128 bytes); `namespace` additionally excludes `.`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidAlias`] for an invalid service or namespace,
    /// [`ErrorKind::Unavailable`] when this build has no native adapter. No
    /// secret-store I/O happens here.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub fn new(service: &str, namespace: &str) -> Result<Self, Error> {
        Self::with_backend(service, namespace, native_backend()?)
    }

    /// Whether this build includes a native adapter.
    #[must_use]
    pub const fn is_supported() -> bool {
        cfg!(target_os = "macos")
    }

    fn with_backend(
        service: &str,
        namespace: &str,
        backend: Arc<dyn SecretBackend>,
    ) -> Result<Self, Error> {
        validate_identifier(service, true)?;
        validate_identifier(namespace, false)?;
        Ok(Self {
            service: Arc::from(service),
            namespace: Arc::from(namespace),
            backend,
            create_lock: Arc::new(Mutex::new(())),
        })
    }

    fn account(&self, alias: &KeyAlias) -> String {
        format!("{}/{alias}", self.namespace)
    }

    fn lock_creation(&self) -> Result<MutexGuard<'_, ()>, Error> {
        self.create_lock.lock().map_err(|error| {
            let source = std::io::Error::other(error.to_string());
            key_store_err!(Unavailable, "native credential coordination failed", source)
        })
    }
}

impl fmt::Debug for OsKeyStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OsKeyStore")
            .field("service", &self.service)
            .field("namespace", &self.namespace)
            .field("backend", &"<native credential store>")
            .finish()
    }
}

impl Backend for OsKeyStore {
    fn read_record(&self, alias: &KeyAlias) -> Result<RecordBytes, Error> {
        match self.backend.get(&self.service, &self.account(alias)) {
            Ok(Some(bytes)) => {
                let bytes = Zeroizing::new(bytes);
                if bytes.len() > MAX_RECORD_LEN {
                    return Err(key_store_err!(
                        InvalidData,
                        "key-store record exceeds the size limit"
                    ));
                }
                Ok(bytes)
            }
            Ok(None) => Err(key_store_err!(NotFound, "key-store alias not found")),
            Err(error) => Err(platform_error(error)),
        }
    }

    fn write_record(&self, alias: &KeyAlias, bytes: &[u8], mode: WriteMode) -> Result<(), Error> {
        if bytes.len() > MAX_RECORD_LEN {
            return Err(key_store_err!(
                InvalidData,
                "key-store record exceeds the size limit"
            ));
        }
        let account = self.account(alias);
        let _guard = match mode {
            WriteMode::Replace => None,
            WriteMode::CreateNew => {
                let guard = self.lock_creation()?;
                if self
                    .backend
                    .get(&self.service, &account)
                    .map_err(platform_error)?
                    .map(Zeroizing::new)
                    .is_some()
                {
                    return Err(key_store_err!(
                        AlreadyExists,
                        "key-store record already exists"
                    ));
                }
                Some(guard)
            }
        };
        self.backend
            .set(&self.service, &account, bytes)
            .map_err(platform_error)
    }

    fn delete_record(&self, alias: &KeyAlias) -> Result<(), Error> {
        match self.backend.delete(&self.service, &self.account(alias)) {
            Ok(true) => Ok(()),
            Ok(false) => Err(key_store_err!(NotFound, "key-store alias not found")),
            Err(error) => Err(platform_error(error)),
        }
    }

    fn list_records(&self) -> Result<Vec<KeyAlias>, Error> {
        let prefix = format!("{}/", self.namespace);
        Ok(self
            .backend
            .accounts(&self.service)
            .map_err(platform_error)?
            .iter()
            .filter_map(|account| account.strip_prefix(&prefix))
            .filter_map(|alias| KeyAlias::parse(alias).ok())
            .collect())
    }
}

impl KeyStore for OsKeyStore {}

fn platform_error(error: BackendError) -> Error {
    match error {
        error @ BackendError::Locked(_) => {
            key_store_err!(Locked, "native credential store is locked", error)
        }
        error @ BackendError::Unavailable(_) => {
            key_store_err!(Unavailable, "native credential store is unavailable", error)
        }
        error @ BackendError::AccessDenied(_) => {
            key_store_err!(AccessDenied, "native credential access was denied", error)
        }
        error @ BackendError::Other(_) => {
            key_store_err!(Io, "native credential operation failed", error)
        }
    }
}

fn validate_identifier(text: &str, allow_dot: bool) -> Result<(), Error> {
    let valid_byte = |byte: u8| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') || (allow_dot && byte == b'.')
    };
    if text.is_empty() || text.len() > MAX_IDENTIFIER_LEN || !text.bytes().all(valid_byte) {
        return Err(key_store_err!(
            InvalidAlias,
            "native credential service or namespace is invalid"
        ));
    }
    Ok(())
}
