//! Durable outbox, cache warm start and revocation, as store effects (S3-3 §9).

use std::time::Duration;

use event_records::EventHash;
use hn_code_client_state::re_exports::Timestamp;
use hn_code_client_state::view::{
    ClientEvent, Delivery, Intent, IntentFailure, IntentStatus, MasterPhase, MasterSpec, Mutation,
    OutboxPersistence, OutboxState, QueueEntry, ReadRequest, SessionChange, SyncState,
    TurnOverrides, ViewSource,
};
use hn_code_client_state::{
    CacheMode, CacheWrite, CachedCursor, CachedMaster, CachedRecord, CatalogKey, CatalogRow,
    ClaimedIntent, ClientConfig, CursorScope, Effect, Input, MasterState, OutboxDurability,
    StoreWrite, StoredIntent, TransportEvent,
};
use id_base::{IdempotencyKey, SessionId};
use protocol::{
    ClientBody, FeedCursor, Goodbye, GoodbyeReason, Live, Page, ServerBody, SessionEvents,
    SessionListSnapshotPage, WireEvent,
};

use crate::common::{
    Chain, FEED_SUB, Harness, SESSION, events, master, qsession, sends, statuses, summary,
    turn_started, user_message,
};
use crate::fixtures::{enqueued, item, request, snapshot};

fn durable() -> ClientConfig {
    ClientConfig {
        outbox: OutboxDurability::Durable,
        cache: CacheMode::On,
        ..ClientConfig::default()
    }
}

fn harness(config: ClientConfig) -> Harness {
    let mut harness = Harness::with_config(config);
    harness.add_master(None);
    harness
}

fn ready(config: ClientConfig) -> Harness {
    let mut harness = harness(config);
    harness.connect_ready();
    harness
}

fn turn(text: &str) -> Intent {
    Intent::Mutate(Mutation::SendTurn {
        session: qsession(),
        markdown: text.to_owned(),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    })
}

fn writes(effects: &[Effect]) -> Vec<&StoreWrite> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Persist(write) => Some(write),
            _ => None,
        })
        .collect()
}

fn stored(effects: &[Effect]) -> Vec<StoredIntent> {
    writes(effects)
        .into_iter()
        .filter_map(|write| match write {
            StoreWrite::PutIntent { stored, .. } => Some(stored.clone()),
            _ => None,
        })
        .collect()
}

fn cache_writes(effects: &[Effect]) -> Vec<&CacheWrite> {
    writes(effects)
        .into_iter()
        .filter_map(|write| match write {
            StoreWrite::Cache(write) => Some(write),
            _ => None,
        })
        .collect()
}

fn claim(harness: &mut Harness, intent: u64, stored: StoredIntent) -> Vec<Effect> {
    harness.input(Input::IntentsClaimed {
        master: master(),
        intents: vec![ClaimedIntent {
            intent: hn_code_client_state::view::IntentId::new(intent),
            stored,
        }],
    })
}

fn turn_key(effects: &[Effect]) -> Option<IdempotencyKey> {
    sends(effects)
        .into_iter()
        .find_map(|frame| match &frame.body {
            ClientBody::EnqueueTurn(body) => Some(body.idempotency_key),
            _ => None,
        })
}

#[test]
fn durable_outbox_stores_a_queued_change_and_deletes_it_once_confirmed() {
    let mut harness = ready(durable());
    let (intent, effects) = harness.intent(turn("hello"));
    let stored = stored(&effects);
    // Queued and sent in one input: one write with the latest state.
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(stored[0].state, OutboxState::Sent);
    assert_eq!(stored[0].attempts, 1);
    assert_eq!(stored[0].session, Some(SESSION));
    assert!(writes(&effects).contains(&&StoreWrite::PutIntent {
        intent,
        stored: stored[0].clone(),
    }));
    let key = stored[0].idempotency_key;
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::EnqueueTurn(_)));
    let effects = harness.reply(
        corr,
        enqueued(item(1, 0, protocol::ItemState::QUEUED, 1), 1),
    );
    assert!(
        writes(&effects).contains(&&StoreWrite::RemoveIntent {
            master: master(),
            key
        }),
        "{:?}",
        writes(&effects)
    );
}

