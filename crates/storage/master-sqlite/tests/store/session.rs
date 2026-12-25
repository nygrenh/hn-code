//! Session lifecycle paths, the `summary_version` guard and index reads.
use catalog::{
    Actor, AdoptSession, Archival, ArchiveSession, ArchivedFilter, AttentionChange,
    AvailabilityReason, BootEpoch, CatalogEntity, CreateSessionBegin, CreateSessionFinish,
    DeleteRequest, DeleteSessionBegin, DeleteSessionFinish, ErrorKind, IdempotencyClaim,
    IdempotencyState, IndexUpdate, IndexUpdateDrop, IndexUpdateOutcome, MasterStore,
    PendingResolution, Precondition, Resolutions, SessionActivity, SessionAvailability,
    SessionFilter, SessionIndexEntry, SessionLifecycle, SessionStatus, SessionSummary,
    SessionTitle, TitleSearch, TitleSearchQuery, TombstoneTarget, UnarchiveSession,
};
use id_base::{ApprovalId, ProjectId};

use crate::support::{
    Fixture, at, completion, kind_of, limit, outcome, project_id, session_id, summary,
};

const ALL: SessionFilter = SessionFilter {
    project: None,
    archived: ArchivedFilter::Include,
};

fn archive(n: u8, offset: i64) -> ArchiveSession {
    ArchiveSession {
        session_id: session_id(n),
        by: Actor::Master,
        at: at(offset),
    }
}

fn delete_begin(n: u8, claim: IdempotencyClaim) -> DeleteSessionBegin {
    DeleteSessionBegin {
        session_id: session_id(n),
        by: Actor::Master,
        at: at(30),
        claim,
    }
}

fn delete_finish(n: u8) -> DeleteSessionFinish {
    DeleteSessionFinish {
        session_id: session_id(n),
        removed_by: Actor::Master,
        removed_at: at(40),
        outcome: outcome(b"finished"),
    }
}

fn index_update(n: u8, summary: SessionSummary) -> IndexUpdate {
    IndexUpdate::new(
        session_id(n),
        summary,
        AttentionChange::Keep,
        Resolutions::default(),
    )
    .expect("update")
}

fn not_found(entity: CatalogEntity) -> ErrorKind {
    ErrorKind::NotFound { entity }
}

async fn project(fixture: &Fixture) -> ProjectId {
    fixture.project(1).await.project_id
}

async fn stored(fixture: &Fixture, n: u8) -> SessionIndexEntry {
    fixture.store.get_session(session_id(n)).await.expect("get")
}

#[tokio::test]
async fn create_begin_writes_a_hidden_row_and_a_linked_pending_record() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    let (entry, claim) = fixture.creating(project, 5).await;
    assert_eq!(entry.parts().lifecycle, SessionLifecycle::Creating);
    assert!(
        fixture
            .store
            .list_sessions(ALL, None, limit(8))
            .await
            .expect("list")
            .items
            .is_empty()
    );
    let scanned = fixture
        .store
        .scan_sessions(None, limit(8))
        .await
        .expect("scan");
    assert_eq!(scanned.items, [entry]);
    let pending = fixture
        .store
        .list_pending_idempotency(limit(8))
        .await
        .expect("pending");
    assert_eq!(pending.first().expect("record").claim, claim);
}

#[tokio::test]
async fn create_finish_activates_the_row_and_completes_the_record() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    let (begun, claim) = fixture.creating(project, 5).await;
    let mut real = summary(5, 3, SessionStatus::Queued);
    real.title = SessionTitle::try_from("Real title").expect("title");
    let finished = fixture
        .store
        .create_session_finish(CreateSessionFinish {
            session_id: session_id(5),
            summary: real.clone(),
            completion: completion(&claim),
        })
        .await
        .expect("finish");
    assert_eq!(finished.parts().lifecycle, SessionLifecycle::Active);
    assert_eq!(finished.parts().summary, real);
    assert!(finished.parts().change_seq > begun.parts().change_seq);
    let record = fixture
        .store
        .idempotency_lookup(claim.reference)
        .await
        .expect("lookup")
        .expect("record");
    assert!(matches!(record.state, IdempotencyState::Done { .. }));
    assert!(
        fixture
            .store
            .list_pending_idempotency(limit(8))
            .await
            .expect("pending")
            .is_empty()
    );
}

