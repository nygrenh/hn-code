use crate::prelude::*;

use std::{
    collections::BTreeMap,
    io,
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use super::backend::{BackendError, SecretBackend};

trait LockUnpoisoned<T> {
    fn lock_unpoisoned(&self) -> std::sync::MutexGuard<'_, T>;
}

impl<T> LockUnpoisoned<T> for Mutex<T> {
    fn lock_unpoisoned(&self) -> std::sync::MutexGuard<'_, T> {
        self.lock().unwrap()
    }
}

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
        *self.failure.lock_unpoisoned() = Some(failure);
    }

    fn take_failure(&self) -> Option<BackendError> {
        self.failure.lock_unpoisoned().take().map(|failure| {
            let source = Box::new(io::Error::other("injected native failure"));
            match failure {
                Failure::Locked => BackendError::Locked(source),
                Failure::Unavailable => BackendError::Unavailable(source),
                Failure::AccessDenied => BackendError::AccessDenied(source),
                Failure::Other => BackendError::Other(source),
            }
        })
    }

    fn insert(&self, account: &str, bytes: Vec<u8>) {
        self.records
            .lock_unpoisoned()
            .insert(("hn-code-test".to_owned(), account.to_owned()), bytes);
    }

    fn accounts(&self) -> Vec<String> {
        let records = self.records.lock_unpoisoned();
        records.keys().map(|(_, account)| account.clone()).collect()
    }
}

impl SecretBackend for MemoryBackend {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, BackendError> {
        if let Some(error) = self.take_failure() {
            return Err(error);
        }
        let value = self
            .records
            .lock_unpoisoned()
            .get(&(service.to_owned(), account.to_owned()))
            .cloned();
        if value.is_none() && self.delay_missing.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(value)
    }