#[test]
fn outbox_rows_flag_changes_that_are_held_in_memory_only() {
    let mut harness = ready(durable());
    harness.intent(turn("hello"));
    // Over the stored bound: it needs an upload and has no stored form.
    let (_, effects) = harness.intent(turn(
        &"x".repeat(hn_code_client_state::MAX_OUTBOX_PAYLOAD_BYTES),
    ));
    assert_eq!(stored(&effects), [], "the long message is not written");
    let rows = harness.state.outbox(master());
    let persistence: Vec<_> = rows.iter().map(|row| row.persistence).collect();
    assert_eq!(
        persistence,
        [OutboxPersistence::Stored, OutboxPersistence::MemoryOnly]
    );

    let mut volatile = Harness::new();
    volatile.add_master(None);
    volatile.connect_ready();
    volatile.intent(turn("hello"));
    assert_eq!(
        volatile.state.outbox(master())[0].persistence,
        OutboxPersistence::MemoryOnly,
        "a volatile outbox stores nothing"
    );
}

#[test]
fn provisional_queue_rows_carry_their_outbox_persistence() {
    let mut harness = ready(durable());
    let sub = harness.open_queue();
    harness.push(sub, snapshot(Vec::new(), 1));
    harness.intent(turn("hello"));
    harness.intent(turn(
        &"x".repeat(hn_code_client_state::MAX_OUTBOX_PAYLOAD_BYTES),
    ));
    let persistence: Vec<_> = harness
        .queue()
        .lanes
        .iter()
        .flat_map(|lane| &lane.entries)
        .filter_map(|entry| match entry {
            QueueEntry::Provisional(row) => Some(row.persistence),
            _ => None,
        })
        .collect();
    assert_eq!(
        persistence,
        [OutboxPersistence::Stored, OutboxPersistence::MemoryOnly]
    );
}

#[test]
fn volatile_outbox_writes_nothing_and_says_so() {
    let mut harness = Harness::new();
    let effects = harness.add_master(None);
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::OutboxVolatile { .. }))
    );
    harness.connect_ready();
    let (_, effects) = harness.intent(turn("hello"));
    assert!(stored(&effects).is_empty());

    let mut durable = Harness::with_config(durable());
    let effects = durable.add_master(None);
    assert!(
        !events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::OutboxVolatile { .. }))
    );
}

#[test]
fn secret_bearing_and_invite_intents_are_never_written_to_the_outbox() {
    let mut harness = ready(durable());
    let profile = |secret: Option<&[u8]>| {
        Intent::Mutate(Mutation::AddProfile {
            master: master(),
            name: String::from("p"),
            provider: hn_code_client_state::view::ProviderView::OpenAi,
            model: String::from("gpt"),
            base_url: None,
            params: hn_code_client_state::view::ProfileParams::default(),
            secret: secret
                .map(|bytes| hn_code_client_state::view::SecretBytes::new(bytes.to_vec())),
        })
    };
    let (_, with_secret) = harness.intent(profile(Some(b"sk-live-secret")));
    let (_, without_secret) = harness.intent(profile(None));
    let (_, invite) = harness.intent(Intent::Mutate(Mutation::CreateInvite {
        master: master(),
        label: String::from("phone"),
        ttl_s: 300,
    }));
    for effects in [&with_secret, &without_secret, &invite] {
        assert!(writes(effects).is_empty(), "{:?}", writes(effects));
    }
    // Each still reaches the master.
    request(&with_secret, |body| {
        matches!(body, ClientBody::AddProfile(_))
    });
    request(&invite, |body| matches!(body, ClientBody::CreateInvite(_)));
}