#[tokio::test]
async fn create_finish_needs_a_creating_row_and_a_linked_pending_record() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    let (_, claim) = fixture.creating(project, 5).await;
    let finish = |n, claim: &IdempotencyClaim| CreateSessionFinish {
        session_id: session_id(n),
        summary: summary(n, 1, SessionStatus::Idle),
        completion: completion(claim),
    };
    assert_eq!(
        kind_of(fixture.store.create_session_finish(finish(9, &claim)).await),
        not_found(CatalogEntity::Session)
    );
    let unrelated = fixture.claim();
    assert_eq!(
        kind_of(
            fixture
                .store
                .create_session_finish(finish(5, &unrelated))
                .await
        ),
        not_found(CatalogEntity::Idempotency)
    );
    assert_eq!(
        stored(&fixture, 5).await.parts().lifecycle,
        SessionLifecycle::Creating,
        "the failure wrote nothing"
    );
    fixture
        .store
        .create_session_finish(finish(5, &claim))
        .await
        .expect("finish");
    assert_eq!(
        kind_of(fixture.store.create_session_finish(finish(5, &claim)).await),
        not_found(CatalogEntity::Session),
        "the row is no longer creating"
    );
}

#[tokio::test]
async fn abandoning_a_create_removes_row_and_record_and_a_retry_makes_one_session() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    let (_, claim) = fixture.creating(project, 5).await;
    let position = fixture.store.feed_position().await.expect("position");
    fixture
        .store
        .abandon_session_create(session_id(5))
        .await
        .expect("abandon");
    assert_eq!(
        kind_of(fixture.store.get_session(session_id(5)).await),
        not_found(CatalogEntity::Session)
    );
    assert!(
        fixture
            .store
            .idempotency_lookup(claim.reference)
            .await
            .expect("lookup")
            .is_none()
    );
    assert_eq!(
        fixture.store.feed_position().await.expect("position"),
        position,
        "an invisible row leaves no tombstone"
    );
    assert_eq!(
        kind_of(fixture.store.abandon_session_create(session_id(5)).await),
        not_found(CatalogEntity::Session)
    );

    fixture
        .store
        .create_session_begin(CreateSessionBegin {
            session_id: session_id(5),
            project_id: project,
            summary: summary(5, 1, SessionStatus::Idle),
            created_by: Actor::Master,
            created_at: at(0),
            claim,
        })
        .await
        .expect("retry with the same key");
    let scanned = fixture
        .store
        .scan_sessions(None, limit(8))
        .await
        .expect("scan");
    assert_eq!(scanned.items.len(), 1);
}

#[tokio::test]
async fn abandon_refuses_a_row_that_is_not_creating() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 5).await;
    assert_eq!(
        kind_of(fixture.store.abandon_session_create(session_id(5)).await),
        not_found(CatalogEntity::Session)
    );
    fixture
        .store
        .get_session(session_id(5))
        .await
        .expect("the row stays");
}

#[tokio::test]
async fn create_begin_checks_project_key_and_session_id() {
    let fixture = Fixture::new().await;
    let project_id_value = project(&fixture).await;
    let begin = |project, n, claim| CreateSessionBegin {
        session_id: session_id(n),
        project_id: project,
        summary: summary(n, 1, SessionStatus::Idle),
        created_by: Actor::Master,
        created_at: at(0),
        claim,
    };
    assert_eq!(
        kind_of(
            fixture
                .store
                .create_session_begin(begin(project_id(9), 5, fixture.claim()))
                .await
        ),
        not_found(CatalogEntity::Project)
    );
    let (_, claim) = fixture.creating(project_id_value, 5).await;
    assert_eq!(
        kind_of(
            fixture
                .store
                .create_session_begin(begin(project_id_value, 6, claim))
                .await
        ),
        ErrorKind::IdempotencyConflict
    );
    assert_eq!(
        kind_of(
            fixture
                .store
                .create_session_begin(begin(project_id_value, 5, fixture.claim()))
                .await
        ),
        ErrorKind::Conflict {
            entity: CatalogEntity::Session,
            field: "session_id"
        }
    );
}

