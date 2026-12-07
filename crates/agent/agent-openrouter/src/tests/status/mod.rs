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

fn detail(error: &Error) -> Option<String> {
    ProviderDetail::find(error).map(|detail| detail.as_str().to_owned())
}

#[test]
fn unreadable_bodies_classify_by_status_and_keep_text_only_as_detail() {
    let status = StatusCode::BAD_REQUEST;
    for (body, expected) in [
        (&b""[..], None),
        (b"<html>", Some("<html>")),
        (b"{\"error\":\"string\"}", Some("{\"error\":\"string\"}")),
        (b"\xff\xfebad", Some("\u{FFFD}\u{FFFD}bad")),
    ] {
        let error = status_error(status, None, body);
        assert_eq!(error.kind(), ErrorKind::InvalidRequest);
        assert_eq!(detail(&error).as_deref(), expected);
    }
    let error = status_error(
        status,
        None,
        br#"{"error":{"code":400,"message":"secret provider text"}}"#,
    );
    assert!(!format!("{error:?}").contains("secret provider text"));
    assert!(!error.to_string().contains("secret provider text"));
    assert_eq!(detail(&error).as_deref(), Some("secret provider text"));
}

#[test]
fn ineligibility_reasons_choose_the_routing_refusal() {
    let refusal = |reason: &str| {
        json!({"error": {"code": 404, "message": "0 endpoints",
            "metadata": {"ineligibility_reasons": [{"reason": reason, "endpoint_count": 1}]}}})
    };
    let training = status_error(
        StatusCode::NOT_FOUND,
        None,
        refusal("free-model-training-violation-by-account")
            .to_string()
            .as_bytes(),
    );
    assert_eq!(training.kind(), ErrorKind::ModelUnavailable);
    assert!(training.message().contains("privacy settings"));
    let other = status_error(
        StatusCode::NOT_FOUND,
        None,
        refusal("provider-ignored-by-request")
            .to_string()
            .as_bytes(),
    );
    assert_eq!(other.kind(), ErrorKind::ModelUnavailable);
    assert!(other.message().contains("provider routing"));
    let worded = json!({"error": {"code": 404,
        "message": "No endpoints found matching your data policy"}});
    let worded = status_error(StatusCode::NOT_FOUND, None, worded.to_string().as_bytes());
    assert!(worded.message().contains("provider routing"));
    let plain = json!({"error": {"code": 404, "message": "model missing"}});
    let plain = status_error(StatusCode::NOT_FOUND, None, plain.to_string().as_bytes());
    assert_eq!(plain.kind(), ErrorKind::ModelUnavailable);
    assert!(plain.message().contains("does not offer this model"));
}

#[test]
fn a_routing_refusal_inside_a_stream_is_model_unavailable() {
    let error = WireError {
        code: Some(json!(404)),
        message: Some("matching your guardrail restrictions".to_owned()),
        metadata: None,
    };
    let error = in_stream_error(&error);
    assert_eq!(error.kind(), ErrorKind::ModelUnavailable);
    assert_eq!(
        detail(&error).as_deref(),
        Some("matching your guardrail restrictions")
    );
}

#[test]
fn upstream_raw_text_joins_the_detail() {
    let body = json!({"error": {"code": 502, "message": "Provider returned error",
        "metadata": {"provider_name": "Acme", "raw": "upstream\u{0} exploded"}}});
    let error = status_error(StatusCode::BAD_GATEWAY, None, body.to_string().as_bytes());
    assert_eq!(error.kind(), ErrorKind::Unavailable);
    assert_eq!(
        detail(&error).as_deref(),
        Some("Provider returned error (Acme: upstream exploded)")
    );
}

#[test]
fn oversized_and_control_heavy_bodies_are_capped_and_sanitised() {
    let message = format!("{}\u{202E}\u{1b}[31m{}", "a".repeat(300), "é".repeat(400));
    let body = json!({"error": {"code": 400, "message": message}});
    let error = status_error(StatusCode::BAD_REQUEST, None, body.to_string().as_bytes());
    let text = detail(&error).unwrap();
    assert!(text.len() <= MAX_PROVIDER_DETAIL_BYTES, "{}", text.len());
    assert!(text.ends_with('…'));
    assert!(!text.chars().any(|c| c.is_control() || c == '\u{202E}'));
    let huge = vec![b'x'; 64 * 1024];
    let text = detail(&status_error(StatusCode::BAD_REQUEST, None, &huge)).unwrap();
    assert!(text.len() <= MAX_PROVIDER_DETAIL_BYTES);
}