#[test]
fn restored_pending_zero_attempts_cannot_reveal_message_text_as_unsent() {
    use hn_code_client_state::view::SendPreview;

    let mut source = harness(durable());
    let (_, effects) = source.intent(turn("may have been sent after this write"));
    let entry = stored(&effects).pop().unwrap();
    assert_eq!(entry.state, OutboxState::Pending);
    assert_eq!(entry.attempts, 0);

    let mut restored = harness(durable());
    claim(&mut restored, 91, entry);
    let rows = restored.state.outbox(master());
    assert_eq!(rows[0].state, OutboxState::Pending);
    assert_eq!(rows[0].attempts, 0);
    assert_eq!(rows[0].send_preview, Some(SendPreview::StatusOnly));
}

#[test]
fn claimed_sent_entry_is_resent_as_uncertain_under_its_stored_key() {
    let mut first = ready(durable());
    let (_, effects) = first.intent(turn("survives a restart"));
    let entry = stored(&effects).pop().unwrap();
    assert_eq!(entry.state, OutboxState::Sent);

    let mut second = harness(durable());
    let effects = claim(&mut second, 90, entry.clone());
    assert_eq!(
        statuses(&effects, hn_code_client_state::view::IntentId::new(90)),
        [&IntentStatus::Uncertain]
    );
    let rows = second.state.outbox(master());
    assert_eq!(rows[0].state, OutboxState::Uncertain);
    assert_eq!(rows[0].idempotency_key, entry.idempotency_key);
    let effects = second.connect_ready();
    assert_eq!(turn_key(&effects), Some(entry.idempotency_key));
}

#[test]
fn every_storable_change_round_trips_through_its_stored_form() {
    let session = qsession();
    let item_id = crate::fixtures::item_id(4);
    let mutations = vec![
        Mutation::RenameSession {
            session,
            title: String::from("renamed"),
        },
        Mutation::CancelQueueItem {
            session,
            item: item_id,
            expected_revision: Some(3),
        },
        Mutation::Execute {
            session,
            argv: vec![String::from("cargo"), String::from("test")],
            cwd: String::new(),
            timeout_s: 60,
        },
        Mutation::RespondPlan {
            session,
            plan: id_base::PlanId::from_bytes([6; 16]),
            expected_leaf: id_base::TurnId::from_bytes([7; 16]),
            answer: hn_code_client_state::view::PlanAnswer::Accept {
                start: hn_code_client_state::view::PlanStart::Fresh,
                note: Some(String::from("skip step 3")),
            },
        },
        Mutation::RespondPlan {
            session,
            plan: id_base::PlanId::from_bytes([6; 16]),
            expected_leaf: id_base::TurnId::from_bytes([7; 16]),
            answer: hn_code_client_state::view::PlanAnswer::Reject,
        },
        Mutation::RespondSummaryChoice {
            session,
            choice: id_base::SummaryChoiceId::from_bytes([8; 16]),
            writer: hn_code_client_state::view::SummaryWriter::Old,
        },
        Mutation::RenameDevice {
            master: master(),
            device: crate::common::paired_device().id,
            name: String::from("desk"),
        },
        Mutation::RevokeInvite {
            master: master(),
            invite: id_base::InviteId::from_bytes([5; 16]),
        },
        Mutation::UpdateProject {
            project: hn_code_client_state::view::Q::new(master(), crate::common::PROJECT),
            expected_revision: 3,
            name: Some(String::from("renamed")),
        },
        Mutation::ArchiveProject {
            project: hn_code_client_state::view::Q::new(master(), crate::common::PROJECT),
        },
        Mutation::UnarchiveProject {
            project: hn_code_client_state::view::Q::new(master(), crate::common::PROJECT),
            expected_revision: 4,
        },
    ];
    for mutation in mutations {
        let mut first = ready(durable());
        let (_, effects) = first.intent(Intent::Mutate(mutation));
        let original = sends(&effects)
            .into_iter()
            .find(|frame| !matches!(frame.body, ClientBody::Ping(_)))
            .map(|frame| format!("{:?}", frame.body))
            .unwrap();
        let entry = stored(&effects).pop().unwrap();
        let mut second = harness(durable());
        claim(&mut second, 7, entry);
        let effects = second.connect_ready();
        let resent: Vec<String> = sends(&effects)
            .into_iter()
            .map(|frame| format!("{:?}", frame.body))
            .collect();
        assert!(resent.contains(&original), "{original} not in {resent:?}");
    }
}

