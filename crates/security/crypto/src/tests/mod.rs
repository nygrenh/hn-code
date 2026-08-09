use crate::prelude::*;

use super::{derive_public_key, generate_noise_keypair};

const KEY_SIZE: usize = 32;

#[test]
fn generated_keypair_has_valid_lengths_and_corresponding_keys() {
    let keypair = generate_noise_keypair().expect("Noise keypair generation");

    assert_eq!(keypair.private_key().len(), KEY_SIZE);
    assert_eq!(keypair.public_key().len(), KEY_SIZE);
    assert_eq!(
        derive_public_key(keypair.private_key()).unwrap(),
        keypair.public_key()
    );
}

#[test]
fn keypair_rejects_invalid_key_lengths() {
    let error = NoiseKeyPair::new(vec![0; KEY_SIZE - 1], vec![0; KEY_SIZE]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidConfiguration);

    let error = NoiseKeyPair::new(vec![0; KEY_SIZE], vec![0; KEY_SIZE - 1]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidConfiguration);
}

#[test]
fn keypair_rejects_same_length_mismatched_public_key() {
    let keypair = generate_noise_keypair().expect("Noise keypair generation");
    let mut mismatched_public = keypair.public_key().to_vec();
    *mismatched_public
        .get_mut(0)
        .expect("generated public key has a first byte") ^= 1;

    let error = NoiseKeyPair::new(keypair.private_key().to_vec(), mismatched_public).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::InvalidConfiguration);
    assert_eq!(
        error.message(),
        "Noise static public key does not match the private key"
    );
}

#[test]
fn keypair_debug_and_mismatch_error_redact_private_material() {
    let private = vec![0xa5; KEY_SIZE];
    let public = derive_public_key(&private).expect("public key derivation");
    let keypair = NoiseKeyPair::new(private.clone(), public).expect("valid Noise keypair");
    let debug = format!("{keypair:?}");

    assert!(debug.contains("NoiseKeyPair"));
    assert!(debug.contains("public"));
    assert!(!debug.contains(&format!("{private:?}")));
    assert!(!debug.contains("private"));

    let error = NoiseKeyPair::new(private.clone(), vec![0x5a; KEY_SIZE]).unwrap_err();
    let error_debug = format!("{error:?}");
    let error_display = error.to_string();
    assert!(!error_debug.contains(&format!("{private:?}")));
    assert!(!error_display.contains(&format!("{private:?}")));
}

#[test]
fn valid_keypairs_construct_a_secure_noise_channel() {
    let initiator_keypair = generate_noise_keypair().expect("initiator keypair generation");
    let responder_keypair = generate_noise_keypair().expect("responder keypair generation");
    let params: crypto_base::snow::params::NoiseParams =
        NOISE_PROTOCOL.parse().expect("Noise protocol parameters");
    let mut initiator = crypto_base::snow::Builder::new(params.clone())
        .local_private_key(initiator_keypair.private_key())
        .build_initiator()
        .expect("initiator construction");
    let mut responder = crypto_base::snow::Builder::new(params)
        .local_private_key(responder_keypair.private_key())
        .build_responder()
        .expect("responder construction");
    let mut first = [0; 1024];
    let mut second = [0; 1024];
    let mut third = [0; 1024];
    let mut payload = [0; 1024];

    let first_len = initiator
        .write_message(&[], &mut first)
        .expect("first handshake message");
    responder
        .read_message(
            first
                .get(..first_len)
                .expect("first handshake message fits output buffer"),
            &mut payload,
        )
        .expect("first handshake message read");
    let second_len = responder
        .write_message(&[], &mut second)
        .expect("second handshake message");
    initiator
        .read_message(
            second
                .get(..second_len)
                .expect("second handshake message fits output buffer"),
            &mut payload,
        )
        .expect("second handshake message read");
    let third_len = initiator
        .write_message(&[], &mut third)
        .expect("third handshake message");
    responder
        .read_message(
            third
                .get(..third_len)
                .expect("third handshake message fits output buffer"),
            &mut payload,
        )
        .expect("third handshake message read");

    let mut initiator = initiator
        .into_transport_mode()
        .expect("initiator transport mode");
    let mut responder = responder
        .into_transport_mode()
        .expect("responder transport mode");
    let mut encrypted = [0; 1024];
    let mut decrypted = [0; 1024];
    let encrypted_len = initiator
        .write_message(b"secure payload", &mut encrypted)
        .expect("secure message write");
    let decrypted_len = responder
        .read_message(
            encrypted
                .get(..encrypted_len)
                .expect("encrypted message fits output buffer"),
            &mut decrypted,
        )
        .expect("secure message read");

    assert_eq!(
        decrypted
            .get(..decrypted_len)
            .expect("decrypted message fits output buffer"),
        b"secure payload"
    );
}
