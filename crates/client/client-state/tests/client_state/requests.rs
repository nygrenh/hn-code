//! Resource fetches and pending actions observed through the state machine.

use hn_code_client_state::ClientConfig;
use hn_code_client_state::view::{
    Delivery, DraftFailure, Fetch, Intent, IntentFailure, IntentReply, MAX_PENDING, Mutation,
    PendingState, Q, ReadRequest, RemoteSource, Target, TurnOverrides,
};
use id_base::{DeviceId, SessionId};
use protocol::{ClientBody, DeviceInfo, DeviceList, IsSelf, ServerBody, UnixMillis};

use crate::common::{Harness, master, qsession};
use crate::fixtures::request;

fn device_reply(name: &str) -> ServerBody {
    ServerBody::DeviceList(DeviceList {
        devices: vec![DeviceInfo {
            device_id: DeviceId::from_bytes([4; 32]),
            name: name.into(),
            kind: protocol::DeviceKind::new(1),
            paired_at_ms: UnixMillis(0),
            paired_via: None,
            last_seen_ms: UnixMillis(0),
            revoked_at_ms: None,
            revoked_by: None,
            this_connection: IsSelf::Yes,
            ext: Vec::new(),
        }],
    })
}

fn read_devices(harness: &mut Harness, query: &ReadRequest) -> protocol::Corr {
    let (_, effects) = harness.intent(Intent::Read(query.clone()));
    request(&effects, |body| matches!(body, ClientBody::ListDevices(_))).0
}

#[test]
fn latest_resource_fetch_survives_late_reply_and_keeps_stale_rows_on_failure() {
    let mut harness = Harness::ready();
    let query = ReadRequest::ListDevices(master());
    assert_eq!(harness.state.requests().remote(&query).fetch, Fetch::Idle);
    let initial = read_devices(&mut harness, &query);
    assert_eq!(
        harness.state.requests().remote(&query).fetch,
        Fetch::InFlight
    );
    harness.reply(initial, device_reply("initial"));

    let older = read_devices(&mut harness, &query);
    let latest = read_devices(&mut harness, &query);
    let state = harness.state.requests().remote(&query);
    assert_eq!(state.fetch, Fetch::InFlight);
    assert_eq!(state.source, RemoteSource::Live);

    harness.reply(older, device_reply("stale"));
    let state = harness.state.requests().remote(&query);
    assert_eq!(state.fetch, Fetch::InFlight);
    let initial = state.value.unwrap();
    let IntentReply::Devices(devices) = initial.as_ref() else {
        panic!("devices")
    };
    assert_eq!(devices[0].name, "initial");

    harness.reply(
        latest,
        ServerBody::InviteList(protocol::InviteList {
            invites: Vec::new(),
        }),
    );
    let state = harness.state.requests().remote(&query);
    assert!(matches!(
        state.fetch,
        Fetch::Failed(IntentFailure::UnexpectedResponse { .. })
    ));
    assert_eq!(state.value.as_ref(), Some(&initial));
    assert_eq!(
        harness
            .state
            .requests()
            .remote(&ReadRequest::ListInvites(master()))
            .value,
        None
    );

    harness.intent(Intent::Disconnect(master()));
    harness.intent(Intent::Read(query.clone()));
    let state = harness.state.requests().remote(&query);
    assert_eq!(state.fetch, Fetch::Failed(IntentFailure::NotConnected));
    assert_eq!(state.source, RemoteSource::Cache);
    assert_eq!(state.value, Some(initial));
}

#[test]
fn bound_evicts_oldest_pending_view_and_keeps_failed_send_text() {
    let mut harness = Harness::with_config(ClientConfig {
        max_outbox: MAX_PENDING + 2,
        ..ClientConfig::default()
    });
    harness.add_master(None);
    let (send, _) = harness.mutate(Mutation::SendTurn {
        session: qsession(),
        markdown: "retain this message".into(),
        delivery: Delivery::NextTurn,
        overrides: TurnOverrides::default(),
    });
    assert_eq!(
        harness
            .state
            .requests()
            .pending_for(Target::Session(qsession()))
            .unwrap()
            .state,
        PendingState::Queued
    );
    for index in 0..MAX_PENDING {
        let session = Q::new(
            master(),
            SessionId::from_bytes((index as u128 + 16).to_be_bytes()),
        );
        let target = Target::Session(session);
        let (id, _) = harness.mutate(Mutation::RenameSession {
            session,
            title: "title".into(),
        });
        assert_eq!(
            harness.state.requests().pending_for(target).unwrap().intent,
            id
        );
    }
    assert!(
        harness
            .state
            .requests()
            .pending_for(Target::Session(qsession()))
            .is_none()
    );
    assert_eq!(harness.state.outbox(master()).len(), MAX_PENDING + 1);
    harness.input(hn_code_client_state::Input::RemoveMaster(master()));
    let draft = harness
        .state
        .requests()
        .failed_drafts(qsession())
        .next()
        .unwrap();
    assert_eq!(draft.intent, send);
    assert_eq!(draft.text.as_ref(), "retain this message");
    assert_eq!(
        draft.failure,
        DraftFailure::Failed(IntentFailure::MasterUnavailable)
    );
}

#[test]
fn newest_pending_action_on_a_target_takes_precedence() {
    let mut harness = Harness::ready();
    let session = qsession();
    let target = Target::Session(session);
    let (older, first) = harness.mutate(Mutation::RenameSession {
        session,
        title: "first".into(),
    });
    let (newer, _) = harness.mutate(Mutation::RenameSession {
        session,
        title: "latest".into(),
    });
    assert_eq!(
        harness.state.requests().pending_for(target).unwrap().intent,
        newer
    );

    let (corr, _) = request(&first, |body| matches!(body, ClientBody::RenameSession(_)));
    harness.reply(
        corr,
        crate::fixtures::precondition(&protocol::PreconditionCurrent::Archived),
    );
    assert_eq!(
        harness.state.requests().pending_for(target).unwrap().intent,
        newer
    );
    assert!(harness.state.requests().outcome_for(target).is_none());
    assert_ne!(older, newer);
}

#[test]
fn resource_cache_evicts_old_queries_and_omits_oversized_keys() {
    use hn_code_client_state::view::IncludeArchived;

    let mut harness = Harness::new();
    harness.add_master(None);
    let search = |index: usize| ReadRequest::SearchSessions {
        master: master(),
        query: format!("match {index}"),
        project: None,
        include_archived: IncludeArchived::No,
        limit: 10,
    };
    for index in 0..300 {
        harness.intent(Intent::Read(search(index)));
    }
    let requests = harness.state.requests();
    assert_eq!(requests.remote(&search(0)).fetch, Fetch::Idle);
    assert_eq!(
        requests.remote(&search(299)).fetch,
        Fetch::Failed(IntentFailure::NotConnected)
    );

    let oversized = ReadRequest::SearchSessions {
        master: master(),
        query: "x".repeat(protocol::MAX_TITLE + 1),
        project: None,
        include_archived: IncludeArchived::No,
        limit: 10,
    };
    harness.intent(Intent::Read(oversized.clone()));
    assert_eq!(
        harness.state.requests().remote(&oversized).fetch,
        Fetch::Idle
    );
}