#[test]
fn claimed_entry_finished_in_this_run_is_deleted_instead_of_resent() {
    let mut harness = ready(durable());
    let (_, effects) = harness.intent(turn("once"));
    let entry = stored(&effects).pop().unwrap();
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::EnqueueTurn(_)));
    harness.reply(
        corr,
        enqueued(item(1, 0, protocol::ItemState::QUEUED, 1), 1),
    );
    // A claim answered before the delete was applied hands the entry back.
    let effects = claim(&mut harness, 50, entry.clone());
    assert!(turn_key(&effects).is_none());
    assert!(harness.state.outbox(master()).is_empty());
    assert_eq!(
        writes(&effects),
        [&StoreWrite::RemoveIntent {
            master: master(),
            key: entry.idempotency_key
        }]
    );
}

#[test]
fn unreadable_claimed_entry_fails_and_is_deleted() {
    let mut harness = ready(durable());
    let key = IdempotencyKey::from_bytes([0x44; 16]);
    let entry = StoredIntent {
        master: master(),
        idempotency_key: key,
        session: None,
        state: OutboxState::Pending,
        attempts: 0,
        created_at: Timestamp::UNIX_EPOCH,
        payload: vec![0xff, 0xff, 1, 2, 3],
    };
    let effects = claim(&mut harness, 3, entry);
    assert_eq!(
        statuses(&effects, hn_code_client_state::view::IntentId::new(3)),
        [&IntentStatus::Failed(IntentFailure::InvalidRequest {
            field: String::from("payload")
        })]
    );
    assert_eq!(
        writes(&effects),
        [&StoreWrite::RemoveIntent {
            master: master(),
            key
        }]
    );
}

#[test]
fn claimed_entry_older_than_the_outbox_age_is_abandoned_on_the_next_tick() {
    let mut first = ready(durable());
    let (_, effects) = first.intent(turn("stale"));
    let mut entry = stored(&effects).pop().unwrap();
    entry.created_at = Timestamp::UNIX_EPOCH;
    let mut second = harness(durable());
    claim(&mut second, 8, entry);
    let effects = second.advance(Duration::from_millis(1));
    assert_eq!(
        statuses(&effects, hn_code_client_state::view::IntentId::new(8)),
        [&IntentStatus::Failed(IntentFailure::Abandoned)]
    );
}

fn session_row(session: SessionId, title: &str, seq: u64) -> CatalogRow {
    CatalogRow {
        key: CatalogKey::Session(session),
        change_seq: seq,
        row: postcard::to_allocvec(&summary(session, title, 10)).unwrap(),
    }
}

fn cached(
    rows: Vec<CatalogRow>,
    cursor: u64,
    sessions: Vec<(SessionId, Vec<CachedRecord>)>,
) -> CachedMaster {
    CachedMaster {
        feed_cursor: Some(cursor),
        sessions,
        cursors: vec![CachedCursor {
            scope: CursorScope::Sessions,
            cursor,
        }],
        catalog: rows,
        dropped: Vec::new(),
    }
}

fn cached_record(event: &WireEvent) -> CachedRecord {
    CachedRecord {
        seq: event.seq,
        hash: EventHash::from_bytes(event.hash.into_bytes()),
        bytes: event.record.as_slice().to_vec(),
    }
}

fn load(harness: &mut Harness, cached: CachedMaster) -> Vec<Effect> {
    harness.input(Input::CacheLoaded {
        master: master(),
        cached: Box::new(cached),
    })
}

