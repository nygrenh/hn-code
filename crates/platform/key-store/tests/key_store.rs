//! Public-API tests for the file-backed key store.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Barrier,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use hn_code_key_store::{
    DeviceCredential, ErrorKind, FileKeyStore, KeyAlias, KeyStore, MAX_PROVIDER_SECRET_LEN,
    SecretKind, WriteOnlySecret,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hn-code-key-store-it-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).expect("create test fixture");
        Self(path)
    }

    fn keys(&self) -> PathBuf {
        self.0.join("keys")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        #[cfg(unix)]
        restore_modes(&self.0);
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("failed to remove {}: {error}", self.0.display());
        }
    }
}

#[cfg(unix)]
fn restore_modes(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                let _ignored = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
                restore_modes(&path);
            }
        }
    }
}

fn provider_secret(bytes: &[u8]) -> WriteOnlySecret {
    WriteOnlySecret::new(bytes.to_vec()).expect("test secret is in range")
}

fn record_path(store: &FileKeyStore, alias: &KeyAlias, suffix: &str) -> PathBuf {
    store.root().join(format!("{alias}.{suffix}"))
}

#[test]
fn every_secret_kind_round_trips_and_survives_reopen() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let identity_alias = KeyAlias::master_identity();
    let identity = store.get_or_create_identity(&identity_alias).unwrap();
    assert_eq!(
        store.get_or_create_identity(&identity_alias).unwrap(),
        identity
    );

    let credential_alias = KeyAlias::master_credential(&[0xab; 32]);
    let credential = DeviceCredential::generate([5; 32]).unwrap();
    store
        .put_device_credential(&credential_alias, &credential)
        .unwrap();
    let provider_alias = KeyAlias::provider(&[0x0f; 16]);
    store
        .put_provider_key(&provider_alias, provider_secret(b"sk-live"))
        .unwrap();

    let reopened = FileKeyStore::open(fixture.keys()).unwrap();
    assert_eq!(reopened.get_identity(&identity_alias).unwrap(), identity);
    assert_eq!(
        reopened.get_device_credential(&credential_alias).unwrap(),
        credential
    );
    assert_eq!(
        reopened.get_provider_key(&provider_alias).unwrap().expose(),
        b"sk-live"
    );
    assert!(record_path(&store, &identity_alias, "noise").is_file());
    assert!(record_path(&store, &credential_alias, "credential").is_file());
    assert!(record_path(&store, &provider_alias, "secret").is_file());
}

#[test]
fn separate_masters_get_separate_device_keypairs() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let first = DeviceCredential::generate([1; 32]).unwrap();
    let second = DeviceCredential::generate([2; 32]).unwrap();
    store
        .put_device_credential(&KeyAlias::master_credential(&[1; 32]), &first)
        .unwrap();
    store
        .put_device_credential(&KeyAlias::master_credential(&[2; 32]), &second)
        .unwrap();
    assert_ne!(
        first.device_keypair().public_key(),
        second.device_keypair().public_key()
    );
}