    fn set(&self, service: &str, account: &str, secret: &[u8]) -> Result<(), BackendError> {
        if let Some(error) = self.take_failure() {
            return Err(error);
        }
        self.records
            .lock_unpoisoned()
            .insert((service.to_owned(), account.to_owned()), secret.to_vec());
        self.sets.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Result<bool, BackendError> {
        if let Some(error) = self.take_failure() {
            return Err(error);
        }
        Ok(self
            .records
            .lock_unpoisoned()
            .remove(&(service.to_owned(), account.to_owned()))
            .is_some())
    }

    fn accounts(&self, service: &str) -> Result<Vec<String>, BackendError> {
        if let Some(error) = self.take_failure() {
            return Err(error);
        }
        Ok(self
            .records
            .lock_unpoisoned()
            .keys()
            .filter(|(stored, _)| stored == service)
            .map(|(_, account)| account.clone())
            .collect())
    }
}

fn store() -> (OsKeyStore, Arc<MemoryBackend>) {
    let backend = Arc::new(MemoryBackend::default());
    let store = OsKeyStore::with_backend("hn-code-test", "abcd", backend.clone()).unwrap();
    (store, backend)
}

#[test]
fn os_store_round_trips_every_kind_under_namespaced_accounts() {
    let (store, backend) = store();
    let identity = KeyAlias::master_identity();
    let created = store.get_or_create_identity(&identity).unwrap();
    assert_eq!(store.get_identity(&identity).unwrap(), created);

    let credential_alias = KeyAlias::master_credential(&[9; 32]);
    let credential = DeviceCredential::generate([7; 32]).unwrap();
    store
        .put_device_credential(&credential_alias, &credential)
        .unwrap();
    assert_eq!(
        store.get_device_credential(&credential_alias).unwrap(),
        credential
    );

    let provider = KeyAlias::provider(&[1; 16]);
    store
        .put_provider_key(
            &provider,
            WriteOnlySecret::new(b"sk-test".to_vec()).unwrap(),
        )
        .unwrap();
    assert_eq!(
        store.get_provider_key(&provider).unwrap().expose(),
        b"sk-test"
    );

    assert!(
        backend
            .accounts()
            .contains(&"abcd/master-identity".to_owned())
    );
}

#[test]
fn os_store_missing_alias_and_delete_are_not_found() {
    let (store, _) = store();
    let alias = KeyAlias::provider(&[2; 16]);
    assert_eq!(
        store.get_provider_key(&alias).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        store.delete(&alias).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    store
        .put_provider_key(&alias, WriteOnlySecret::new(vec![1]).unwrap())
        .unwrap();
    store.delete(&alias).unwrap();
    assert_eq!(
        store.get_provider_key(&alias).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn os_store_lists_only_this_namespace_and_kind() {
    let (store, backend) = store();
    let first = KeyAlias::provider(&[1; 16]);
    let second = KeyAlias::provider_version(&[2; 16], 3);
    for alias in [&second, &first] {
        store
            .put_provider_key(alias, WriteOnlySecret::new(vec![1]).unwrap())
            .unwrap();
    }
    store
        .get_or_create_identity(&KeyAlias::master_identity())
        .unwrap();
    let foreign = KeyAlias::provider(&[3; 16]);
    backend.insert(&format!("other/{foreign}"), vec![1]);
    backend.insert("abcd/not-an-alias", vec![1]);
    backend.records.lock_unpoisoned().insert(
        ("other-service".to_owned(), format!("abcd/{foreign}")),
        vec![1],
    );
    assert_eq!(
        store.list(SecretKind::ProviderKey).unwrap(),
        vec![first, second]
    );
    assert_eq!(
        store.list(SecretKind::MasterIdentity).unwrap(),
        vec![KeyAlias::master_identity()]
    );
    assert!(store.list(SecretKind::DeviceCredential).unwrap().is_empty());
}

#[test]
fn os_store_list_failure_maps_to_a_semantic_kind() {
    let (store, backend) = store();
    backend.fail(Failure::Locked);
    assert_eq!(
        store.list(SecretKind::ProviderKey).unwrap_err().kind(),
        ErrorKind::Locked
    );
}

#[test]
fn os_store_debug_names_no_secret_material() {
    let (store, _) = store();
    let debug = format!("{store:?}");
    assert!(debug.contains("OsKeyStore") && debug.contains("<native credential store>"));
}

#[test]
fn os_store_backend_failures_map_to_semantic_kinds_with_sources() {
    let (store, backend) = store();
    let alias = KeyAlias::master_identity();
    for (failure, expected) in [
        (Failure::Locked, ErrorKind::Locked),
        (Failure::Unavailable, ErrorKind::Unavailable),
        (Failure::AccessDenied, ErrorKind::AccessDenied),
        (Failure::Other, ErrorKind::Io),
    ] {
        backend.fail(failure);
        let error = store.get_identity(&alias).unwrap_err();
        assert_eq!(error.kind(), expected);
        assert!(std::error::Error::source(&error).is_some());
    }
}

#[test]
fn os_store_rejects_oversized_and_malformed_records() {
    let (store, backend) = store();
    let alias = KeyAlias::master_identity();
    backend.insert(
        "abcd/master-identity",
        vec![0; crate::record::MAX_RECORD_LEN + 1],
    );
    assert_eq!(
        store.get_identity(&alias).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    backend.insert("abcd/master-identity", b"malformed".to_vec());
    assert_eq!(
        store.get_identity(&alias).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn os_store_rejects_invalid_service_and_namespace() {
    for (service, namespace) in [
        ("", "ns"),
        ("bad service", "ns"),
        ("svc", "a.b"),
        ("svc", "a/b"),
    ] {
        let error =
            OsKeyStore::with_backend(service, namespace, Arc::new(MemoryBackend::default()))
                .unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::InvalidAlias,
            "{service:?} {namespace:?}"
        );
    }
}

#[test]
fn os_store_concurrent_identity_creation_publishes_once() {
    let (store, backend) = store();
    backend.delay_missing.store(true, Ordering::SeqCst);
    let barrier = Arc::new(Barrier::new(3));
    let workers: Vec<_> = (0..2)
        .map(|_| {
            let store = store.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                store
                    .get_or_create_identity(&KeyAlias::master_identity())
                    .unwrap()
            })
        })
        .collect();
    barrier.wait();
    let keys: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    assert_eq!(keys.first(), keys.get(1));
    assert_eq!(backend.sets.load(Ordering::SeqCst), 1);
}

#[test]
fn os_store_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<OsKeyStore>();
}

#[cfg(not(target_os = "macos"))]
#[test]
fn os_store_is_unavailable_without_plaintext_fallback() {
    assert!(!OsKeyStore::is_supported());
    assert_eq!(
        OsKeyStore::new("hn-code-master", "abcd")
            .unwrap_err()
            .kind(),
        ErrorKind::Unavailable
    );
}