#[test]
fn warm_start_reads_the_session_list_offline_then_resumes_from_the_cached_cursor() {
    let mut harness = Harness::with_config(durable());
    harness.input(Input::AddMaster(MasterSpec {
        id: master(),
        label: String::from("local"),
        endpoints: vec![String::from("ws://127.0.0.1:1")],
        auto_connect: false,
        ticket: None,
        state: MasterState::Active,
    }));
    let effects = load(
        &mut harness,
        cached(vec![session_row(SESSION, "cached", 5)], 5, Vec::new()),
    );
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::CacheLoaded { sessions: 0, .. }))
    );
    let list = harness.state.session_list(master()).unwrap();
    assert!(list.loaded);
    assert_eq!(list.source, ViewSource::Cache);
    assert_eq!(list.sessions[0].title, "cached");

    let (_, effects) = harness.intent(Intent::Connect(master()));
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Connect { .. }))
    );
    let effects = harness.connect_ready();
    let (_, subscribe) = request(&effects, |body| {
        matches!(body, ClientBody::SubscribeSessionList(_))
    });
    let ClientBody::SubscribeSessionList(subscribe) = subscribe else {
        panic!("the matched request")
    };
    assert_eq!(subscribe.from, Some(FeedCursor { seq: 5 }));
    harness.push(FEED_SUB, ServerBody::Live(Live { next: 6 }));
    let list = harness.state.session_list(master()).unwrap();
    assert_eq!(list.source, ViewSource::Master);
    assert_eq!(list.sessions[0].title, "cached");
}

#[test]
fn unreadable_cached_catalog_is_ignored_and_the_feed_starts_from_a_snapshot() {
    let mut harness = harness(durable());
    let bad = CatalogRow {
        key: CatalogKey::Session(SESSION),
        change_seq: 5,
        row: vec![0xff; 8],
    };
    load(&mut harness, cached(vec![bad], 5, Vec::new()));
    assert!(!harness.state.session_list(master()).unwrap().loaded);
    let effects = harness.connect_ready();
    let (_, subscribe) = request(&effects, |body| {
        matches!(body, ClientBody::SubscribeSessionList(_))
    });
    let ClientBody::SubscribeSessionList(subscribe) = subscribe else {
        panic!("the matched request")
    };
    assert_eq!(subscribe.from, None);
    // The snapshot removes the row the cache could not read.
    let effects = harness.push(
        FEED_SUB,
        ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
            page: Page::Last,
            projects: Vec::new(),
            sessions: Vec::new(),
            cursor: FeedCursor { seq: 9 },
        }),
    );
    let cache = cache_writes(&effects);
    assert!(cache.contains(&&CacheWrite::CatalogRemoved {
        master: master(),
        key: CatalogKey::Session(SESSION)
    }));
    assert!(cache.contains(&&CacheWrite::Cursor {
        master: master(),
        scope: CursorScope::Sessions,
        cursor: 9
    }));
}

fn chain_events() -> Vec<WireEvent> {
    let mut chain = Chain::new(SESSION);
    vec![
        chain.genesis(master()),
        chain.event(turn_started(crate::common::TURN, None, None)),
        chain.event(user_message(crate::common::TURN, "from the cache")),
    ]
}

#[test]
fn cached_session_opens_offline_and_resubscribes_after_its_cached_head() {
    let events = chain_events();
    let records = events.iter().map(cached_record).collect();
    let mut harness = harness(durable());
    load(
        &mut harness,
        cached(Vec::new(), 1, vec![(SESSION, records)]),
    );
    harness.intent(Intent::OpenSession {
        session: qsession(),
        deltas: hn_code_client_state::view::DeltaPreference::On,
        follow: hn_code_client_state::view::FollowMode::Live,
    });
    let view = harness.session_view();
    assert_eq!(view.sync, SyncState::Cached);
    assert_eq!(view.head_seq, 3);
    assert_eq!(view.turns.len(), 1);

    let effects = harness.connect_ready();
    let (_, subscribe) = request(&effects, |body| {
        matches!(body, ClientBody::SubscribeSession(_))
    });
    let ClientBody::SubscribeSession(subscribe) = subscribe else {
        panic!("the matched request")
    };
    assert_eq!(subscribe.from.after_seq, 3);
    assert_eq!(subscribe.from.after_hash, Some(events[2].hash));
}

