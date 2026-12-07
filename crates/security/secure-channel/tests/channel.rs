//! Public-API tests for the Noise XX handshake and split channel halves.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]

use std::{sync::mpsc, thread, time::Duration};

use crypto::{FingerprintDomain, generate_noise_keypair};
use hn_code_secure_channel::{
    ChannelPrologue, ClientConfig, ClientHandshake, ErrorKind, HandshakeRole, MAX_DATA_FRAME_SIZE,
    MAX_HANDSHAKE_FRAME_SIZE, MAX_PLAINTEXT_SIZE, PROLOGUE_LABEL, PROLOGUE_LEN, RecvHalf,
    SecureChannel, SendHalf, ServerConfig, ServerHandshake,
    re_exports::{NoiseKeyPair, StaticPublicKey},
};

const JOIN_DEADLINE: Duration = Duration::from_secs(10);

struct Fixture {
    master: NoiseKeyPair,
    device: NoiseKeyPair,
}

impl Fixture {
    fn new() -> Self {
        Self {
            master: generate_noise_keypair().unwrap(),
            device: generate_noise_keypair().unwrap(),
        }
    }

    fn master_id(&self) -> [u8; 32] {
        self.master
            .public_key()
            .fingerprint(FingerprintDomain::MasterId)
    }

    fn client(&self) -> ClientConfig {
        ClientConfig::new(
            self.device.clone(),
            *self.master.public_key(),
            self.master_id(),
        )
    }

    fn server(&self) -> ServerConfig {
        ServerConfig::new(self.master.clone())
    }
}

fn other_key() -> StaticPublicKey {
    *generate_noise_keypair().unwrap().public_key()
}

fn handshake(client: ClientConfig, server: ServerConfig) -> (SecureChannel, SecureChannel) {
    let mut client = ClientHandshake::new(client).unwrap();
    let mut server = ServerHandshake::new(server).unwrap();
    let first = client.start().unwrap();
    let second = server.receive(&first).unwrap().unwrap();
    let third = client.receive(&second).unwrap();
    assert!(server.receive(&third).unwrap().is_none());
    (client.finish().unwrap(), server.finish().unwrap())
}

