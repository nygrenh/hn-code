use crate::prelude::*;

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

use proptest::prelude::*;

use crate::record;

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hn-code-key-store-unit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("failed to remove {}: {error}", self.0.display());
        }
    }
}

#[test]
fn open_removes_only_stale_temporaries() {
    let fixture = TempDir::new();
    let root = fixture.0.join("keys");
    let store = FileKeyStore::open(&root).unwrap();
    let stale = root.join(".provider-x.1.1.tmp");
    let fresh = root.join(".provider-x.1.2.tmp");
    fs::write(&stale, b"partial").unwrap();
    fs::write(&fresh, b"in flight").unwrap();
    let old = SystemTime::now() - Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(old)
        .unwrap();
    drop(store);

    FileKeyStore::open(&root).unwrap();
    assert!(!stale.exists(), "stale temporary is removed");
    assert!(fresh.exists(), "a concurrent writer's temporary is kept");
}

#[test]
fn tampered_identity_public_key_is_a_crypto_error() {
    let identity = crypto::generate_noise_keypair().unwrap();
    let mut bytes = record::encode_identity(&identity);
    if let Some(last) = bytes.last_mut() {
        *last ^= 1;
    }
    assert_eq!(
        record::decode_identity(&bytes).unwrap_err().kind(),
        ErrorKind::Crypto
    );
}

#[test]
fn record_kind_tag_must_match_the_alias_kind() {
    let identity = crypto::generate_noise_keypair().unwrap();
    let bytes = record::encode_identity(&identity);
    assert_eq!(
        record::decode_provider(&bytes).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        record::decode_credential(&bytes).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn credential_record_round_trips_and_rejects_truncation() {
    let credential = DeviceCredential::generate([3; 32]).unwrap();
    let bytes = record::encode_credential(&credential);
    assert_eq!(record::decode_credential(&bytes).unwrap(), credential);
    let truncated = bytes.get(..bytes.len() - 1).unwrap();
    assert_eq!(
        record::decode_credential(truncated).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

proptest! {
    #[test]
    fn arbitrary_record_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
        let _identity = record::decode_identity(&bytes);
        let _credential = record::decode_credential(&bytes);
        let _provider = record::decode_provider(&bytes);
    }

    #[test]
    fn parsed_aliases_never_contain_path_syntax(text in "\\PC{0,80}") {
        if let Ok(alias) = KeyAlias::parse(&text) {
            prop_assert!(!alias.as_str().contains(['/', '\\', '.']));
            prop_assert_eq!(alias.as_str(), text.as_str());
        }
    }

    #[test]
    fn generated_aliases_parse_back(profile in any::<[u8; 16]>(), master in any::<[u8; 32]>()) {
        let provider = KeyAlias::provider(&profile);
        let credential = KeyAlias::master_credential(&master);
        prop_assert_eq!(KeyAlias::parse(provider.as_str()).unwrap(), provider);
        prop_assert_eq!(KeyAlias::parse(credential.as_str()).unwrap(), credential);
    }
}