#[tokio::test]
async fn create_begin_refuses_an_archived_project() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture
        .store
        .archive_project(
            catalog::ArchiveProject {
                project_id: project,
                by: Actor::Master,
                at: at(9),
            },
            fixture.write(),
        )
        .await
        .expect("archive");
    assert_eq!(
        kind_of(
            fixture
                .store
                .create_session_begin(CreateSessionBegin {
                    session_id: session_id(5),
                    project_id: project,
                    summary: summary(5, 1, SessionStatus::Idle),
                    created_by: Actor::Master,
                    created_at: at(0),
                    claim: fixture.claim(),
                })
                .await
        ),
        ErrorKind::PreconditionFailed {
            reason: Precondition::ProjectArchived
        }
    );
}

#[tokio::test]
async fn adoption_inserts_an_active_row_and_checks_project_and_id() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    let adopt = |project, n| AdoptSession {
        session_id: session_id(n),
        project_id: project,
        summary: summary(n, 4, SessionStatus::Idle),
        created_by: Actor::Master,
        created_at: at(0),
    };
    let entry = fixture
        .store
        .adopt_session(adopt(project, 5))
        .await
        .expect("adopt");
    assert_eq!(entry.parts().lifecycle, SessionLifecycle::Active);
    assert_eq!(entry.parts().summary.summary_version.get(), 4);
    assert_eq!(
        kind_of(fixture.store.adopt_session(adopt(project, 5)).await),
        ErrorKind::Conflict {
            entity: CatalogEntity::Session,
            field: "session_id"
        }
    );
    assert_eq!(
        kind_of(fixture.store.adopt_session(adopt(project_id(9), 6)).await),
        not_found(CatalogEntity::Project)
    );
}

#[tokio::test]
async fn archive_and_unarchive_round_trip_and_repeats_take_no_seq() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 5).await;
    let archived = fixture
        .store
        .archive_session(archive(5, 10), fixture.write())
        .await
        .expect("archive");
    assert_eq!(
        archived.parts().lifecycle,
        SessionLifecycle::Archived(Archival {
            at: at(10),
            by: Actor::Master
        })
    );
    let again = fixture
        .store
        .archive_session(archive(5, 20), fixture.write())
        .await
        .expect("repeat");
    assert_eq!(again, archived, "the first attribution stays");

    let command = UnarchiveSession {
        session_id: session_id(5),
    };
    let active = fixture
        .store
        .unarchive_session(command, fixture.write())
        .await
        .expect("unarchive");
    assert_eq!(active.parts().lifecycle, SessionLifecycle::Active);
    assert!(active.parts().change_seq > archived.parts().change_seq);
    let repeat = fixture
        .store
        .unarchive_session(command, fixture.write())
        .await
        .expect("repeat");
    assert_eq!(repeat, active);
}

#[tokio::test]
async fn archive_treats_hidden_rows_as_missing() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.creating(project, 5).await;
    assert_eq!(
        kind_of(
            fixture
                .store
                .archive_session(archive(5, 10), fixture.write())
                .await
        ),
        not_found(CatalogEntity::Session)
    );
    fixture.session(project, 6).await;
    fixture
        .store
        .delete_session_begin(delete_begin(6, fixture.claim()))
        .await
        .expect("delete begin");
    let unarchive = UnarchiveSession {
        session_id: session_id(6),
    };
    assert_eq!(
        kind_of(
            fixture
                .store
                .unarchive_session(unarchive, fixture.write())
                .await
        ),
        not_found(CatalogEntity::Session)
    );
}

#[tokio::test]
async fn delete_begin_refuses_busy_sessions_and_writes_nothing() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 5).await;
    fixture
        .store
        .apply_index_update(index_update(5, summary(5, 2, SessionStatus::Running)))
        .await
        .expect("update");
    let claim = fixture.claim();
    let head = fixture.head().await;
    assert_eq!(
        kind_of(
            fixture
                .store
                .delete_session_begin(delete_begin(5, claim.clone()))
                .await
        ),
        ErrorKind::PreconditionFailed {
            reason: Precondition::SessionBusy(SessionActivity {
                queued_items: 0,
                running_or_stopping: true,
                pending_approval: false,
            })
        }
    );
    assert_eq!(fixture.head().await, head);
    assert!(
        fixture
            .store
            .idempotency_lookup(claim.reference)
            .await
            .expect("lookup")
            .is_none()
    );

    fixture
        .store
        .apply_index_update(index_update(
            5,
            summary(
                5,
                3,
                SessionStatus::AwaitingApproval(
                    ApprovalId::from_bytes([8; 16]),
                    std::num::NonZeroU32::MIN,
                ),
            ),
        ))
        .await
        .expect("update");
    assert!(matches!(
        kind_of(
            fixture
                .store
                .delete_session_begin(delete_begin(5, fixture.claim()))
                .await
        ),
        ErrorKind::PreconditionFailed { .. }
    ));
}

