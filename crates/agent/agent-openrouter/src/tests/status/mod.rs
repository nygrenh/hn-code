#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use super::*;

fn classify(status: u16, body: &Value) -> ErrorKind {
    let status = StatusCode::from_u16(status).unwrap();
    status_error(
        status,
        Some(Duration::from_secs(7)),
        body.to_string().as_bytes(),
    )
    .kind()
}

#[test]
fn statuses_map_to_semantic_kinds() {
    let plain = json!({"error": {"code": 0, "message": "provider text"}});
    let moderation = json!({"error": {"code": 403, "message": "flagged",
        "metadata": {"reasons": ["violence"], "flagged_input": "...", "provider_name": "x"}}});
    let context = json!({"error": {"code": 400,
        "message": "This endpoint's maximum context length is 8192 tokens"}});
    let cases = [
        (401, &plain, ErrorKind::Authentication),
        (402, &plain, ErrorKind::Billing),
        (403, &plain, ErrorKind::Authentication),
        (403, &moderation, ErrorKind::InvalidRequest),
        (408, &plain, ErrorKind::Timeout),
        (413, &plain, ErrorKind::ContextTooLarge),
        (
            429,
            &plain,
            ErrorKind::RateLimited {
                retry_after: Some(Duration::from_secs(7)),
            },
        ),
        (400, &plain, ErrorKind::InvalidRequest),
        (400, &context, ErrorKind::ContextTooLarge),
        (502, &plain, ErrorKind::Unavailable),
        (503, &plain, ErrorKind::Unavailable),
        (504, &plain, ErrorKind::Timeout),
        (302, &plain, ErrorKind::InvalidResponse),
    ];
    for (status, body, expected) in cases {
        assert_eq!(classify(status, body), expected, "{status} {body}");
    }
}

#[test]
fn unreadable_bodies_classify_by_status_and_never_keep_provider_text() {
    let status = StatusCode::BAD_REQUEST;
    for body in [&b""[..], b"<html>", b"{\"error\":\"string\"}"] {
        let error = status_error(status, None, body);
        assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    }
    let error = status_error(
        status,
        None,
        br#"{"error":{"code":400,"message":"secret provider text"}}"#,
    );
    assert!(!format!("{error:?}").contains("secret provider text"));
    assert!(!error.to_string().contains("secret provider text"));
}