#[test]
fn tampered_cached_session_is_dropped_and_replayed_from_the_start() {
    let events = chain_events();
    let mut records: Vec<CachedRecord> = events.iter().map(cached_record).collect();
    let last = records[2].bytes.len() - 1;
    records[2].bytes[last] ^= 0x01;
    let mut harness = harness(durable());
    load(
        &mut harness,
        cached(Vec::new(), 1, vec![(SESSION, records)]),
    );
    let (_, effects) = harness.intent(Intent::OpenSession {
        session: qsession(),
        deltas: hn_code_client_state::view::DeltaPreference::On,
        follow: hn_code_client_state::view::FollowMode::Live,
    });
    assert!(cache_writes(&effects).contains(&&CacheWrite::DropSession {
        master: master(),
        session: SESSION
    }));
    assert_eq!(harness.session_view().head_seq, 0);
    let effects = harness.connect_ready();
    let (_, subscribe) = request(&effects, |body| {
        matches!(body, ClientBody::SubscribeSession(_))
    });
    let ClientBody::SubscribeSession(subscribe) = subscribe else {
        panic!("the matched request")
    };
    assert_eq!(subscribe.from.after_seq, 0);
}

#[test]
fn verified_records_and_catalog_rows_are_written_to_the_cache() {
    let mut harness = ready(durable());
    let effects = harness.push(
        FEED_SUB,
        ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
            page: Page::Last,
            projects: Vec::new(),
            sessions: vec![summary(SESSION, "live", 3)],
            cursor: FeedCursor { seq: 4 },
        }),
    );
    let cache = cache_writes(&effects);
    assert!(cache.iter().any(|write| matches!(
        write,
        CacheWrite::Catalog { row, .. } if row.key == CatalogKey::Session(SESSION) && row.change_seq == 4
    )));
    let sub = harness.open_session();
    let events = chain_events();
    let effects = harness.push(
        sub,
        ServerBody::SessionEvents(SessionEvents {
            events: events.clone(),
        }),
    );
    let records: Vec<_> = cache_writes(&effects)
        .into_iter()
        .filter_map(|write| match write {
            CacheWrite::Records { records, .. } => Some(records.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        records,
        [events.iter().map(cached_record).collect::<Vec<_>>()]
    );
}

#[test]
fn cache_mode_off_writes_no_cache_rows() {
    let mut harness = ready(ClientConfig {
        outbox: OutboxDurability::Durable,
        ..ClientConfig::default()
    });
    let effects = harness.push(
        FEED_SUB,
        ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
            page: Page::Last,
            projects: Vec::new(),
            sessions: vec![summary(SESSION, "live", 3)],
            cursor: FeedCursor { seq: 4 },
        }),
    );
    assert!(cache_writes(&effects).is_empty());
}

#[test]
fn revoked_master_purges_its_store_and_its_projections() {
    let mut harness = ready(durable());
    harness.push(
        FEED_SUB,
        ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
            page: Page::Last,
            projects: Vec::new(),
            sessions: vec![summary(SESSION, "live", 3)],
            cursor: FeedCursor { seq: 4 },
        }),
    );
    let (queued, _) = harness.intent(turn("doomed"));
    let effects = harness.notice(ServerBody::Goodbye(Goodbye {
        reason: GoodbyeReason::REVOKED,
        message: String::new(),
        retry_after_ms: None,
    }));
    assert!(writes(&effects).contains(&&StoreWrite::MasterRevoked { master: master() }));
    assert_eq!(
        statuses(&effects, queued).last(),
        Some(&&IntentStatus::Failed(IntentFailure::MasterUnavailable))
    );
    assert_eq!(
        harness.state.connection(master()).unwrap().phase,
        MasterPhase::Revoked
    );
    assert!(
        harness
            .state
            .session_list(master())
            .unwrap()
            .sessions
            .is_empty()
    );
    // Terminal: no reconnect.
    let effects = harness.advance(Duration::from_secs(120));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Connect { .. }))
    );
}

#[test]
fn registry_revoked_master_starts_revoked_and_never_connects() {
    let mut harness = Harness::with_config(durable());
    let effects = harness.input(Input::AddMaster(MasterSpec {
        id: master(),
        label: String::from("gone"),
        endpoints: vec![String::from("ws://127.0.0.1:1")],
        auto_connect: true,
        ticket: None,
        state: MasterState::Revoked,
    }));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Connect { .. }))
    );
    assert_eq!(
        harness.state.connection(master()).unwrap().phase,
        MasterPhase::Revoked
    );
    let (id, effects) = harness.intent(Intent::Connect(master()));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::MasterUnavailable)]
    );
}

