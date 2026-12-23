use crate::prelude::*;

use crate::{EnvironmentIdentity, SourceIdentity};

#[test]
fn event_hash_matches_known_answer_vectors() {
    assert_eq!(
        EventHash::of_record(b"").to_string(),
        "46a9a5b8a3e0b8447e09d0de8abe97fa6b241857e565cf7439c6e292277c6e91"
    );
    assert_eq!(
        EventHash::of_record(b"abc").to_string(),
        "1626631fdaf666a9e312705f388db321c6fdc8e841d34237ed67c19d662b4f31"
    );
}

#[test]
fn blob_digest_is_untagged_sha256() {
    let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(BlobDigest::of(b"abc").to_string(), expected);
    let mut hasher = BlobDigest::hasher();
    hasher.update(b"a");
    hasher.update(b"bc");
    assert_eq!(hasher.finalize().to_string(), expected);
}

#[test]
fn tagged_hasher_prefixes_the_tag() {
    let mut tagged = Sha256Hasher::tagged(DomainTag::EVENT_V1);
    tagged.update(b"abc");
    let mut manual = Sha256Hasher::new();
    manual.update(b"hn-code:event:v1\0abc");
    assert_eq!(tagged.finalize(), manual.finalize());
}

#[test]
fn registered_tags_are_exact_and_distinct() {
    assert_eq!(DomainTag::COMMAND_V1.as_bytes(), b"hn-code:command:v1\0");
    assert_eq!(DomainTag::EVENT_V1.as_bytes(), b"hn-code:event:v1\0");
    assert_eq!(DomainTag::MASTER_ID_V1.as_bytes(), b"hn-code:master-id:v1");
    assert_eq!(DomainTag::DEVICE_ID_V1.as_bytes(), b"hn-code:device-id:v1");
    assert_eq!(DomainTag::INVITE_CODE_V1.as_bytes(), b"hn-code:invite:v1");
    assert_eq!(
        DomainTag::ENVIRONMENT_V1.as_bytes(),
        b"hn-code:environment:v1\0"
    );
    assert_eq!(
        DomainTag::ENVIRONMENT_SOURCE_V1.as_bytes(),
        b"hn-code:environment-source:v1\0"
    );
    for (index, tag) in DomainTag::ALL.iter().enumerate() {
        for other in DomainTag::ALL.iter().skip(index + 1) {
            assert_ne!(tag, other);
            // Prefix-free, so no tagged input of one domain starts like another's.
            assert!(
                !tag.as_bytes().starts_with(other.as_bytes()),
                "{tag:?} {other:?}"
            );
            assert!(
                !other.as_bytes().starts_with(tag.as_bytes()),
                "{tag:?} {other:?}"
            );
        }
    }
}

#[test]
fn device_tag_hash_differs_from_event_tag_hash_for_the_same_input() {
    let input = [7_u8; 32];
    let mut device = Sha256Hasher::tagged(DomainTag::DEVICE_ID_V1);
    device.update(&input);
    let mut event = Sha256Hasher::tagged(DomainTag::EVENT_V1);
    event.update(&input);
    assert_ne!(device.finalize(), event.finalize());
}

#[test]
fn digest_from_slice_rejects_wrong_length() {
    let error = EventHash::try_from([0_u8; 31].as_slice()).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidLength {
            expected: 32,
            actual: 31
        }
    );
    assert_eq!(error.to_string(), "digest must contain exactly 32 bytes");
    let digest = BlobDigest::try_from([9_u8; 32].as_slice()).unwrap();
    assert_eq!(digest.into_bytes(), [9; 32]);
}

#[test]
fn an_identity_parses_only_the_hex_it_displays() {
    let identity = EnvironmentIdentity::from_bytes([0xa5; 32]);
    let parsed: EnvironmentIdentity = identity.to_string().parse().unwrap();
    assert_eq!(parsed, identity);
    for text in [
        "",
        "a5",
        &"A5".repeat(32),
        &"g0".repeat(32),
        &"a5".repeat(33),
    ] {
        let error = text.parse::<SourceIdentity>().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidHex);
    }
}

#[test]
fn debug_names_the_semantic_type() {
    let hash = EventHash::from_bytes([0xab; 32]);
    assert_eq!(
        format!("{hash:?}"),
        format!("EventHash({})", "ab".repeat(32))
    );
    assert_eq!(
        format!("{:?}", DomainTag::EVENT_V1),
        "DomainTag(hn-code:event:v1\\x00)"
    );
}

#[test]
fn public_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Sha256Digest>();
    assert_send_sync::<BlobDigest>();
    assert_send_sync::<EventHash>();
    assert_send_sync::<Sha256Hasher>();
    assert_send_sync::<BlobHasher>();
    assert_send_sync::<DomainTag>();
    assert_send_sync::<Error>();
}