fn established() -> (SecureChannel, SecureChannel) {
    let fixture = Fixture::new();
    handshake(fixture.client(), fixture.server())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn frame_limits_match_protocol_specification() {
    assert_eq!(MAX_PLAINTEXT_SIZE, 65_511);
    assert_eq!(MAX_DATA_FRAME_SIZE, 65_539);
    assert_eq!(MAX_HANDSHAKE_FRAME_SIZE, 65_540);
}

#[test]
fn prologue_is_label_followed_by_master_id() {
    let master_id = [0x42; 32];
    let prologue = ChannelPrologue::for_master_id(master_id);
    assert_eq!(PROLOGUE_LABEL, b"hn-code/noise/1\0");
    assert_eq!(PROLOGUE_LEN, 48);
    assert_eq!(&prologue.as_bytes()[..PROLOGUE_LABEL.len()], PROLOGUE_LABEL);
    assert_eq!(&prologue.as_bytes()[PROLOGUE_LABEL.len()..], &master_id);
    assert_eq!(prologue.master_id(), master_id);

    let fixture = Fixture::new();
    assert_eq!(
        ChannelPrologue::for_master_key(fixture.master.public_key()).master_id(),
        fixture.master_id()
    );
    assert_eq!(fixture.server().prologue(), fixture.client().prologue());
}

#[test]
fn handshake_authenticates_both_peers_and_round_trips_both_directions() {
    let fixture = Fixture::new();
    let (mut client, mut server) = handshake(fixture.client(), fixture.server());
    assert_eq!(client.role(), HandshakeRole::Client);
    assert_eq!(server.role(), HandshakeRole::Server);
    assert_eq!(client.peer_key(), fixture.master.public_key());
    assert_eq!(server.peer_key(), fixture.device.public_key());
    assert_eq!(client.handshake_hash(), server.handshake_hash());

    let frame = client.encrypt(b"to master").unwrap();
    assert!(!frame.windows(9).any(|window| window == b"to master"));
    assert_eq!(server.decrypt(&frame).unwrap(), b"to master");
    let frame = server.encrypt(b"to device").unwrap();
    assert_eq!(client.decrypt(&frame).unwrap(), b"to device");
    assert_eq!(client.decrypt(&server.encrypt(b"").unwrap()).unwrap(), b"");
}

#[test]
fn client_rejects_wrong_pinned_master_key_before_revealing_its_static_key() {
    let fixture = Fixture::new();
    let client = ClientConfig::new(fixture.device.clone(), other_key(), fixture.master_id());
    let mut client = ClientHandshake::new(client).unwrap();
    let mut server = ServerHandshake::new(fixture.server()).unwrap();
    let second = server.receive(&client.start().unwrap()).unwrap().unwrap();

    assert_eq!(
        client.receive(&second).unwrap_err().kind(),
        ErrorKind::PeerKeyMismatch
    );
    assert_eq!(client.finish().unwrap_err().kind(), ErrorKind::Handshake);
    assert_eq!(server.finish().unwrap_err().kind(), ErrorKind::NotReady);
}

#[test]
fn wrong_prologue_master_id_fails_handshake() {
    let fixture = Fixture::new();
    let client = ClientConfig::new(
        fixture.device.clone(),
        *fixture.master.public_key(),
        [0x99; 32],
    );
    let mut client = ClientHandshake::new(client).unwrap();
    let mut server = ServerHandshake::new(fixture.server()).unwrap();
    let second = server.receive(&client.start().unwrap()).unwrap().unwrap();

    assert_eq!(
        client.receive(&second).unwrap_err().kind(),
        ErrorKind::PrologueMismatch
    );
    assert_eq!(client.finish().unwrap_err().kind(), ErrorKind::Handshake);
    assert_eq!(server.finish().unwrap_err().kind(), ErrorKind::NotReady);
}

#[test]
fn server_rejects_client_key_that_differs_from_its_pin() {
    let fixture = Fixture::new();
    let mut client = ClientHandshake::new(fixture.client()).unwrap();
    let mut server = ServerHandshake::new(fixture.server().pin_client_key(other_key())).unwrap();
    let second = server.receive(&client.start().unwrap()).unwrap().unwrap();
    let third = client.receive(&second).unwrap();

    assert_eq!(
        server.receive(&third).unwrap_err().kind(),
        ErrorKind::PeerKeyMismatch
    );
    assert_eq!(server.finish().unwrap_err().kind(), ErrorKind::Handshake);
}

#[test]
fn server_accepts_client_key_that_matches_its_pin() {
    let fixture = Fixture::new();
    let server = fixture
        .server()
        .pin_client_key(*fixture.device.public_key());
    let (_, server) = handshake(fixture.client(), server);
    assert_eq!(server.peer_key(), fixture.device.public_key());
}

#[test]
fn failed_handshake_is_poisoned_and_yields_no_channel() {
    let fixture = Fixture::new();
    let mut client = ClientHandshake::new(fixture.client()).unwrap();
    let mut server = ServerHandshake::new(fixture.server()).unwrap();
    let second = server.receive(&client.start().unwrap()).unwrap().unwrap();
    let mut tampered = second.clone();
    *tampered.last_mut().unwrap() ^= 1;

    assert_eq!(
        client.receive(&tampered).unwrap_err().kind(),
        ErrorKind::PrologueMismatch
    );
    // The genuine message is no longer accepted after a failure.
    assert_eq!(
        client.receive(&second).unwrap_err().kind(),
        ErrorKind::Handshake
    );
    assert_eq!(client.finish().unwrap_err().kind(), ErrorKind::Handshake);
}

#[test]
fn malformed_handshake_frames_are_rejected_and_poison_the_handshake() {
    let fixture = Fixture::new();
    let oversized = {
        let mut frame = b"TAUH\x01".to_vec();
        frame.resize(MAX_HANDSHAKE_FRAME_SIZE + 1, 0);
        frame
    };
    for frame in [
        Vec::new(),
        b"TAUH".to_vec(),
        b"NOPE\x01payload".to_vec(),
        b"TAUH\x02payload".to_vec(),
        oversized,
    ] {
        let mut server = ServerHandshake::new(fixture.server()).unwrap();
        assert_eq!(
            server.receive(&frame).unwrap_err().kind(),
            ErrorKind::InvalidHandshakeFrame
        );
        let first = ClientHandshake::new(fixture.client())
            .unwrap()
            .start()
            .unwrap();
        assert_eq!(
            server.receive(&first).unwrap_err().kind(),
            ErrorKind::Handshake
        );
        assert_eq!(server.finish().unwrap_err().kind(), ErrorKind::Handshake);
    }
}

#[test]
fn handshake_calls_out_of_order_are_rejected() {
    let fixture = Fixture::new();
    let mut client = ClientHandshake::new(fixture.client()).unwrap();
    assert_eq!(
        client.receive(b"TAUH\x01").unwrap_err().kind(),
        ErrorKind::InvalidHandshakeFrame
    );

    let mut client = ClientHandshake::new(fixture.client()).unwrap();
    client.start().unwrap();
    assert_eq!(
        client.start().unwrap_err().kind(),
        ErrorKind::InvalidHandshakeFrame
    );

    let client = ClientHandshake::new(fixture.client()).unwrap();
    assert_eq!(client.finish().unwrap_err().kind(), ErrorKind::NotReady);
    let server = ServerHandshake::new(fixture.server()).unwrap();
    assert_eq!(server.finish().unwrap_err().kind(), ErrorKind::NotReady);
}

fn assert_replay_closes(sender: &mut SecureChannel, receiver: &mut SecureChannel) {
    let first = sender.encrypt(b"first").unwrap();
    assert_eq!(receiver.decrypt(&first).unwrap(), b"first");
    assert_eq!(
        receiver.decrypt(&first).unwrap_err().kind(),
        ErrorKind::Replay {
            expected: 1,
            actual: 0
        }
    );
    assert!(receiver.is_closed());
    assert_eq!(
        receiver.encrypt(b"after").unwrap_err().kind(),
        ErrorKind::Closed
    );
}

#[test]
fn replay_is_rejected_and_closes_client_to_server_direction() {
    let (mut client, mut server) = established();
    assert_replay_closes(&mut client, &mut server);
}

#[test]
fn replay_is_rejected_and_closes_server_to_client_direction() {
    let (mut client, mut server) = established();
    assert_replay_closes(&mut server, &mut client);
}

fn assert_reorder_closes(sender: &mut SendHalf, receiver: &mut RecvHalf) {
    let first = sender.encrypt(b"first").unwrap();
    let second = sender.encrypt(b"second").unwrap();
    assert_eq!(
        receiver.decrypt(&second).unwrap_err().kind(),
        ErrorKind::OutOfOrder {
            expected: 0,
            actual: 1
        }
    );
    assert!(receiver.is_closed());
    assert_eq!(
        receiver.decrypt(&first).unwrap_err().kind(),
        ErrorKind::Closed
    );
}

#[test]
fn reorder_is_rejected_on_client_to_server_halves() {
    let (client, server) = established();
    let (mut client_send, _client_recv) = client.into_halves();
    let (server_send, mut server_recv) = server.into_halves();
    assert_reorder_closes(&mut client_send, &mut server_recv);
    // The receiver's failure closes its own send half too.
    assert!(server_send.is_closed());
}

#[test]
fn reorder_is_rejected_on_server_to_client_halves() {
    let (client, server) = established();
    let (client_send, mut client_recv) = client.into_halves();
    let (mut server_send, _server_recv) = server.into_halves();
    assert_reorder_closes(&mut server_send, &mut client_recv);
    assert!(client_send.is_closed());
}

#[test]
fn sequence_gap_is_rejected_as_out_of_order() {
    let (mut client, mut server) = established();
    let _dropped = client.encrypt(b"dropped").unwrap();
    client.encrypt(b"skipped").unwrap();
    let third = client.encrypt(b"third").unwrap();
    assert_eq!(
        server.decrypt(&third).unwrap_err().kind(),
        ErrorKind::OutOfOrder {
            expected: 0,
            actual: 2
        }
    );
}

#[test]
fn tampered_sequence_or_ciphertext_fails_authentication() {
    let (mut client, mut server) = established();
    let mut frame = client.encrypt(b"payload").unwrap();
    // Byte 11 is the low byte of the cleartext sequence.
    frame[11] ^= 1;
    assert_eq!(
        server.decrypt(&frame).unwrap_err().kind(),
        ErrorKind::Decrypt
    );
    assert!(server.is_closed());

    let (mut client, mut server) = established();
    let mut frame = client.encrypt(b"payload").unwrap();
    *frame.last_mut().unwrap() ^= 1;
    assert_eq!(
        server.decrypt(&frame).unwrap_err().kind(),
        ErrorKind::Decrypt
    );
}

#[test]
fn frame_from_another_session_fails_authentication() {
    let (mut client, _) = established();
    let (_, mut other_server) = established();
    let frame = client.encrypt(b"payload").unwrap();
    assert_eq!(
        other_server.decrypt(&frame).unwrap_err().kind(),
        ErrorKind::Decrypt
    );
}

#[test]
fn oversize_plaintext_is_rejected_before_encryption_without_closing() {
    let (mut client, mut server) = established();
    assert_eq!(
        client
            .encrypt(&vec![0; MAX_PLAINTEXT_SIZE + 1])
            .unwrap_err()
            .kind(),
        ErrorKind::Oversize {
            limit: MAX_PLAINTEXT_SIZE,
            actual: MAX_PLAINTEXT_SIZE + 1
        }
    );
    assert!(!client.is_closed());

    // No sequence was consumed: the next frame is sequence 0 and in order.
    let exact = vec![0x5a; MAX_PLAINTEXT_SIZE];
    let frame = client.encrypt(&exact).unwrap();
    assert_eq!(frame.len(), MAX_DATA_FRAME_SIZE);
    assert_eq!(server.decrypt(&frame).unwrap(), exact);
}

#[test]
fn invalid_data_frames_are_rejected_and_close_the_channel() {
    let oversized = {
        let mut frame = b"TAUD".to_vec();
        frame.resize(MAX_DATA_FRAME_SIZE + 1, 0);
        frame
    };
    let wrong_tag = {
        let (mut client, _) = established();
        let mut frame = client.encrypt(b"payload").unwrap();
        frame[0] = b'X';
        frame
    };
    for frame in [
        Vec::new(),
        b"TAUD".to_vec(),
        vec![0; 27],
        oversized,
        wrong_tag,
    ] {
        let (_, mut server) = established();
        assert_eq!(
            server.decrypt(&frame).unwrap_err().kind(),
            ErrorKind::InvalidDataFrame
        );
        assert!(server.is_closed());
    }
}

#[test]
fn close_on_one_half_closes_the_other() {
    let (client, _) = established();
    let (send, recv) = client.into_halves();
    recv.close();
    assert!(send.is_closed());
}

#[test]
fn halves_send_and_receive_concurrently_on_separate_threads() {
    const COUNT: u32 = 200;
    let (client, server) = established();
    let (mut client_send, mut client_recv) = client.into_halves();
    let (mut server_send, mut server_recv) = server.into_halves();
    let (to_server, server_inbox) = mpsc::channel::<Vec<u8>>();
    let (to_client, client_inbox) = mpsc::channel::<Vec<u8>>();

    thread::scope(|scope| {
        let workers = [
            scope.spawn(move || {
                for index in 0..COUNT {
                    to_server
                        .send(client_send.encrypt(&index.to_be_bytes()).unwrap())
                        .unwrap();
                }
            }),
            scope.spawn(move || {
                for index in 0..COUNT {
                    to_client
                        .send(server_send.encrypt(&index.to_be_bytes()).unwrap())
                        .unwrap();
                }
            }),
            scope.spawn(move || {
                for index in 0..COUNT {
                    let frame = server_inbox.recv_timeout(JOIN_DEADLINE).unwrap();
                    assert_eq!(server_recv.decrypt(&frame).unwrap(), index.to_be_bytes());
                }
            }),
            scope.spawn(move || {
                for index in 0..COUNT {
                    let frame = client_inbox.recv_timeout(JOIN_DEADLINE).unwrap();
                    assert_eq!(client_recv.decrypt(&frame).unwrap(), index.to_be_bytes());
                }
            }),
        ];
        for worker in workers {
            worker.join().unwrap();
        }
    });
}

#[test]
fn debug_output_never_contains_private_key_material() {
    let fixture = Fixture::new();
    let master_private = hex(fixture.master.private_key());
    let device_private = hex(fixture.device.private_key());
    let mut client_handshake = ClientHandshake::new(fixture.client()).unwrap();
    let mut server_handshake = ServerHandshake::new(fixture.server()).unwrap();
    let second = server_handshake
        .receive(&client_handshake.start().unwrap())
        .unwrap()
        .unwrap();
    let third = client_handshake.receive(&second).unwrap();
    let handshake_debug = format!("{client_handshake:?}{server_handshake:?}");
    server_handshake.receive(&third).unwrap();
    let client = client_handshake.finish().unwrap();
    let server = server_handshake.finish().unwrap();
    let (send, recv) = server.into_halves();
    let outputs = [
        format!("{:?}", fixture.client()),
        format!("{:?}", fixture.server()),
        handshake_debug,
        format!("{client:?}"),
        format!("{send:?}{recv:?}"),
    ];
    for output in outputs {
        assert!(!output.is_empty());
        assert!(!output.contains(&master_private), "{output}");
        assert!(!output.contains(&device_private), "{output}");
        assert!(!output.contains(&format!("{:?}", fixture.master.private_key())));
    }
}

#[test]
fn public_channel_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ClientConfig>();
    assert_send_sync::<ServerConfig>();
    assert_send_sync::<ClientHandshake>();
    assert_send_sync::<ServerHandshake>();
    assert_send_sync::<SecureChannel>();
    assert_send_sync::<SendHalf>();
    assert_send_sync::<RecvHalf>();
    assert_send_sync::<ChannelPrologue>();
    assert_send_sync::<hn_code_secure_channel::Error>();
}
