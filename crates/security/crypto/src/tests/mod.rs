use crate::prelude::*;

use crate::{DEVICE_ID_TAG, MASTER_ID_TAG, generate_noise_keypair, keys::derive_public_key};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sequential_key() -> StaticPublicKey {
    let mut bytes = [0; STATIC_KEY_LEN];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::try_from(index).unwrap();
    }
    StaticPublicKey::from_bytes(bytes)
}

#[test]
fn generated_keypair_public_key_matches_private_key() {
    let keypair = generate_noise_keypair().unwrap();
    assert_eq!(
        &derive_public_key(keypair.private_key()).unwrap(),
        keypair.public_key()
    );
}

#[test]
fn keypair_rejects_invalid_key_lengths() {
    let error = NoiseKeyPair::new(vec![0; 31], vec![0; 32]).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidKeyLength {
            expected: 32,
            actual: 31
        }
    );
    let error = NoiseKeyPair::new(vec![0; 32], vec![0; 33]).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidKeyLength {
            expected: 32,
            actual: 33
        }
    );
}

#[test]
fn keypair_rejects_mismatched_public_key() {
    let keypair = generate_noise_keypair().unwrap();
    let mut public = keypair.public_key().as_bytes().to_vec();
    *public.first_mut().unwrap() ^= 1;
    let error = NoiseKeyPair::new(keypair.private_key().to_vec(), public).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::KeyMismatch);
}

#[test]
fn keypair_round_trips_through_stored_parts() {
    let keypair = generate_noise_keypair().unwrap();
    let restored = NoiseKeyPair::new(
        keypair.private_key().to_vec(),
        keypair.public_key().as_bytes().to_vec(),
    )
    .unwrap();
    assert_eq!(restored, keypair);
    assert_eq!(restored.private_key(), keypair.private_key());
}

#[test]
fn keypair_debug_omits_private_key() {
    let private = [0xa5; STATIC_KEY_LEN];
    let public = derive_public_key(&private).unwrap();
    let keypair = NoiseKeyPair::new(private.to_vec(), public.as_bytes().to_vec()).unwrap();
    let debug = format!("{keypair:?}");
    assert!(debug.contains("NoiseKeyPair"));
    assert!(debug.contains(&hex(public.as_bytes())));
    assert!(!debug.contains("a5a5a5a5"));
    assert!(!debug.contains("165,"));
    assert!(!debug.contains("private"));
}

#[test]
fn public_key_try_from_rejects_wrong_length() {
    let error = StaticPublicKey::try_from([0_u8; 16].as_slice()).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidKeyLength {
            expected: 32,
            actual: 16
        }
    );
    let key = StaticPublicKey::try_from([7_u8; 32].as_slice()).unwrap();
    assert_eq!(key.as_ref(), [7_u8; 32].as_slice());
}

#[test]
fn fingerprint_tags_match_specification() {
    assert_eq!(MASTER_ID_TAG, b"tau:master-id:v1");
    assert_eq!(DEVICE_ID_TAG, b"tau:device-id:v1");
    assert_eq!(FingerprintDomain::MasterId.tag(), MASTER_ID_TAG);
    assert_eq!(FingerprintDomain::DeviceId.tag(), DEVICE_ID_TAG);
}

#[test]
fn fingerprints_match_sha256_of_tag_and_key_vectors() {
    let key = sequential_key();
    assert_eq!(
        hex(&key.fingerprint(FingerprintDomain::MasterId)),
        "cf2e805c08179442e6e0eca494e8f16c7720ed85ab197cf665f392d36b62d9af"
    );
    assert_eq!(
        hex(&key.fingerprint(FingerprintDomain::DeviceId)),
        "e2c7108322b39bb9931c331bb03884289eceb1046ff5654fe38b076361b454ee"
    );
}

#[test]
fn master_and_device_fingerprints_of_one_key_differ() {
    let key = *generate_noise_keypair().unwrap().public_key();
    assert_ne!(
        key.fingerprint(FingerprintDomain::MasterId),
        key.fingerprint(FingerprintDomain::DeviceId)
    );
    assert_eq!(FINGERPRINT_LEN, 32);
}

#[test]
fn key_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<NoiseKeyPair>();
    assert_send_sync::<StaticPublicKey>();
    assert_send_sync::<Error>();
}
