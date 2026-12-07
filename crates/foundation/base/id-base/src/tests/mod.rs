use crate::prelude::*;

const UUID_TEXT: &str = "0123abcd-4567-89ef-0123-456789abcdef";
const UUID_BYTES: [u8; 16] = [
    0x01, 0x23, 0xab, 0xcd, 0x45, 0x67, 0x89, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef,
];

fn sequential_key() -> [u8; 32] {
    let mut key = [0_u8; 32];
    for (byte, value) in key.iter_mut().zip(1_u8..) {
        *byte = value;
    }
    key
}

#[test]
fn master_id_from_static_pub_matches_known_answer_vectors() {
    assert_eq!(
        MasterId::from_static_pub(&[0; 32]).to_string(),
        "4060aa670482dc3a67edb7806738e5971bdcb6c724df88987291d1d6cf5e92f9"
    );
    assert_eq!(
        MasterId::from_static_pub(&sequential_key()).to_string(),
        "7301cde4cba07d081ff14b8c85562ecb25f0394ee3b1f64bdf8ed9d82879e23d"
    );
}

#[test]
fn device_id_from_static_pub_matches_known_answer_vectors() {
    assert_eq!(
        DeviceId::from_static_pub(&[0; 32]).to_string(),
        "426450781c46fc4004998fffe24d06f339593cbb0c2a8be73ded831873aaad08"
    );
    assert_eq!(
        DeviceId::from_static_pub(&sequential_key()).to_string(),
        "45cdfca14e4cc43b70410fe90e73285fd42a4f72e098cfc1c469cc02a557c062"
    );
}

#[test]
fn device_and_master_tags_give_distinct_ids_for_the_same_key() {
    let key = sequential_key();
    let master = MasterId::from_static_pub(&key);
    let device = DeviceId::from_static_pub(&key);
    assert_ne!(master.as_bytes(), device.as_bytes());
    let event = integrity_base::EventHash::of_record(&key);
    assert_ne!(device.as_bytes(), event.as_bytes());
    assert_ne!(master.as_bytes(), event.as_bytes());
}

#[test]
fn uuid_id_text_round_trips() {
    let id = SessionId::from_bytes(UUID_BYTES);
    assert_eq!(id.to_string(), UUID_TEXT);
    assert_eq!(UUID_TEXT.parse::<SessionId>().unwrap(), id);
    assert_eq!(format!("{id:?}"), format!("SessionId({UUID_TEXT})"));
}

#[test]
fn uuid_id_parse_rejects_non_canonical_text() {
    for text in [
        "",
        "0123ABCD-4567-89ef-0123-456789abcdef",
        "0123abcd456789ef0123456789abcdef",
        "{0123abcd-4567-89ef-0123-456789abcdef}",
        "urn:uuid:0123abcd-4567-89ef-0123-456789abcdef",
        "0123abcd-4567-89ef-0123-456789abcde",
        "0123abcd-4567-89ef-0123-456789abcdef0",
        "0123abcd-4567-89ef-0123-456789abcdef-",
        "0123abc-d4567-89ef-0123-456789abcdef",
        "0123abcd-4567-89ef-0123-456789abcdeg",
        " 0123abcd-4567-89ef-0123-456789abcdef",
    ] {
        let error = text.parse::<ItemId>().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidFormat, "{text:?}");
    }
}

#[test]
fn fingerprint_parse_rejects_non_canonical_text() {
    let valid = MasterId::from_static_pub(&[0; 32]).to_string();
    assert_eq!(valid.parse::<MasterId>().unwrap().to_string(), valid);
    for text in [
        valid.to_uppercase(),
        valid.get(..62).unwrap().to_owned(),
        format!("{valid}00"),
        format!("0x{}", valid.get(2..).unwrap()),
        String::new(),
    ] {
        let error = text.parse::<DeviceId>().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidFormat, "{text:?}");
    }
}

#[test]
fn ids_from_slice_reject_wrong_length() {
    let error = TurnId::try_from([0_u8; 15].as_slice()).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidLength {
            expected: 16,
            actual: 15
        }
    );
    let error = DeviceId::try_from([0_u8; 16].as_slice()).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidLength {
            expected: 32,
            actual: 16
        }
    );
    assert_eq!(
        BlockId::try_from(UUID_BYTES.as_slice())
            .unwrap()
            .into_bytes(),
        UUID_BYTES
    );
}

