use crate::prelude::*;

#[test]
fn digest_text_round_trips() {
    let digest = BlobDigest::of(b"hn-code");
    assert_eq!(parse_blob_digest(&digest.to_string()).unwrap(), digest);
}

#[test]
fn digest_parse_rejects_malformed_text() {
    for text in [
        "",
        "../x",
        &"A".repeat(64),
        &"g".repeat(64),
        &"a".repeat(63),
        &"a".repeat(65),
    ] {
        assert_eq!(
            parse_blob_digest(text).unwrap_err().kind(),
            ErrorKind::InvalidDigest,
            "{text}"
        );
    }
}

#[test]
fn media_type_allowlist_round_trips_and_rejects_others() {
    for media in MediaType::ALL {
        assert_eq!(media.as_str().parse::<MediaType>().unwrap(), media);
        assert_eq!(MediaType::from_code(media.code()).unwrap(), media);
    }
    assert_eq!(
        "text/html".parse::<MediaType>().unwrap_err().kind(),
        ErrorKind::InvalidMediaType
    );
    assert_eq!(
        MediaType::from_code(0).unwrap_err().kind(),
        ErrorKind::InvalidMediaType
    );
}

#[test]
fn debug_output_is_non_empty() {
    assert!(!format!("{:?}", BlobInfo::new(BlobDigest::of(b"x"), 1)).is_empty());
    assert!(!format!("{:?}", PutExpect::up_to(1)).is_empty());
    assert!(!format!("{:?}", MediaType::Png).is_empty());
    assert!(!format!("{:?}", GcReport::default()).is_empty());
}
