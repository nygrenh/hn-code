//! Every failure maps to plain text with no codes, wire words or Debug output.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::Timestamp;
use client_state::view::{
    ApprovalState, FailureClass, IntentFailure, NotFoundEntity, PreconditionView, RpcCode,
    RpcFailure, RpcFailureDetail, TurnFinish, TurnOutcome,
};

use crate::errors::{
    ending_lines, human_failure, human_pairing, human_rpc, human_turn_failure, with_reason,
};

const RAW: &str = "RAW_WIRE_TEXT E_42";
const JARGON: [&str; 9] = [
    "idempotency",
    "malformed",
    "expected Projects",
    "in flight",
    "outbox",
    "RAW_WIRE",
    "E_42",
    "{",
    "Unknown",
];

fn rpc(code: RpcCode, detail: RpcFailureDetail) -> RpcFailure {
    RpcFailure {
        code,
        message: RAW.into(),
        retry_after_ms: Some(2500),
        detail,
    }
}

fn plain(text: &str) {
    assert!(!text.trim().is_empty());
    assert!(text.ends_with('.'), "{text}");
    for word in JARGON {
        assert!(!text.contains(word), "{word} in {text}");
    }
}

fn every_failure() -> Vec<IntentFailure> {
    let failure = rpc(RpcCode::Internal, RpcFailureDetail::None);
    vec![
        IntentFailure::UnknownMaster,
        IntentFailure::NotConnected,
        IntentFailure::Busy,
        IntentFailure::OutboxFull,
        IntentFailure::EntropyUnavailable,
        IntentFailure::InvalidRequest {
            field: "repo_path".into(),
        },
        IntentFailure::TooLarge,
        IntentFailure::Timeout,
        IntentFailure::ConnectionLost,
        IntentFailure::UnexpectedResponse {
            expected: "Projects".into(),
            actual: "Sessions".into(),
        },
        IntentFailure::MalformedResponse,
        IntentFailure::Rejected(failure.clone()),
        IntentFailure::Conflict(failure.clone()),
        IntentFailure::IdempotencyConflict(failure),
        IntentFailure::Abandoned,
        IntentFailure::Discarded,
        IntentFailure::UploadFailed,
        IntentFailure::MasterUnavailable,
        IntentFailure::ApprovalResolved {
            state: ApprovalState::Approved,
            by: None,
        },
    ]
}

#[test]
fn every_intent_failure_is_plain_text() {
    for failure in every_failure() {
        plain(&human_failure(&failure));
    }
}

#[test]
fn every_rpc_code_is_plain_and_never_echoes_the_wire_message() {
    for code in (0..=20).map(RpcCode::from_code) {
        let failure = rpc(code, RpcFailureDetail::None);
        plain(&human_rpc(&failure));
        plain(&human_pairing(&failure));
    }
}

#[test]
fn details_pick_the_specific_sentence() {
    let precondition = |view| {
        human_rpc(&rpc(
            RpcCode::PreconditionFailed,
            RpcFailureDetail::Precondition(view),
        ))
    };
    for view in [
        PreconditionView::Revision(3),
        PreconditionView::Archived,
        PreconditionView::ProjectArchived,
        PreconditionView::NameTaken,
        PreconditionView::InUse(2),
        PreconditionView::ActiveSessions(2),
        PreconditionView::LastDevice,
        PreconditionView::InviteConsumed,
        PreconditionView::UploadIncomplete,
        PreconditionView::LaneMismatch,
        PreconditionView::Other,
    ] {
        plain(&precondition(view));
    }
    assert!(precondition(PreconditionView::NameTaken).contains("already in use"));
    assert!(
        precondition(PreconditionView::InviteConsumed).contains("used, revoked or has expired")
    );
    let missing = human_rpc(&rpc(
        RpcCode::NotFound,
        RpcFailureDetail::NotFound(NotFoundEntity::Profile),
    ));
    assert!(missing.contains("profile no longer exists"));
    let field = human_rpc(&rpc(
        RpcCode::InvalidRequest,
        RpcFailureDetail::Field("repo_path".into()),
    ));
    assert!(field.starts_with("Check the entered values"));
    assert!(!field.contains("repo_path"));
}

#[test]
fn busy_says_how_long_to_wait() {
    let text = human_rpc(&rpc(RpcCode::Busy, RpcFailureDetail::None));
    assert!(text.contains("2.5s"), "{text}");
}

#[test]
fn a_refused_connection_link_says_what_to_do() {
    let text = human_pairing(&rpc(RpcCode::Unauthorized, RpcFailureDetail::None));
    assert!(text.contains("create a new one"), "{text}");
}

#[test]
fn text_errors_keep_their_short_reason() {
    assert_eq!(
        with_reason("The master did not start", "timed out."),
        "The master did not start: timed out."
    );
    assert_eq!(with_reason("It failed", "  "), "It failed.");
}

fn failed(class: FailureClass, message: Option<&str>, detail: Option<&str>) -> TurnFinish {
    TurnFinish {
        outcome: TurnOutcome::Failed,
        cut: None,
        failure_class: Some(class),
        message: message.map(str::to_owned),
        provider_detail: detail.map(str::to_owned),
        stop_item: None,
        effects: None,
        interrupt_reason: None,
        cleanup_incomplete: false,
        rounds: 1,
        active_ms: 0,
        wall_ms: 0,
        changes: None,
        at: Timestamp::from_unix_millis(0).unwrap(),
    }
}

#[test]
fn every_turn_failure_class_is_plain_text_without_its_code() {
    for class in (0..=20).map(FailureClass::from_code) {
        let text = human_turn_failure(class);
        plain(&text);
        assert!(!text.contains('_'), "{text}");
    }
}

#[test]
fn a_failed_turn_shows_a_sentence_the_message_and_the_quoted_provider_text() {
    let finish = failed(
        FailureClass::ProviderModelUnavailable,
        Some("the account's OpenRouter privacy settings allow no endpoint for this model"),
        Some("0 endpoints out of 1 requested are available"),
    );
    let (head, lines) = ending_lines(&finish);
    assert!(
        head.starts_with("Failed. The model is unavailable"),
        "{head}"
    );
    assert!(!head.contains("provider_model_unavailable"));
    assert_eq!(
        lines,
        [
            "the account's OpenRouter privacy settings allow no endpoint for this model",
            "Provider said: \"0 endpoints out of 1 requested are available\"",
        ]
    );
    let bare = failed(FailureClass::ProviderInvalidRequest, None, None);
    let (head, lines) = ending_lines(&bare);
    assert_eq!(
        head,
        "Failed. The provider refused the request: Check the model and the profile's settings."
    );
    assert!(lines.is_empty());
}

#[test]
fn a_cut_reply_shows_its_limit_and_the_way_on() {
    use client_state::re_exports::{OutputLimit, ReplyCut};
    let mut finish = failed(FailureClass::OutputLimit, None, None);
    finish.failure_class = None;
    finish.outcome = TurnOutcome::CutOff;
    finish.cut = Some(ReplyCut::OutputLimit {
        output_tokens: 8_192,
        reasoning_tokens: 0,
        limit: OutputLimit::Profile { tokens: 8_192 },
    });
    let (head, lines) = ending_lines(&finish);
    assert_eq!(head, "The reply reached its output limit");
    assert_eq!(lines.len(), 1);
    plain(&lines[0]);
    assert!(lines[0].contains("send a message to continue"), "{lines:?}");
}