#[test]
fn random_ids_are_version_4_and_distinct() {
    let first = IdempotencyKey::random().unwrap();
    let second = IdempotencyKey::random().unwrap();
    assert_ne!(first, second);
    for key in [first, second] {
        assert_eq!(key.as_bytes()[6] >> 4, 4);
        assert_eq!(key.as_bytes()[8] >> 6, 0b10);
        assert!(key.is_v4());
    }
}

#[test]
fn is_v4_requires_both_version_and_variant_bits() {
    let mut bytes = [0_u8; 16];
    bytes[6] = 0x4f;
    bytes[8] = 0xbf;
    assert!(IdempotencyKey::from_bytes(bytes).is_v4());
    assert!(SessionId::from_bytes(bytes).is_v4());
    for (index, byte) in [
        (6, 0x1f),
        (6, 0x5f),
        (6, 0x0f),
        (8, 0x3f),
        (8, 0xc0),
        (8, 0x7f),
    ] {
        let mut other = bytes;
        *other.get_mut(index).unwrap() = byte;
        assert!(
            !IdempotencyKey::from_bytes(other).is_v4(),
            "{index}: {byte:#x}"
        );
    }
    assert!(!IdempotencyKey::from_bytes([0; 16]).is_v4(), "nil uuid");
    assert!(!IdempotencyKey::from_bytes([0xff; 16]).is_v4(), "max uuid");
}

#[test]
fn random_preserves_entropy_failure_as_source() {
    let error = crate::uuid_id::random_v4_with(|_bytes| {
        Err(std::io::Error::other("deterministic entropy failure"))
    })
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Entropy);
    assert_eq!(
        std::error::Error::source(&error).map(ToString::to_string),
        Some("deterministic entropy failure".to_owned())
    );
}

#[test]
fn uuid_id_postcard_is_16_raw_bytes_and_json_is_text() {
    let id = ProjectId::from_bytes(UUID_BYTES);
    let bytes = serde_base::encode(&id).unwrap();
    assert_eq!(bytes, UUID_BYTES);
    assert_eq!(serde_base::decode_strict::<ProjectId>(&bytes).unwrap(), id);
    let json = serde_json::to_string(&id).unwrap();
    assert_eq!(json, format!("\"{UUID_TEXT}\""));
    assert_eq!(serde_json::from_str::<ProjectId>(&json).unwrap(), id);
}

#[test]
fn uuid_id_serde_rejects_malformed_input() {
    let short = serde_base::decode::<ProjectId>(&UUID_BYTES[..15]).unwrap_err();
    assert_eq!(short.kind(), serde_base::ErrorKind::Decode);
    let mut long = UUID_BYTES.to_vec();
    long.push(0);
    let trailing = serde_base::decode::<ProjectId>(&long).unwrap_err();
    assert_eq!(
        trailing.kind(),
        serde_base::ErrorKind::TrailingBytes { remaining: 1 }
    );
    serde_json::from_str::<ProjectId>("\"0123ABCD-4567-89ef-0123-456789abcdef\"").unwrap_err();
    serde_json::from_str::<ProjectId>("[1,2,3]").unwrap_err();
}

#[test]
fn fingerprint_postcard_is_32_raw_bytes_and_json_is_hex() {
    let id = DeviceId::from_static_pub(&[0; 32]);
    let bytes = serde_base::encode(&id).unwrap();
    assert_eq!(bytes, id.into_bytes());
    assert_eq!(serde_base::decode_strict::<DeviceId>(&bytes).unwrap(), id);
    let json = serde_json::to_string(&id).unwrap();
    assert_eq!(json, format!("\"{id}\""));
    assert_eq!(serde_json::from_str::<DeviceId>(&json).unwrap(), id);
    serde_json::from_str::<DeviceId>(&json.to_uppercase()).unwrap_err();
}

#[test]
fn fingerprint_short_form_is_a_prefix() {
    let id = MasterId::from_static_pub(&[0; 32]);
    assert_eq!(id.to_short_string(), "4060aa670482dc3a");
    assert!(id.to_string().starts_with(&id.to_short_string()));
}

#[test]
fn public_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SessionId>();
    assert_send_sync::<IdempotencyKey>();
    assert_send_sync::<MasterId>();
    assert_send_sync::<DeviceId>();
    assert_send_sync::<Error>();
}