#[test]
fn missing_alias_is_typed_not_found_for_reads_and_deletes() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let provider = KeyAlias::provider(&[3; 16]);
    assert_eq!(
        store
            .get_identity(&KeyAlias::master_identity())
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        store
            .get_device_credential(&KeyAlias::master_credential(&[3; 32]))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        store.get_provider_key(&provider).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        store.delete(&provider).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn delete_removes_the_record() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let alias = KeyAlias::provider(&[4; 16]);
    store
        .put_provider_key(&alias, provider_secret(b"k"))
        .unwrap();
    store.delete(&alias).unwrap();
    assert_eq!(
        store.get_provider_key(&alias).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn list_returns_sorted_aliases_of_one_kind_and_skips_foreign_files() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let later = KeyAlias::provider_version(&[6; 16], 2);
    let earlier = KeyAlias::provider(&[5; 16]);
    for alias in [&later, &earlier] {
        store
            .put_provider_key(alias, provider_secret(b"k"))
            .unwrap();
    }
    store
        .get_or_create_identity(&KeyAlias::master_identity())
        .unwrap();
    fs::write(fixture.keys().join("notes.txt"), b"x").unwrap();
    fs::write(fixture.keys().join(format!("{earlier}.noise")), b"x").unwrap();
    fs::write(fixture.keys().join(format!(".{earlier}.1.1.tmp")), b"x").unwrap();
    assert_eq!(
        store.list(SecretKind::ProviderKey).unwrap(),
        vec![earlier.clone(), later]
    );
    assert_eq!(
        store.list(SecretKind::MasterIdentity).unwrap(),
        vec![KeyAlias::master_identity()]
    );
    store.delete(&earlier).unwrap();
    assert_eq!(store.list(SecretKind::ProviderKey).unwrap().len(), 1);
}

#[test]
fn overwrite_replaces_the_record_atomically_without_leftovers() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let alias = KeyAlias::provider(&[5; 16]);
    store
        .put_provider_key(&alias, provider_secret(b"old"))
        .unwrap();
    store
        .put_provider_key(&alias, provider_secret(b"new"))
        .unwrap();
    assert_eq!(store.get_provider_key(&alias).unwrap().expose(), b"new");
    let names: Vec<_> = fs::read_dir(store.root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec![format!("{alias}.secret")]);
}

#[test]
fn create_only_provider_write_never_overwrites() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let alias = KeyAlias::provider(&[0x55; 16]);
    store
        .put_provider_key_if_absent(&alias, provider_secret(b"first"))
        .unwrap();
    let error = store
        .put_provider_key_if_absent(&alias, provider_secret(b"second"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    assert_eq!(store.get_provider_key(&alias).unwrap().expose(), b"first");
}

#[test]
fn interrupted_write_leaves_the_previous_record_readable() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let alias = KeyAlias::provider(&[6; 16]);
    store
        .put_provider_key(&alias, provider_secret(b"committed"))
        .unwrap();
    // A crash between temp write and rename leaves only a partial temporary.
    fs::write(
        store.root().join(format!(".{alias}.999.0.tmp")),
        b"TAUK\x01\x03half",
    )
    .unwrap();
    let reopened = FileKeyStore::open(fixture.keys()).unwrap();
    assert_eq!(
        reopened.get_provider_key(&alias).unwrap().expose(),
        b"committed"
    );
}

#[test]
fn concurrent_identity_creation_yields_one_identity() {
    let fixture = TempDir::new();
    let store = Arc::new(FileKeyStore::open(fixture.keys()).unwrap());
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let store = store.clone();
            std::thread::spawn(move || {
                store
                    .get_or_create_identity(&KeyAlias::master_identity())
                    .unwrap()
            })
        })
        .collect();
    let identities: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    let stored = store.get_identity(&KeyAlias::master_identity()).unwrap();
    assert!(identities.iter().all(|identity| *identity == stored));
}

