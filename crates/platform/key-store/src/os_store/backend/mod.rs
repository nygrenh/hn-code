//! Native secret-service adapters behind a small byte-level trait.
use crate::prelude::*;

use std::{fmt, sync::Arc};

pub(super) type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub(super) trait SecretBackend: Send + Sync {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, BackendError>;
    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), BackendError>;
    /// Returns `false` when nothing was stored under `account`.
    fn delete(&self, service: &str, account: &str) -> Result<bool, BackendError>;
    /// Every account stored under `service`; no secret is loaded.
    fn accounts(&self, service: &str) -> Result<Vec<String>, BackendError>;
}

#[derive(Debug)]
#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(dead_code, reason = "constructed by native adapters and tests")
)]
pub(super) enum BackendError {
    Locked(BoxError),
    Unavailable(BoxError),
    AccessDenied(BoxError),
    Other(BoxError),
}

impl fmt::Display for BackendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Locked(_) => "native credential store is locked",
            Self::Unavailable(_) => "native credential store is unavailable",
            Self::AccessDenied(_) => "native credential access was denied",
            Self::Other(_) => "native credential operation failed",
        })
    }
}

impl std::error::Error for BackendError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Locked(source)
            | Self::Unavailable(source)
            | Self::AccessDenied(source)
            | Self::Other(source) => Some(source.as_ref()),
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn native_backend() -> Result<Arc<dyn SecretBackend>, Error> {
    Ok(Arc::new(MacOsKeychain))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn native_backend() -> Result<Arc<dyn SecretBackend>, Error> {
    Err(key_store_err!(
        Unavailable,
        "native credential storage is unavailable on this platform"
    ))
}

#[cfg(target_os = "macos")]
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25_300;

#[cfg(target_os = "macos")]
struct MacOsKeychain;

#[cfg(target_os = "macos")]
impl SecretBackend for MacOsKeychain {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, BackendError> {
        match security_framework::passwords::get_generic_password(service, account) {
            Ok(secret) => Ok(Some(secret)),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(classify_macos_error(error)),
        }
    }

    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), BackendError> {
        security_framework::passwords::set_generic_password(service, account, secret)
            .map_err(classify_macos_error)
    }

    fn delete(&self, service: &str, account: &str) -> Result<bool, BackendError> {
        match security_framework::passwords::delete_generic_password(service, account) {
            Ok(()) => Ok(true),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(false),
            Err(error) => Err(classify_macos_error(error)),
        }
    }

    fn accounts(&self, service: &str) -> Result<Vec<String>, BackendError> {
        use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(service)
            .load_attributes(true)
            .limit(Limit::All)
            .search();
        let results = match found {
            Ok(results) => results,
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => return Ok(Vec::new()),
            Err(error) => return Err(classify_macos_error(error)),
        };
        Ok(results
            .iter()
            .filter_map(security_framework::item::SearchResult::simplify_dict)
            .filter_map(|mut attributes| attributes.remove(ACCOUNT_ATTRIBUTE))
            .collect())
    }
}

/// The `kSecAttrAccount` attribute key.
#[cfg(target_os = "macos")]
const ACCOUNT_ATTRIBUTE: &str = "acct";

#[cfg(target_os = "macos")]
fn classify_macos_error(error: security_framework::base::Error) -> BackendError {
    match error.code() {
        -25_308 => BackendError::Locked(Box::new(error)),
        -25_293 | -128 => BackendError::AccessDenied(Box::new(error)),
        -25_295..=-25_294 | -25_291 => BackendError::Unavailable(Box::new(error)),
        _ => BackendError::Other(Box::new(error)),
    }
}
