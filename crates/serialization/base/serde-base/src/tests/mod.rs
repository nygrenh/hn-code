use crate::prelude::*;

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, PartialEq, Serialize)]
struct Fixed(#[serde(with = "crate::fixed_bytes")] [u8; 4]);

#[derive(Debug, Deserialize, PartialEq, Serialize)]
struct Buf(#[serde(with = "crate::byte_buf")] Vec<u8>);

#[derive(Debug, Deserialize, PartialEq, Serialize)]
struct Record {
    seq: u64,
    flag: bool,
    name: String,
}

fn sample() -> Record {
    Record {
        seq: 300,
        flag: true,
        name: "ab".to_owned(),
    }
}

#[test]
fn encode_uses_postcard_varints_and_length_prefixed_strings() {
    assert_eq!(
        encode(&sample()).unwrap(),
        [0xac, 0x02, 0x01, 0x02, b'a', b'b']
    );
}

#[test]
fn decode_strict_round_trips_canonical_bytes() {
    let bytes = encode(&sample()).unwrap();
    assert_eq!(decode_strict::<Record>(&bytes).unwrap(), sample());
}

#[test]
fn decode_rejects_trailing_bytes() {
    let mut bytes = encode(&sample()).unwrap();
    bytes.extend_from_slice(&[0, 0]);
    let error = decode::<Record>(&bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TrailingBytes { remaining: 2 });
    let error = decode_strict::<Record>(&bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TrailingBytes { remaining: 2 });
}

#[test]
fn decode_strict_rejects_non_minimal_varint_that_plain_decode_accepts() {
    // 0 encoded with a redundant continuation byte.
    let bytes = [0x80, 0x00];
    assert_eq!(decode::<u32>(&bytes).unwrap(), 0);
    let error = decode_strict::<u32>(&bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NonCanonical);
}

#[test]
fn decode_rejects_out_of_range_bool_and_truncated_input() {
    assert_eq!(
        decode::<bool>(&[0x02]).unwrap_err().kind(),
        ErrorKind::Decode
    );
    let mut truncated = encode(&sample()).unwrap();
    truncated.pop();
    assert_eq!(
        decode::<Record>(&truncated).unwrap_err().kind(),
        ErrorKind::Decode
    );
    assert_eq!(
        decode::<Option<u8>>(&[0x02, 0x00]).unwrap_err().kind(),
        ErrorKind::Decode
    );
}

#[test]
fn decode_error_preserves_postcard_source() {
    let error = decode::<bool>(&[0x02]).unwrap_err();
    assert!(std::error::Error::source(&error).is_some());
    assert_eq!(error.to_string(), "failed to decode postcard value");
}

#[test]
fn hex_round_trips_lowercase_and_rejects_other_forms() {
    assert_eq!(crate::hex::encode(&[0x00, 0xab, 0xff]), "00abff");
    assert_eq!(crate::hex::decode("00abff").unwrap(), [0x00, 0xab, 0xff]);
    assert_eq!(
        crate::hex::decode("00ABFF").unwrap_err().kind(),
        ErrorKind::InvalidHex
    );
    assert_eq!(
        crate::hex::decode("abc").unwrap_err().kind(),
        ErrorKind::InvalidHex
    );
    assert_eq!(
        crate::hex::decode("zz").unwrap_err().kind(),
        ErrorKind::InvalidHex
    );
    assert_eq!(
        crate::hex::decode_array::<4>("00ab").unwrap_err().kind(),
        ErrorKind::InvalidLength {
            expected: 4,
            actual: 2
        }
    );
}

#[test]
fn base64url_matches_rfc4648_vectors() {
    let vectors: [(&[u8], &str); 7] = [
        (b"", ""),
        (b"f", "Zg"),
        (b"fo", "Zm8"),
        (b"foo", "Zm9v"),
        (b"foob", "Zm9vYg"),
        (b"fooba", "Zm9vYmE"),
        (b"foobar", "Zm9vYmFy"),
    ];
    for (bytes, text) in vectors {
        assert_eq!(crate::base64url::encode(bytes), text);
        assert_eq!(crate::base64url::decode(text).unwrap(), bytes);
    }
    assert_eq!(crate::base64url::encode(&[0xfb, 0xff]), "-_8");
    assert_eq!(crate::base64url::decode("-_8").unwrap(), [0xfb, 0xff]);
}

#[test]
fn base64url_rejects_padding_bad_length_trailing_bits_and_standard_alphabet() {
    // "Zh" and "Zm-" carry non-zero unused bits; "Zm9vY" has length 4n + 1.
    for text in ["Zg==", "Zm9vY", "Zh", "Zm-", "+/8", "Zm 9"] {
        let error = crate::base64url::decode(text).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidBase64, "{text}");
    }
}

#[test]
fn fixed_bytes_are_raw_in_postcard_and_hex_in_json() {
    let value = Fixed([1, 2, 0xab, 0xff]);
    let bytes = encode(&value).unwrap();
    assert_eq!(bytes, [1, 2, 0xab, 0xff]);
    assert_eq!(decode_strict::<Fixed>(&bytes).unwrap(), value);
    let json = serde_json::to_string(&value).unwrap();
    assert_eq!(json, "\"0102abff\"");
    assert_eq!(serde_json::from_str::<Fixed>(&json).unwrap(), value);
}

#[test]
fn fixed_bytes_reject_short_postcard_and_bad_json() {
    assert_eq!(
        decode::<Fixed>(&[1, 2, 3]).unwrap_err().kind(),
        ErrorKind::Decode
    );
    serde_json::from_str::<Fixed>("\"0102ABFF\"").unwrap_err();
    serde_json::from_str::<Fixed>("\"0102ab\"").unwrap_err();
    serde_json::from_str::<Fixed>("[1,2,171,255]").unwrap_err();
}

#[test]
fn byte_buf_is_length_prefixed_in_postcard_and_base64url_in_json() {
    let value = Buf(vec![0xfb, 0xff]);
    let bytes = encode(&value).unwrap();
    assert_eq!(bytes, [0x02, 0xfb, 0xff]);
    assert_eq!(decode_strict::<Buf>(&bytes).unwrap(), value);
    let json = serde_json::to_string(&value).unwrap();
    assert_eq!(json, "\"-_8\"");
    assert_eq!(serde_json::from_str::<Buf>(&json).unwrap(), value);
    serde_json::from_str::<Buf>("\"-_8=\"").unwrap_err();
}

#[test]
fn byte_buf_rejects_length_beyond_input() {
    assert_eq!(
        decode::<Buf>(&[0x05, 1, 2]).unwrap_err().kind(),
        ErrorKind::Decode
    );
}

struct RecordStep;

impl<'a> DecodeWith<'a> for RecordStep {
    type Output = Record;

    fn decode<D>(self, deserializer: D) -> Result<Record, D::Error>
    where
        D: serde::Deserializer<'a>,
    {
        Record::deserialize(deserializer)
    }
}

#[test]
fn decode_with_reports_the_number_of_unread_bytes() {
    let mut bytes = encode(&sample()).unwrap();
    bytes.extend_from_slice(&[9, 9]);
    let (value, rest) = decode_with(&bytes, RecordStep).unwrap();
    assert_eq!(value, sample());
    assert_eq!(rest, 2);
}

#[test]
fn decode_with_rejects_truncated_input_as_decode_error() {
    let bytes = encode(&sample()).unwrap();
    let (truncated, _) = bytes.split_at(3);
    assert_eq!(
        decode_with(truncated, RecordStep).unwrap_err().kind(),
        ErrorKind::Decode
    );
}

#[test]
fn error_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Error>();
}