#[tokio::test]
async fn delete_begin_on_a_creating_or_missing_row_is_not_found() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.creating(project, 5).await;
    for n in [5, 9] {
        assert_eq!(
            kind_of(
                fixture
                    .store
                    .delete_session_begin(delete_begin(n, fixture.claim()))
                    .await
            ),
            not_found(CatalogEntity::Session)
        );
    }
}

#[tokio::test]
async fn delete_begin_then_finish_leaves_a_tombstone_and_a_done_record() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 5).await;
    fixture
        .store
        .archive_session(archive(5, 10), fixture.write())
        .await
        .expect("archive");
    let claim = fixture.claim();
    let deleting = fixture
        .store
        .delete_session_begin(delete_begin(5, claim.clone()))
        .await
        .expect("begin");
    assert_eq!(
        deleting.parts().lifecycle,
        SessionLifecycle::Deleting(DeleteRequest {
            at: at(30),
            by: Actor::Master
        }),
        "the archive attribution is replaced"
    );
    let pending = fixture
        .store
        .list_pending_idempotency(limit(8))
        .await
        .expect("pending");
    assert_eq!(pending.first().expect("record").session_id, session_id(5));

    let tombstone = fixture
        .store
        .delete_session_finish(delete_finish(5))
        .await
        .expect("finish");
    assert_eq!(tombstone.target, TombstoneTarget::Session(session_id(5)));
    assert_eq!(tombstone.removed_at, at(40));
    assert!(tombstone.seq > deleting.parts().change_seq);
    assert_eq!(
        kind_of(fixture.store.get_session(session_id(5)).await),
        not_found(CatalogEntity::Session)
    );
    let record = fixture
        .store
        .idempotency_lookup(claim.reference)
        .await
        .expect("lookup")
        .expect("record");
    assert!(matches!(record.state, IdempotencyState::Done { .. }));
}

#[tokio::test]
async fn delete_finish_needs_a_deleting_row_but_no_pending_record() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 5).await;
    let claim = fixture.claim();
    assert_eq!(
        kind_of(fixture.store.delete_session_finish(delete_finish(5)).await),
        not_found(CatalogEntity::Session),
        "the row is still active"
    );
    fixture
        .store
        .delete_session_begin(delete_begin(5, claim.clone()))
        .await
        .expect("begin");
    fixture
        .store
        .resolve_pending_idempotency(claim.reference, PendingResolution::Discard)
        .await
        .expect("discard");
    fixture
        .store
        .delete_session_finish(delete_finish(5))
        .await
        .expect("a resumed delete finishes without its record");
    assert_eq!(
        kind_of(fixture.store.get_session(session_id(5)).await),
        not_found(CatalogEntity::Session)
    );
}

#[tokio::test]
async fn a_repeated_delete_keeps_the_first_request_and_shares_the_outcome() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 5).await;
    let first_claim = fixture.claim();
    let first = fixture
        .store
        .delete_session_begin(delete_begin(5, first_claim.clone()))
        .await
        .expect("begin");
    let second_claim = fixture.claim();
    let mut repeat = delete_begin(5, second_claim.clone());
    repeat.at = at(35);
    assert_eq!(
        fixture
            .store
            .delete_session_begin(repeat)
            .await
            .expect("repeat"),
        first
    );
    fixture
        .store
        .delete_session_finish(delete_finish(5))
        .await
        .expect("finish");
    for claim in [first_claim, second_claim] {
        let record = fixture
            .store
            .idempotency_lookup(claim.reference)
            .await
            .expect("lookup")
            .expect("record");
        assert!(matches!(record.state, IdempotencyState::Done { .. }));
    }
}

