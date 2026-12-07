//! S4 R-14: bounds are on decoded values, frame fit on encoded bytes.
use hn_code_protocol::re_exports::*;
use hn_code_protocol::*;

use crate::common::{PostcardCodec, json_body, postcard_body};
use crate::samples::blob_ref;

fn sample_strings() -> Vec<String> {
    let mut all: String = (0_u8..=0x7F).map(char::from).collect();
    all.push_str("é漢🙂\u{2028}");
    vec![
        String::new(),
        all,
        "\"quoted\\\"".to_owned(),
        "\u{1}".repeat(100),
    ]
}

fn turn(content: MessageContent) -> Body {
    ClientBody::from(EnqueueTurn {
        session_id: SessionId::from_bytes([1; 16]),
        idempotency_key: IdempotencyKey::from_bytes([2; 16]),
        item: TurnItem {
            content,
            attachments: Vec::new(),
            overrides: TurnOverrides::default(),
            delivery: Delivery::NextTurn,
        },
    })
    .into()
}

#[test]
fn json_string_len_matches_serde_json_exactly() {
    for text in sample_strings() {
        let encoded = serde_json::to_string(&text).expect("json");
        assert_eq!(json_string_len(&text), encoded.len(), "{text:?}");
        assert!(encoded.len() <= json_string_worst_case(text.len()));
    }
}

#[test]
fn escape_heavy_inline_message_fits_postcard_but_not_json() {
    let body = turn(MessageContent::Inline {
        markdown: "\u{1}".repeat(MAX_INLINE_TEXT),
    });
    body.validate().expect("within decoded bounds");
    assert!(postcard_body(&body).len() <= MAX_BODY);
    PostcardCodec
        .encode(FrameHeaderParts::default(), &body, MAX_BODY)
        .expect("postcard frame fits");

    let json = json_body(&body);
    assert!(json.len() > MAX_BODY);
    let error = check_frame_fit(json.len(), MAX_BODY).expect_err("json does not fit");
    assert!(matches!(error.kind(), ErrorKind::Oversize { .. }));

    // The client then sends the text as a blob reference instead.
    let blob = turn(MessageContent::Blob {
        blob: blob_ref(),
        preview: "\u{1}".repeat(64),
    });
    check_frame_fit(json_body(&blob).len(), MAX_BODY).expect("blob reference fits");
}

#[test]
fn snapshot_of_an_escape_heavy_block_is_trimmed_to_fit_json() {
    let text = "\u{1}".repeat(MAX_SNAPSHOT_TEXT);
    let snapshot = |text: String| -> Body {
        ServerBody::from(BlockSnapshot {
            turn_id: TurnId::from_bytes([1; 16]),
            block_id: BlockId::from_bytes([2; 16]),
            block_kind: BlockKind::TEXT,
            upto_delta_seq: u32::MAX,
            omitted_prefix_bytes: u64::MAX,
            text,
        })
        .into()
    };
    let overhead = json_body(&snapshot(String::new())).len() - 2;
    let tail = json_fit_suffix(&text, MAX_BODY - overhead);
    assert!(text.ends_with(tail));
    assert!(!tail.is_empty());
    let body = snapshot(tail.to_owned());
    check_frame_fit(json_body(&body).len(), MAX_BODY).expect("trimmed snapshot fits");
}

#[test]
fn json_fit_suffix_respects_char_boundaries() {
    let text = "ab漢🙂";
    assert_eq!(json_fit_suffix(text, 2 + 4), "🙂");
    assert_eq!(json_fit_suffix(text, 2 + 7), "漢🙂");
    assert_eq!(json_fit_suffix(text, 2 + 3), "");
    assert_eq!(json_fit_suffix(text, 1_000), text);
}

#[test]
fn frame_fit_uses_the_smaller_of_negotiated_and_frame_limits() {
    check_frame_fit(UNPAIRED_MAX_BODY, UNPAIRED_MAX_BODY).expect("at the limit");
    check_frame_fit(UNPAIRED_MAX_BODY + 1, UNPAIRED_MAX_BODY).expect_err("over unpaired");
    check_frame_fit(MAX_BODY + 1, usize::MAX).expect_err("over the frame");
}
