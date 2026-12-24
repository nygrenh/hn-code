//! Replies reach the right request or nothing; nothing hangs (S3-2 §7.3).

use std::time::Duration;

use hn_code_client_state::Effect;
use hn_code_client_state::view::{
    ClientEvent, Delivery, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, MasterPhase,
    Mutation, ProtocolViolation, ReadRequest, RpcCode, RpcFailureDetail, TurnOverrides,
};
use id_base::IdempotencyKey;
use protocol::{
    BodyFault, ClientBody, Corr, Decoded, ErrorDetail, FrameFlags, FrameHeader, InvalidFrameReason,
    Kind, NotFoundEntity, Pong, ProfileList, ProjectList, ServerBody, UnixMillis, WireError,
};

use crate::common::{
    Harness, decoded, disconnected, events, master, qsession, sends, statuses, unknown_frame,
};

fn send_turn() -> Intent {
    Intent::Mutate(Mutation::SendTurn {
        session: qsession(),
        markdown: String::from("hi"),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    })
}

fn list_projects() -> Intent {
    Intent::Read(ReadRequest::ListProfiles(master()))
}

fn sent_corr(effects: &[Effect]) -> Corr {
    sends(effects)
        .last()
        .expect("a request was sent")
        .parts
        .corr
}

fn wrong_body() -> ServerBody {
    ServerBody::ProjectList(ProjectList {
        projects: Vec::new(),
    })
}

fn error(detail: &ErrorDetail) -> ServerBody {
    ServerBody::WireError(WireError::new(detail, "refused", None).expect("detail encodes"))
}

fn assert_unexpected(effects: &[Effect], id: IntentId, expected: &str, actual: &str) {
    let found = statuses(effects, id);
    assert_eq!(
        found,
        [&IntentStatus::Failed(IntentFailure::UnexpectedResponse {
            expected: expected.to_owned(),
            actual: actual.to_owned(),
        })],
    );
    assert!(!disconnected(effects));
}

#[test]
fn wrong_kind_for_corr_fails_the_ticket_table() {
    type Make = fn() -> Intent;
    let table: [(&str, Make, &str, ServerBody, &str); 3] = [
        (
            "mutation",
            send_turn,
            "Enqueued",
            wrong_body(),
            "ProjectList",
        ),
        (
            "read",
            list_projects,
            "ProfileList",
            wrong_body(),
            "ProjectList",
        ),
        (
            "other reply type",
            send_turn,
            "Enqueued",
            ServerBody::ProfileList(ProfileList {
                profiles: Vec::new(),
                title_profile: None,
                servers: Vec::new(),
            }),
            "ProfileList",
        ),
    ];
    for (case, make, expected, body, actual) in table {
        let mut harness = Harness::ready();
        let (id, effects) = harness.intent(make());
        let corr = sent_corr(&effects);
        let effects = harness.reply(corr, body);
        assert_unexpected(&effects, id, expected, actual);
        assert!(
            events(&effects).iter().any(|event| matches!(
                event,
                ClientEvent::Protocol {
                    violation: ProtocolViolation::WrongKind { .. },
                    ..
                }
            )),
            "{case}"
        );
        assert!(harness.state.outbox(master()).is_empty(), "{case}");
        // The corr is spent: the right reply arriving later is a violation, not a success.
        let late = harness.reply(corr, wrong_body());
        assert!(statuses(&late, id).is_empty(), "{case}");
    }
}

#[test]
fn unknown_kind_answering_a_pending_corr_fails_the_ticket() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(send_turn());
    let corr = sent_corr(&effects);
    let effects = harness.frame(unknown_frame(0x7001, corr.0, 0, FrameFlags::empty()));
    let found = statuses(&effects, id);
    assert!(matches!(
        found.as_slice(),
        [IntentStatus::Failed(
            IntentFailure::UnexpectedResponse { .. }
        )]
    ));
}

#[test]
fn unexpected_corr_is_a_violation_and_changes_nothing() {
    let cases = [
        wrong_body(),
        ServerBody::Pong(Pong {
            nonce: 1,
            server_time_ms: UnixMillis(0),
        }),
        error(&ErrorDetail::Cancelled),
    ];
    for body in cases {
        let mut harness = Harness::ready();
        let (id, effects) = harness.intent(send_turn());
        let live = sent_corr(&effects);
        let effects = harness.reply(Corr(live.0 + 1000), body);
        assert!(events(&effects).iter().any(|event| matches!(
            event,
            ClientEvent::Protocol {
                violation: ProtocolViolation::UnexpectedCorr { .. },
                ..
            }
        )));
        assert!(statuses(&effects, id).is_empty());
        assert_eq!(harness.state.outbox(master()).len(), 1);
    }
}

#[test]
fn response_with_zero_corr_never_completes_a_request() {
    let mut harness = Harness::ready();
    let (id, _) = harness.intent(send_turn());
    let effects = harness.notice(wrong_body());
    assert!(statuses(&effects, id).is_empty());
    assert!(events(&effects).iter().any(|event| matches!(
        event,
        ClientEvent::Protocol {
            violation: ProtocolViolation::UnexpectedCorr { corr: 0, .. },
            ..
        }
    )));
}

