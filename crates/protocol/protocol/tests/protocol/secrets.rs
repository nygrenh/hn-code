//! Secrets never appear in `Debug` output (S3-2 §8.3).
use hn_code_protocol::re_exports::*;
use hn_code_protocol::*;

use crate::common::PostcardCodec;

const SECRET: &[u8] = b"sk-SECRET-KEY";
const CODE: [u8; 16] = [0xAB; 16];

fn assert_redacted(debug: &str) {
    assert!(debug.contains("<redacted>"), "{debug}");
    assert!(!debug.contains("SECRET"), "{debug}");
    // Neither the secret nor the code as a byte list.
    assert!(!debug.contains("115, 107, 45"), "{debug}");
    assert!(!debug.contains("171"), "{debug}");
    assert!(!debug.contains("abab"), "{debug}");
}

fn key() -> IdempotencyKey {
    IdempotencyKey::from_bytes([1; 16])
}

#[test]
fn write_only_secret_debug_is_redacted() {
    assert_redacted(&format!("{:?}", WriteOnlySecret::new(SECRET.to_vec())));
}

#[test]
fn encoded_frames_and_unknown_bodies_print_lengths_only() {
    let add = AddProfile {
        name: "p".to_owned(),
        provider_kind: ProviderKindCode::OPENAI,
        model: "m".to_owned(),
        base_url: None,
        params: ProfileParamsW::default(),
        openrouter: None,
        secret: Some(WriteOnlySecret::new(SECRET.to_vec())),
        idempotency_key: key(),
    };
    let body = Body::from(ClientBody::from(add));
    let frame = PostcardCodec
        .encode(FrameHeaderParts::default(), &body, MAX_BODY)
        .expect("encode");
    let debug = format!("{frame:?}");
    assert!(debug.starts_with("FrameBytes(len="), "{debug}");
    assert!(!debug.contains("115, 107, 45"), "{debug}");

    let mut unknown = frame.into_vec();
    unknown[2..4].copy_from_slice(&0x7123_u16.to_be_bytes());
    let context = DecodeContext {
        direction: Direction::ClientToServer,
        max_body: MAX_BODY,
    };
    let decoded = PostcardCodec.decode(&unknown, context).expect("header");
    let debug = format!("{decoded:?}");
    assert!(debug.contains("WireBytes(len="), "{debug}");
    assert!(!debug.contains("115, 107, 45"), "{debug}");
}

#[test]
fn profile_requests_never_print_the_api_key() {
    let add = AddProfile {
        name: "p".to_owned(),
        provider_kind: ProviderKindCode::OPENAI,
        model: "m".to_owned(),
        base_url: None,
        params: ProfileParamsW::default(),
        openrouter: None,
        secret: Some(WriteOnlySecret::new(SECRET.to_vec())),
        idempotency_key: key(),
    };
    assert_redacted(&format!("{add:?}"));
    assert_redacted(&format!("{:?}", Body::from(ClientBody::from(add))));
    let openrouter = AddProfile {
        name: "p".to_owned(),
        provider_kind: ProviderKindCode::OPENROUTER,
        model: "m".to_owned(),
        base_url: None,
        params: ProfileParamsW::default(),
        openrouter: Some(OpenRouterSettingsW::default()),
        secret: Some(WriteOnlySecret::new(SECRET.to_vec())),
        idempotency_key: key(),
    };
    assert_redacted(&format!("{openrouter:#?}"));
    let set = SetProfileSecret {
        profile_id: ProfileId::from_bytes([2; 16]),
        secret: WriteOnlySecret::new(SECRET.to_vec()),
        idempotency_key: key(),
    };
    assert_redacted(&format!("{set:#?}"));
}

#[test]
fn pairing_code_and_invite_uri_are_redacted() {
    let pair = Pair {
        invite_id: InviteId::from_bytes([3; 16]),
        code: PairingCode::from_bytes(CODE),
        device_name: "laptop".to_owned(),
        device_kind: DeviceKind::GUI,
    };
    assert_redacted(&format!("{pair:?}"));
    let created = InviteCreated {
        invite_id: InviteId::from_bytes([3; 16]),
        code: PairingCode::from_bytes(CODE),
        master_id: MasterId::from_bytes([4; 32]),
        master_static_pub: StaticPub::from_bytes([5; 32]),
        endpoints: vec!["ws://127.0.0.1:1".to_owned()],
        expires_at_ms: UnixMillis(0),
        uri: InviteUri::new("hn-code://pair?code=SECRET"),
    };
    assert_redacted(&format!("{created:?}"));
    assert_redacted(&format!("{:?}", ServerBody::from(created)));
}

#[test]
fn secret_round_trips_on_the_wire_but_validates_its_length() {
    let secret = WriteOnlySecret::new(SECRET.to_vec());
    let bytes = postcard::to_allocvec(&secret).expect("encode");
    let decoded: WriteOnlySecret = postcard::from_bytes(&bytes).expect("decode");
    assert_eq!(decoded.expose(), SECRET);
    assert_eq!(
        WriteOnlySecret::new(Vec::new())
            .validate()
            .map_err(|e| e.kind()),
        Err(ErrorKind::Bound {
            field: "secret",
            reason: BoundReason::TooShort
        })
    );
    assert_eq!(
        WriteOnlySecret::new(vec![0; MAX_SECRET + 1])
            .validate()
            .map_err(|e| e.kind()),
        Err(ErrorKind::Bound {
            field: "secret",
            reason: BoundReason::TooLong
        })
    );
}