#[tokio::test]
async fn the_guard_drops_older_and_repeated_updates() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 5).await;

    let applied = fixture
        .store
        .apply_index_update(index_update(5, summary(5, 5, SessionStatus::Queued)))
        .await
        .expect("newer");
    let IndexUpdateOutcome::Applied(seq) = applied else {
        panic!("expected the update to apply: {applied:?}");
    };
    let entry = stored(&fixture, 5).await;
    assert_eq!(entry.parts().change_seq, seq);
    assert_eq!(entry.parts().summary.status, SessionStatus::Queued);
    let head = fixture.head().await;

    for version in [3, 5] {
        let outcome = fixture
            .store
            .apply_index_update(index_update(5, summary(5, version, SessionStatus::Idle)))
            .await
            .expect("older");
        assert_eq!(outcome, IndexUpdateOutcome::Dropped(IndexUpdateDrop::Stale));
    }
    assert_eq!(stored(&fixture, 5).await, entry, "the row is unchanged");
    assert_eq!(fixture.head().await, head, "no seq was consumed");

    let next = fixture
        .store
        .apply_index_update(index_update(5, summary(5, 6, SessionStatus::Idle)))
        .await
        .expect("newer again");
    assert!(matches!(next, IndexUpdateOutcome::Applied(_)));
}

#[tokio::test]
async fn hidden_rows_drop_updates_and_missing_rows_are_not_found() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.creating(project, 5).await;
    assert_eq!(
        fixture
            .store
            .apply_index_update(index_update(5, summary(5, 9, SessionStatus::Idle)))
            .await
            .expect("creating"),
        IndexUpdateOutcome::Dropped(IndexUpdateDrop::Lifecycle)
    );
    assert_eq!(
        kind_of(
            fixture
                .store
                .apply_index_update(index_update(9, summary(9, 9, SessionStatus::Idle)))
                .await
        ),
        not_found(CatalogEntity::Session)
    );
}

#[tokio::test]
async fn open_epoch_is_bookkeeping_and_takes_no_seq() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 5).await;
    let head = fixture.head().await;
    let epoch = BootEpoch::try_from(4_i64).expect("epoch");
    fixture
        .store
        .set_session_open_epoch(session_id(5), Some(epoch))
        .await
        .expect("set");
    assert_eq!(stored(&fixture, 5).await.parts().open_epoch, Some(epoch));
    fixture
        .store
        .set_session_open_epoch(session_id(5), None)
        .await
        .expect("clear");
    assert_eq!(stored(&fixture, 5).await.parts().open_epoch, None);
    assert_eq!(fixture.head().await, head);
    assert_eq!(
        kind_of(
            fixture
                .store
                .set_session_open_epoch(session_id(9), None)
                .await
        ),
        not_found(CatalogEntity::Session)
    );
}

#[tokio::test]
async fn availability_round_trips_and_takes_a_seq() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    let before = fixture.session(project, 5).await;
    let reason = AvailabilityReason::try_from("directory is gone").expect("reason");
    for availability in [
        SessionAvailability::Missing(reason.clone()),
        SessionAvailability::Unavailable(reason),
        SessionAvailability::Ok,
    ] {
        let entry = fixture
            .store
            .set_session_availability(session_id(5), availability.clone())
            .await
            .expect("set");
        assert_eq!(entry.parts().availability, availability);
        assert!(entry.parts().change_seq > before.parts().change_seq);
    }
    assert_eq!(
        kind_of(
            fixture
                .store
                .set_session_availability(session_id(9), SessionAvailability::Ok)
                .await
        ),
        not_found(CatalogEntity::Session)
    );
}

#[tokio::test]
async fn list_pages_by_activity_then_id_and_applies_filters() {
    let fixture = Fixture::new().await;
    let first = project(&fixture).await;
    let second = fixture.project(2).await.project_id;
    fixture.session(first, 1).await;
    fixture.session(first, 2).await;
    fixture.session(second, 3).await;
    fixture
        .store
        .archive_session(archive(2, 10), fixture.write())
        .await
        .expect("archive");

    let page = fixture
        .store
        .list_sessions(ALL, None, limit(2))
        .await
        .expect("page");
    let ids: Vec<_> = page.items.iter().map(|e| e.parts().session_id).collect();
    assert_eq!(ids, [session_id(3), session_id(2)], "newest activity first");
    let rest = fixture
        .store
        .list_sessions(ALL, page.next, limit(2))
        .await
        .expect("page");
    let ids: Vec<_> = rest.items.iter().map(|e| e.parts().session_id).collect();
    assert_eq!(ids, [session_id(1)]);
    assert!(rest.next.is_none());

    let filtered = fixture
        .store
        .list_sessions(
            SessionFilter {
                project: Some(first),
                archived: ArchivedFilter::Exclude,
            },
            None,
            limit(8),
        )
        .await
        .expect("page");
    let ids: Vec<_> = filtered
        .items
        .iter()
        .map(|e| e.parts().session_id)
        .collect();
    assert_eq!(ids, [session_id(1)]);
}