#[test]
fn reaching_ready_records_it_in_the_registry() {
    let mut harness = harness(durable());
    let effects = harness.connect_ready();
    assert!(writes(&effects).contains(&&StoreWrite::MasterReady { master: master() }));
}

#[test]
fn integrity_failure_drops_the_cached_session() {
    let mut harness = ready(durable());
    let sub = harness.open_session();
    let mut events = chain_events();
    events[1].seq = 7;
    let effects = harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }));
    assert!(cache_writes(&effects).contains(&&CacheWrite::DropSession {
        master: master(),
        session: SESSION
    }));
}

#[test]
fn restored_send_keeps_its_text_when_its_master_is_unavailable() {
    use hn_code_client_state::view::{DraftFailure, IntentId};

    let mut previous = ready(durable());
    let (_, effects) = previous.intent(turn("recover after restart"));
    let stored = stored(&effects).remove(0);
    let mut reopened = Harness::with_config(durable());
    reopened.input(Input::AddMaster(MasterSpec {
        id: master(),
        label: "gone".into(),
        endpoints: Vec::new(),
        auto_connect: false,
        ticket: None,
        state: MasterState::Revoked,
    }));
    let effects = claim(&mut reopened, 42, stored);
    assert_eq!(
        statuses(&effects, IntentId::new(42)),
        [&IntentStatus::Failed(IntentFailure::MasterUnavailable)]
    );
    let requests = reopened.state.requests();
    let draft = requests.failed_drafts(qsession()).next().unwrap();
    assert_eq!(draft.text.as_ref(), "recover after restart");
    assert_eq!(
        draft.failure,
        DraftFailure::Failed(IntentFailure::MasterUnavailable)
    );
}

/// Asks where the scratch folder of the open session is; the master says `root`.
fn learn_root(harness: &mut Harness, root: Option<&str>) -> Vec<Effect> {
    let read = Intent::Read(ReadRequest::GetSession(qsession()));
    let (_, effects) = harness.intent(read);
    let (corr, _) = request(&effects, |body| matches!(body, ClientBody::GetSession(_)));
    harness.reply(
        corr,
        ServerBody::SessionDetail(protocol::SessionDetail {
            session: summary(SESSION, "a", 5),
            head_hash: None,
            active_leaf: None,
            policy: protocol::SessionPolicyW {
                mode: protocol::Mode::new(0),
                default_profile: None,
                allow_rules: Vec::new(),
                approval_timeout_s: None,
                as_of_seq: 3,
            },
            context: None,
            scratch_root: root.map(str::to_owned),
        }),
    )
}

#[test]
fn a_cached_session_learns_its_scratch_folder_late_and_keeps_it_while_offline() {
    let records = chain_events().iter().map(cached_record).collect();
    let mut harness = harness(durable());
    load(
        &mut harness,
        cached(Vec::new(), 1, vec![(SESSION, records)]),
    );
    harness.intent(Intent::OpenSession {
        session: qsession(),
        deltas: hn_code_client_state::view::DeltaPreference::On,
        follow: hn_code_client_state::view::FollowMode::Live,
    });
    let root = |harness: &Harness| harness.session_view().scratch_root;
    harness.intent(Intent::Read(ReadRequest::GetSession(qsession())));
    assert_eq!(root(&harness), None, "not connected");

    harness.connect_ready();
    let news = |effects: &[Effect]| {
        events(effects).iter().any(|event| {
            matches!(event, ClientEvent::Session { session, change: SessionChange::Metadata }
                if *session == qsession())
        })
    };
    assert!(news(&learn_root(&mut harness, Some("/data/scratch"))));
    assert_eq!(root(&harness).as_deref(), Some("/data/scratch"));
    assert!(!news(&learn_root(&mut harness, Some("/data/scratch"))));
    harness.transport(TransportEvent::Closed);
    assert_eq!(root(&harness).as_deref(), Some("/data/scratch"));
}
