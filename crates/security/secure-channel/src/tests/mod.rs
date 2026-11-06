use crate::prelude::*;

use crypto::{FingerprintDomain, generate_noise_keypair};

use crate::frame::{MIN_DATA_FRAME_SIZE, decode_data, decode_handshake, encode_handshake};

fn established() -> (SecureChannel, SecureChannel) {
    let master = generate_noise_keypair().unwrap();
    let device = generate_noise_keypair().unwrap();
    let master_id = master.public_key().fingerprint(FingerprintDomain::MasterId);
    let client = ClientConfig::new(device, *master.public_key(), master_id);
    let mut client = ClientHandshake::new(client).unwrap();
    let mut server = ServerHandshake::new(ServerConfig::new(master)).unwrap();
    let second = server.receive(&client.start().unwrap()).unwrap().unwrap();
    let third = client.receive(&second).unwrap();
    assert!(server.receive(&third).unwrap().is_none());
    (client.finish().unwrap(), server.finish().unwrap())
}

#[test]
fn send_sequence_exhaustion_closes_the_channel() {
    let (client, _) = established();
    let (mut send, recv) = client.into_halves();
    send.next_sequence = u64::MAX;
    assert_eq!(
        send.encrypt(b"late").unwrap_err().kind(),
        ErrorKind::SequenceExhausted
    );
    assert!(recv.is_closed());
}

#[test]
fn data_frame_decoding_splits_sequence_from_ciphertext() {
    let mut frame = b"TAUD".to_vec();
    frame.extend_from_slice(&7_u64.to_be_bytes());
    frame.extend_from_slice(&[0xee; 16]);
    assert_eq!(frame.len(), MIN_DATA_FRAME_SIZE);
    let (sequence, ciphertext) = decode_data(&frame).unwrap();
    assert_eq!(sequence, 7);
    assert_eq!(ciphertext, [0xee; 16]);
}

#[test]
fn handshake_frame_encoding_round_trips() {
    let frame = encode_handshake(b"noise");
    assert_eq!(&frame, b"TAUH\x01noise");
    assert_eq!(decode_handshake(&frame).unwrap(), b"noise");
}