#[tokio::test]
async fn sessions_with_equal_activity_page_without_loss_or_repeat() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    for n in [4, 2, 3] {
        let (_, claim) = fixture.creating(project, n).await;
        let mut same_time = summary(n, 1, SessionStatus::Idle);
        same_time.last_activity_at = at(7);
        fixture
            .store
            .create_session_finish(CreateSessionFinish {
                session_id: session_id(n),
                summary: same_time,
                completion: completion(&claim),
            })
            .await
            .expect("finish");
    }
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page = fixture
            .store
            .list_sessions(ALL, after, limit(1))
            .await
            .expect("page");
        seen.extend(page.items.iter().map(|e| e.parts().session_id));
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(seen, [session_id(2), session_id(3), session_id(4)]);
}

#[tokio::test]
async fn scan_pages_every_lifecycle_by_id() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 3).await;
    fixture.creating(project, 1).await;
    fixture.session(project, 2).await;
    fixture
        .store
        .delete_session_begin(delete_begin(2, fixture.claim()))
        .await
        .expect("begin");
    let page = fixture
        .store
        .scan_sessions(None, limit(2))
        .await
        .expect("scan");
    let ids: Vec<_> = page.items.iter().map(|e| e.parts().session_id).collect();
    assert_eq!(ids, [session_id(1), session_id(2)]);
    assert_eq!(page.next, Some(session_id(2)));
    let rest = fixture
        .store
        .scan_sessions(page.next, limit(2))
        .await
        .expect("scan");
    let ids: Vec<_> = rest.items.iter().map(|e| e.parts().session_id).collect();
    assert_eq!(ids, [session_id(3)]);
    assert!(rest.next.is_none());
}

#[tokio::test]
async fn title_search_folds_case_escapes_wildcards_and_skips_hidden_rows() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    for (n, title) in [(1, "Fix The BUG"), (2, "100% done"), (3, "fix_it")] {
        let (_, claim) = fixture.creating(project, n).await;
        let mut titled = summary(n, 1, SessionStatus::Idle);
        titled.title = SessionTitle::try_from(title).expect("title");
        fixture
            .store
            .create_session_finish(CreateSessionFinish {
                session_id: session_id(n),
                summary: titled,
                completion: completion(&claim),
            })
            .await
            .expect("finish");
    }
    fixture.creating(project, 4).await;
    let search = |query: &str| TitleSearch {
        query: TitleSearchQuery::try_from(query).expect("query"),
        filter: ALL,
        limit: limit(8),
    };
    let found = |entries: Vec<SessionIndexEntry>| -> Vec<_> {
        entries.iter().map(|e| e.parts().session_id).collect()
    };
    let cases = [
        ("the bug", vec![session_id(1)]),
        ("0%", vec![session_id(2)]),
        ("_", vec![session_id(3)]),
        ("session", vec![]),
    ];
    for (query, expected) in cases {
        let entries = fixture
            .store
            .search_sessions(search(query))
            .await
            .expect("search");
        assert_eq!(found(entries), expected, "query {query:?}");
    }
}

#[tokio::test]
async fn a_stored_session_failing_validation_is_corrupt_for_every_reader() {
    let fixture = Fixture::new().await;
    let project = project(&fixture).await;
    fixture.session(project, 5).await;
    let raw = fixture.raw().await;
    let mut conn = raw.pool().acquire().await.expect("connection");
    sqlx::query!("PRAGMA ignore_check_constraints = ON")
        .execute(&mut *conn)
        .await
        .expect("pragma");
    sqlx::query!("UPDATE sessions SET pending_approvals = 1")
        .execute(&mut *conn)
        .await
        .expect("tamper");
    sqlx::query!("PRAGMA ignore_check_constraints = OFF")
        .execute(&mut *conn)
        .await
        .expect("pragma");
    drop(conn);
    let corrupt = ErrorKind::Corrupt {
        entity: CatalogEntity::Session,
        detail: "pending_approvals",
    };
    assert_eq!(
        kind_of(fixture.store.get_session(session_id(5)).await),
        corrupt
    );
    assert_eq!(
        kind_of(fixture.store.list_sessions(ALL, None, limit(8)).await),
        corrupt
    );
    assert_eq!(
        kind_of(fixture.store.scan_sessions(None, limit(8)).await),
        corrupt
    );
}