#[test]
fn concurrent_writes_into_one_store_publish_whole_records_without_leftovers() {
    const WRITERS: u8 = 8;
    const ROUNDS: u8 = 20;
    let fixture = TempDir::new();
    let shared = Arc::new(FileKeyStore::open(fixture.keys()).unwrap());
    // A second handle on the same directory has its own temporary names.
    let other = Arc::new(FileKeyStore::open(fixture.keys()).unwrap());
    let contended = KeyAlias::provider(&[0xC0; 16]);
    let workers: Vec<_> = (0..WRITERS)
        .map(|writer| {
            let store = if writer % 2 == 0 {
                shared.clone()
            } else {
                other.clone()
            };
            let contended = contended.clone();
            std::thread::spawn(move || {
                let own = KeyAlias::provider(&[writer; 16]);
                for round in 0..ROUNDS {
                    store
                        .put_provider_key(&contended, provider_secret(&[writer; 64]))
                        .unwrap();
                    store
                        .put_provider_key(&own, provider_secret(&[writer, round]))
                        .unwrap();
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }

    let winner = shared.get_provider_key(&contended).unwrap();
    let bytes = winner.expose();
    assert_eq!(bytes.len(), 64, "a whole record wins");
    assert!(
        bytes.iter().all(|byte| Some(byte) == bytes.first()),
        "no torn record"
    );
    for writer in 0..WRITERS {
        let own = shared
            .get_provider_key(&KeyAlias::provider(&[writer; 16]))
            .unwrap();
        assert_eq!(own.expose(), [writer, ROUNDS - 1]);
    }
    let names: Vec<_> = fs::read_dir(shared.root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), usize::from(WRITERS) + 1, "{names:?}");
    assert!(
        names.iter().all(|name| !name.starts_with('.')),
        "temporaries left: {names:?}"
    );
    #[cfg(unix)]
    for name in &names {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(shared.root().join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}

/// Runs `work` in rounds on eight threads until `rounds` or two seconds pass.
fn race(rounds: u32, work: impl Fn(usize) + Send + Sync + 'static) {
    const THREADS: usize = 8;
    let work = Arc::new(work);
    let start = Arc::new(Barrier::new(THREADS));
    let workers: Vec<_> = (0..THREADS)
        .map(|index| {
            let (work, start) = (work.clone(), start.clone());
            std::thread::spawn(move || {
                start.wait();
                let deadline = Instant::now() + Duration::from_secs(2);
                for _round in 0..rounds {
                    if Instant::now() >= deadline {
                        break;
                    }
                    work(index);
                }
            })
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|worker| worker.join()).collect();
    assert!(results.iter().all(Result::is_ok), "a worker failed");
}

#[test]
fn concurrent_opens_of_one_directory_all_succeed() {
    let fixture = TempDir::new();
    let root = fixture.keys();
    race(1000, move |_| {
        FileKeyStore::open(&root).unwrap();
    });
}

#[cfg(unix)]
#[test]
fn reads_during_replacement_and_deletion_succeed_or_report_not_found() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let replaced = KeyAlias::provider(&[1; 16]);
    let deleted = KeyAlias::provider(&[2; 16]);
    store
        .put_provider_key(&replaced, provider_secret(b"key"))
        .unwrap();
    let replaced_path = record_path(&store, &replaced, "secret");
    let deleted_path = record_path(&store, &deleted, "secret");
    let staged = fixture.0.join("staged");
    race(2000, move |index| {
        if index == 0 {
            // Renames without the store's fsyncs, which would make the race rare on disk.
            for target in [&replaced_path, &deleted_path] {
                fs::copy(&replaced_path, &staged).unwrap();
                fs::rename(&staged, target).unwrap();
            }
            fs::remove_file(&deleted_path).unwrap();
            return;
        }
        assert_eq!(store.get_provider_key(&replaced).unwrap().expose(), b"key");
        if let Err(error) = store.get_provider_key(&deleted) {
            assert_eq!(error.kind(), ErrorKind::NotFound, "{error:?}");
        }
    });
}

#[test]
fn aliases_reject_path_traversal_and_unsupported_shapes() {
    let long_hex = "0".repeat(64);
    for text in [
        "",
        "..",
        "../master-identity",
        "master-identity/../x",
        "keys/master-identity",
        "master-identity.noise",
        "provider-",
        "provider-0123",
        "provider-0123456789ABCDEF0123456789abcdef",
        "provider-../../../../etc/passwd/xxxxxxxxx",
        &format!("master-{long_hex}0"),
        &format!("master-{}", "g".repeat(64)),
        "trusted-peers",
        "Master-Identity",
    ] {
        assert_eq!(
            KeyAlias::parse(text).unwrap_err().kind(),
            ErrorKind::InvalidAlias,
            "{text:?} should be rejected"
        );
    }
    assert_eq!(
        KeyAlias::parse("master-identity").unwrap().kind(),
        SecretKind::MasterIdentity
    );
    assert_eq!(
        KeyAlias::parse(&format!("master-{long_hex}"))
            .unwrap()
            .kind(),
        SecretKind::DeviceCredential
    );
    let provider = KeyAlias::provider(&[0xab; 16]);
    assert_eq!(KeyAlias::parse(provider.as_str()).unwrap(), provider);
}

#[test]
fn alias_of_another_kind_is_rejected_before_io() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let provider = KeyAlias::provider(&[7; 16]);
    assert_eq!(
        store.get_identity(&provider).unwrap_err().kind(),
        ErrorKind::InvalidAlias
    );
    assert_eq!(
        store
            .put_provider_key(&KeyAlias::master_identity(), provider_secret(b"x"))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidAlias
    );
}

#[test]
fn provider_secret_length_is_bounded() {
    assert_eq!(
        WriteOnlySecret::new(Vec::new()).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        WriteOnlySecret::new(vec![1; MAX_PROVIDER_SECRET_LEN + 1])
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    drop(WriteOnlySecret::new(vec![1; MAX_PROVIDER_SECRET_LEN]).unwrap());
}

#[test]
fn debug_output_redacts_every_secret() {
    let fixture = TempDir::new();
    let store = FileKeyStore::open(fixture.keys()).unwrap();
    let alias = KeyAlias::provider(&[8; 16]);
    let secret = b"sk-super-secret-value";
    let write_only = provider_secret(secret);
    let write_debug = format!("{write_only:?}");
    store.put_provider_key(&alias, write_only).unwrap();
    let read_back = store.get_provider_key(&alias).unwrap();
    let read_debug = format!("{read_back:?}");

    let credential = DeviceCredential::generate([9; 32]).unwrap();
    let credential_debug = format!("{credential:?}");
    let private = format!("{:?}", credential.device_keypair().private_key());

    for debug in [&write_debug, &read_debug] {
        assert!(debug.contains("<redacted>"), "{debug}");
        assert!(!debug.contains("sk-super"), "{debug}");
        assert!(
            !debug.contains(&format!("{:?}", secret.as_slice())),
            "{debug}"
        );
    }
    assert!(!credential_debug.contains(&private), "{credential_debug}");
    assert!(!format!("{store:?}").contains("sk-super"));
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn mode(path: &Path) -> u32 {
        fs::metadata(path)
            .expect("stat test path")
            .permissions()
            .mode()
            & 0o777
    }

    #[test]
    fn created_directory_and_records_are_private() {
        let fixture = TempDir::new();
        let root = fixture.keys().join("nested");
        let store = FileKeyStore::open(&root).unwrap();
        let alias = KeyAlias::provider(&[1; 16]);
        store
            .put_provider_key(&alias, provider_secret(b"k"))
            .unwrap();
        store
            .get_or_create_identity(&KeyAlias::master_identity())
            .unwrap();
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&fixture.keys()), 0o700);
        assert_eq!(mode(&record_path(&store, &alias, "secret")), 0o600);
        assert_eq!(
            mode(&record_path(&store, &KeyAlias::master_identity(), "noise")),
            0o600
        );
    }

    #[test]
    fn open_rejects_a_group_or_world_accessible_directory() {
        let fixture = TempDir::new();
        fs::create_dir(fixture.keys()).unwrap();
        for bad in [0o755, 0o750, 0o701, 0o707] {
            fs::set_permissions(fixture.keys(), fs::Permissions::from_mode(bad)).unwrap();
            assert_eq!(
                FileKeyStore::open(fixture.keys()).unwrap_err().kind(),
                ErrorKind::InsecurePermissions,
                "mode {bad:o}"
            );
            assert_eq!(mode(&fixture.keys()), bad, "permissions are not repaired");
        }
    }

    #[test]
    fn operations_reject_a_directory_loosened_after_open() {
        let fixture = TempDir::new();
        let store = FileKeyStore::open(fixture.keys()).unwrap();
        fs::set_permissions(fixture.keys(), fs::Permissions::from_mode(0o755)).unwrap();
        let alias = KeyAlias::provider(&[2; 16]);
        assert_eq!(
            store
                .put_provider_key(&alias, provider_secret(b"k"))
                .unwrap_err()
                .kind(),
            ErrorKind::InsecurePermissions
        );
        assert_eq!(
            store.get_provider_key(&alias).unwrap_err().kind(),
            ErrorKind::InsecurePermissions
        );
    }

    #[test]
    fn records_with_open_permissions_are_rejected() {
        let fixture = TempDir::new();
        let store = FileKeyStore::open(fixture.keys()).unwrap();
        let alias = KeyAlias::provider(&[3; 16]);
        store
            .put_provider_key(&alias, provider_secret(b"k"))
            .unwrap();
        let path = record_path(&store, &alias, "secret");
        for bad in [0o644, 0o640, 0o604] {
            fs::set_permissions(&path, fs::Permissions::from_mode(bad)).unwrap();
            assert_eq!(
                store.get_provider_key(&alias).unwrap_err().kind(),
                ErrorKind::InsecurePermissions,
                "mode {bad:o}"
            );
        }
    }

    #[test]
    fn symlinked_root_and_records_are_rejected() {
        let fixture = TempDir::new();
        let real = fixture.0.join("real");
        fs::create_dir(&real).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&real, fixture.keys()).unwrap();
        assert_eq!(
            FileKeyStore::open(fixture.keys()).unwrap_err().kind(),
            ErrorKind::InsecurePermissions
        );

        let store = FileKeyStore::open(&real).unwrap();
        let outside = fixture.0.join("outside");
        fs::write(&outside, b"x").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o600)).unwrap();
        let alias = KeyAlias::master_identity();
        symlink(&outside, record_path(&store, &alias, "noise")).unwrap();
        assert_eq!(
            store.get_identity(&alias).unwrap_err().kind(),
            ErrorKind::InsecurePermissions
        );
    }

    #[test]
    fn root_that_is_a_file_is_rejected() {
        let fixture = TempDir::new();
        fs::write(fixture.keys(), b"not a dir").unwrap();
        let error = FileKeyStore::open(fixture.keys()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InsecurePermissions);
    }

    #[test]
    fn corrupt_and_oversized_records_are_invalid_data() {
        let fixture = TempDir::new();
        let store = FileKeyStore::open(fixture.keys()).unwrap();
        let alias = KeyAlias::provider(&[4; 16]);
        let path = record_path(&store, &alias, "secret");
        let write_private = |bytes: &[u8]| -> io::Result<()> {
            fs::write(&path, bytes)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
        };
        for bytes in [
            b"".to_vec(),
            b"TAUK".to_vec(),
            b"TAUK\x02\x03key".to_vec(),
            b"TAUK\x01\x01key".to_vec(),
            b"TAUK\x01\x03".to_vec(),
            vec![0; MAX_PROVIDER_SECRET_LEN + 7],
        ] {
            write_private(&bytes).unwrap();
            assert_eq!(
                store.get_provider_key(&alias).unwrap_err().kind(),
                ErrorKind::InvalidData,
                "{} bytes",
                bytes.len()
            );
        }
    }
}

#[test]
fn file_key_store_is_object_safe_send_and_sync() {
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<FileKeyStore>();
    assert_send_sync::<dyn KeyStore>();
    let fixture = TempDir::new();
    let store: Arc<dyn KeyStore> = Arc::new(FileKeyStore::open(fixture.keys()).unwrap());
    assert_eq!(
        store
            .get_identity(&KeyAlias::master_identity())
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
}
