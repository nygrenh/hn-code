//! Session lifecycle intents, the session-list overlay, search, per-turn
//! overrides, and secret-bearing changes kept out of the outbox.

use std::time::Duration;

use hn_code_client_state::TransportEvent;
use hn_code_client_state::view::{
    Delivery, IncludeArchived, Intent, IntentFailure, IntentReply, IntentStatus, Mode, Mutation,
    MutationKind, ProfileParams, ReadRequest, Replayed, SecretBytes, TurnOverrides,
};
use protocol::{
    Archived, ClientBody, FeedCursor, Page, ServerBody, SessionDeleted, SessionListSnapshotPage,
    SessionUpdated,
};

use crate::common::{
    FEED_SUB, Harness, OTHER_SESSION, SESSION, master, qsession, statuses, summary,
};
use crate::fixtures::request;

fn listed() -> Harness {
    let mut harness = Harness::ready();
    harness.push(
        FEED_SUB,
        ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
            page: Page::Last,
            projects: Vec::new(),
            sessions: vec![
                summary(SESSION, "first", 10),
                summary(OTHER_SESSION, "second", 5),
            ],
            cursor: FeedCursor { seq: 3 },
        }),
    );
    harness
}

fn row(
    harness: &Harness,
    session: id_base::SessionId,
) -> Option<hn_code_client_state::view::SessionRow> {
    harness
        .state
        .session_list(master())?
        .sessions
        .into_iter()
        .find(|row| *row.id.id() == session)
}

#[test]
fn archive_is_shown_at_once_and_the_reply_row_replaces_the_feed_row() {
    let mut harness = listed();
    let (id, effects) = harness.mutate(Mutation::ArchiveSession {
        session: qsession(),
    });
    let (corr, body) = request(&effects, |body| {
        matches!(body, ClientBody::ArchiveSession(_))
    });
    assert!(matches!(body, ClientBody::ArchiveSession(archive) if archive.session_id == SESSION));
    assert!(row(&harness, SESSION).unwrap().archived, "optimistic");
    assert_eq!(
        harness.state.outbox(master())[0].kind,
        MutationKind::ArchiveSession
    );
    let mut archived = summary(SESSION, "first", 10);
    archived.flags.archived = Archived::Yes;
    let effects = harness.reply(
        corr,
        ServerBody::SessionUpdated(SessionUpdated {
            session: archived,
            replayed: protocol::Replayed::No,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::Session(
            _,
            Replayed::No
        ))]
    ));
    assert!(row(&harness, SESSION).unwrap().archived, "confirmed");
}

#[test]
fn refused_archive_reverts_the_overlay() {
    let mut harness = listed();
    let (id, effects) = harness.mutate(Mutation::ArchiveSession {
        session: qsession(),
    });
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::ArchiveSession(_))
    });
    let busy = protocol::PreconditionCurrent::SessionBusy(protocol::SessionStatus::RUNNING);
    let effects = harness.reply(corr, crate::fixtures::precondition(&busy));
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(IntentFailure::Conflict(_))]
    ));
    assert!(!row(&harness, SESSION).unwrap().archived);
}

#[test]
fn unarchive_and_rename_are_overlaid_and_sent() {
    let mut harness = listed();
    harness.transport(TransportEvent::Closed);
    harness.mutate(Mutation::RenameSession {
        session: qsession(),
        title: String::from("renamed"),
    });
    assert_eq!(row(&harness, SESSION).unwrap().title, "renamed");
    harness.mutate(Mutation::UnarchiveSession {
        session: qsession(),
    });
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    request(&effects, |body| {
        matches!(body, ClientBody::RenameSession(_))
    });
}

#[test]
fn delete_hides_the_row_and_its_reply_removes_it() {
    let mut harness = listed();
    let (id, effects) = harness.mutate(Mutation::DeleteSession {
        session: qsession(),
    });
    assert!(row(&harness, SESSION).is_none());
    assert!(row(&harness, OTHER_SESSION).is_some());
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::DeleteSession(_))
    });
    let effects = harness.reply(
        corr,
        ServerBody::SessionDeleted(SessionDeleted {
            session_id: SESSION,
            replayed: protocol::Replayed::Yes,
        }),
    );
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Completed(IntentReply::SessionDeleted(
            qsession(),
            Replayed::Yes
        ))]
    );
    assert!(row(&harness, SESSION).is_none());
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn search_reads_one_page_of_sessions() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::SearchSessions {
        master: master(),
        query: String::from("fir"),
        project: None,
        include_archived: IncludeArchived::Yes,
        limit: 10,
    }));
    let (corr, body) = request(&effects, |body| {
        matches!(body, ClientBody::SearchSessions(_))
    });
    assert!(matches!(body, ClientBody::SearchSessions(search)
        if search.query == "fir" && search.include_archived == Archived::Yes));
    let effects = harness.reply(
        corr,
        ServerBody::SessionPage(protocol::SessionPage {
            sessions: vec![summary(SESSION, "first", 10)],
            next: None,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::Sessions { rows, next: None })] if rows.len() == 1
    ));
}

#[test]
fn empty_search_is_refused_locally() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::SearchSessions {
        master: master(),
        query: String::new(),
        project: None,
        include_archived: IncludeArchived::No,
        limit: 10,
    }));
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(IntentFailure::InvalidRequest { .. })]
    ));
}

#[test]
fn send_carries_its_per_turn_profile_and_mode() {
    let mut harness = Harness::ready();
    let profile = id_base::ProfileId::from_bytes([8; 16]);
    let (_, effects) = harness.mutate(Mutation::SendTurn {
        session: qsession(),
        markdown: String::from("plan it"),
        overrides: TurnOverrides {
            profile: Some(profile),
            mode: Some(Mode::Plan),
        },
        delivery: Delivery::Steer,
    });
    let (_, body) = request(&effects, |body| matches!(body, ClientBody::EnqueueTurn(_)));
    let ClientBody::EnqueueTurn(turn) = body else {
        panic!("matched above");
    };
    assert_eq!(turn.item.overrides.profile, Some(profile));
    assert_eq!(
        turn.item.overrides.mode.map(|mode| mode.get()),
        Some(Mode::Plan.code())
    );
    assert_eq!(turn.item.delivery, protocol::Delivery::Steer);
}

fn add_profile() -> Mutation {
    Mutation::AddProfile {
        master: master(),
        name: String::from("p"),
        provider: hn_code_client_state::view::ProviderView::OpenAi,
        model: String::from("m"),
        base_url: None,
        params: ProfileParams::default(),
        secret: Some(SecretBytes::new(b"sk-secret".to_vec())),
    }
}

#[test]
fn secret_change_never_enters_the_outbox() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.mutate(add_profile());
    request(&effects, |body| matches!(body, ClientBody::AddProfile(_)));
    assert!(statuses(&effects, id).is_empty(), "not queued");
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn secret_change_while_disconnected_fails_instead_of_waiting() {
    let mut harness = Harness::new();
    harness.add_master(None);
    let (id, effects) = harness.mutate(add_profile());
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::NotConnected)]
    );
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn secret_change_lost_with_the_connection_is_not_resent() {
    let mut harness = Harness::ready();
    let (id, _) = harness.mutate(add_profile());
    let effects = harness.transport(TransportEvent::Closed);
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::ConnectionLost)]
    );
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    assert!(
        crate::fixtures::requests(&effects)
            .iter()
            .all(|(_, body)| !matches!(body, ClientBody::AddProfile(_)))
    );
}