#[test]
fn push_with_corr_is_a_protocol_error_and_is_dropped() {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let effects = harness.frame(decoded(
        5,
        sub.0,
        FrameFlags::empty(),
        ServerBody::Live(protocol::Live { next: 1 }),
    ));
    assert!(events(&effects).iter().any(|event| matches!(
        event,
        ClientEvent::Protocol {
            violation: ProtocolViolation::PushWithCorr { corr: 5, .. },
            ..
        }
    )));
    assert_ne!(
        harness.session_view().sync,
        hn_code_client_state::view::SyncState::Live
    );
}

#[test]
fn connection_level_error_without_corr_is_reported() {
    let mut harness = Harness::ready();
    let effects = harness.notice(error(&ErrorDetail::InvalidFrame {
        reason: InvalidFrameReason::BODY_DECODE,
    }));
    assert!(events(&effects).iter().any(|event| matches!(
        event,
        ClientEvent::Protocol {
            violation: ProtocolViolation::ConnectionError(_),
            ..
        }
    )));
    assert!(!disconnected(&effects));
}

#[test]
fn undecodable_reply_fails_its_ticket_and_keeps_the_connection() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(list_projects());
    let corr = sent_corr(&effects);
    let effects = harness.frame(Decoded::BodyError {
        header: FrameHeader {
            flags: FrameFlags::empty(),
            kind: Kind::PROFILE_LIST,
            corr,
            sub: protocol::SubId(0),
            len: 0,
        },
        reason: BodyFault::Frame(InvalidFrameReason::BODY_DECODE),
    });
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::MalformedResponse)]
    );
    assert!(!disconnected(&effects));
}

#[test]
fn rpc_error_with_the_request_corr_reaches_the_ticket_with_its_detail() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(list_projects());
    let corr = sent_corr(&effects);
    let effects = harness.reply(
        corr,
        error(&ErrorDetail::NotFound {
            entity: NotFoundEntity::SESSION,
        }),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Failed(IntentFailure::Rejected(failure))] = found.as_slice() else {
        panic!("rejected, got {found:?}");
    };
    assert_eq!(failure.code, RpcCode::NotFound);
    assert_eq!(failure.message, "refused");
    assert!(matches!(failure.detail, RpcFailureDetail::NotFound(_)));
}

#[test]
fn read_past_its_deadline_times_out_and_the_connection_stays_up() {
    let mut harness = Harness::ready();
    let (id, _) = harness.intent(list_projects());
    let effects = harness.advance(Duration::from_secs(31));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::Timeout)]
    );
    assert!(!disconnected(&effects));
    assert_eq!(
        harness.state.connection(master()).unwrap().phase,
        MasterPhase::Ready
    );
}

#[test]
fn reads_while_disconnected_fail_at_once() {
    let mut harness = Harness::new();
    harness.add_master(None);
    let (id, effects) = harness.intent(list_projects());
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::NotConnected)]
    );
}

#[test]
fn intent_for_an_unknown_master_fails() {
    let mut harness = Harness::new();
    let (id, effects) = harness.intent(list_projects());
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::UnknownMaster)]
    );
}

#[test]
fn reads_over_the_inflight_cap_fail_as_busy() {
    let mut harness = Harness::ready();
    let mut last = None;
    for _ in 0..33 {
        let (id, effects) = harness.intent(list_projects());
        last = Some((id, effects));
    }
    let (id, effects) = last.expect("ran");
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::Busy)]
    );
}

#[test]
fn every_request_gets_a_distinct_nonzero_corr() {
    let mut harness = Harness::ready();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..10 {
        let (_, effects) = harness.intent(list_projects());
        let corr = sent_corr(&effects);
        assert_ne!(corr, Corr(0));
        assert!(seen.insert(corr));
    }
}

#[test]
fn a_matching_reply_completes_the_read() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(list_projects());
    let corr = sent_corr(&effects);
    let effects = harness.reply(
        corr,
        ServerBody::ProfileList(ProfileList {
            profiles: Vec::new(),
            title_profile: None,
            servers: Vec::new(),
        }),
    );
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Completed(IntentReply::Profiles {
            profiles: Vec::new(),
            title_profile: None,
            servers: Vec::new(),
        })]
    );
}

#[test]
fn over_long_input_is_rejected_locally_with_the_field_name() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Mutate(Mutation::RenameSession {
        session: qsession(),
        title: "x".repeat(300),
    }));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::InvalidRequest {
            field: String::from("title"),
        })]
    );
    assert!(sends(&effects).is_empty());
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn register_project_sends_the_owned_idempotency_key() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(Intent::Mutate(Mutation::RegisterProject {
        master: master(),
        name: String::from("hn-code"),
        repo_path: String::from("/repo"),
    }));
    let frames = sends(&effects);
    let ClientBody::RegisterProject(body) = &frames[0].body else {
        panic!("register project");
    };
    assert_eq!(
        harness.state.outbox(master())[0].idempotency_key,
        body.idempotency_key
    );
    assert_ne!(body.idempotency_key, IdempotencyKey::from_bytes([0; 16]));
}
