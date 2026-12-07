//! Feed floor semantics, tombstone retention and view filtering.
use hn_code_catalog::{
    Actor, Archival, ArchivedFilter, BranchName, CatalogChange, ChangeSeq, FeedChange, FeedCursor,
    FeedPosition, FeedResume, Project, ProjectName, ProjectSlug, RepoPath, Revision,
    SessionAvailability, SessionFilter, SessionIndexEntry, SessionIndexParts, SessionLifecycle,
    SessionMode, SessionSummary, SessionTitle, TOMBSTONE_KEEP_AGE, TOMBSTONE_KEEP_NEWEST,
    TitleSource, TombstoneFloor, TombstoneRetention,
    re_exports::{ProjectId, SessionId, Timestamp},
};

fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).expect("timestamp")
}

fn seq(value: i64) -> ChangeSeq {
    ChangeSeq::try_from(value).expect("seq")
}

fn cursor(value: i64) -> FeedCursor {
    FeedCursor::try_from(value).expect("cursor")
}

fn floor(value: i64) -> TombstoneFloor {
    TombstoneFloor::try_from(value).expect("floor")
}

fn project_id(byte: u8) -> ProjectId {
    ProjectId::from_bytes([byte; 16])
}

fn session_id() -> SessionId {
    SessionId::from_bytes([1; 16])
}

fn project(id: ProjectId) -> FeedChange {
    FeedChange {
        seq: seq(3),
        change: CatalogChange::ProjectUpsert(Project {
            project_id: id,
            name: ProjectName::try_from("p").expect("name"),
            slug: ProjectSlug::try_from("p").expect("slug"),
            repo_path: RepoPath::try_from("/repo").expect("path"),
            default_branch: BranchName::try_from("main").expect("branch"),
            created_by: Actor::Master,
            created_at: at(1),
            updated_at: at(1),
            revision: Revision::MIN,
            archived: None,
            change_seq: seq(3),
        }),
    }
}

fn session(project: ProjectId, lifecycle: SessionLifecycle) -> FeedChange {
    let entry = SessionIndexEntry::from_parts(SessionIndexParts {
        session_id: session_id(),
        project_id: project,
        lifecycle,
        availability: SessionAvailability::Ok,
        summary: SessionSummary::initial(
            SessionTitle::try_from("").expect("title"),
            TitleSource::None,
            SessionMode::Ask,
            None,
            at(1),
        ),
        attention: None,
        last_resolved: None,
        open_epoch: None,
        created_by: Actor::Master,
        created_at: at(1),
        change_seq: seq(4),
    })
    .expect("entry");
    entry.feed_change().expect("visible")
}

fn archived() -> SessionLifecycle {
    SessionLifecycle::Archived(Archival {
        at: at(2),
        by: Actor::Master,
    })
}

#[test]
fn tombstone_below_floor_needs_a_snapshot() {
    let position = FeedPosition::new(floor(100), cursor(200));
    assert_eq!(position.resume(cursor(99)), FeedResume::SnapshotRequired);
    assert_eq!(
        position.resume(FeedCursor::MIN),
        FeedResume::SnapshotRequired
    );
}

#[test]
fn cursor_at_or_above_floor_continues_with_changes() {
    let position = FeedPosition::new(floor(100), cursor(200));
    assert_eq!(position.resume(cursor(100)), FeedResume::Changes);
    assert_eq!(position.resume(cursor(101)), FeedResume::Changes);
    assert_eq!(position.resume(cursor(200)), FeedResume::Changes);
}

#[test]
fn cursor_from_the_start_continues_while_nothing_was_pruned() {
    let position = FeedPosition::new(TombstoneFloor::MIN, cursor(50));
    assert_eq!(position.resume(FeedCursor::MIN), FeedResume::Changes);
}

#[test]
fn cursor_beyond_head_cannot_come_from_this_history() {
    let position = FeedPosition::new(floor(100), cursor(200));
    assert_eq!(position.resume(cursor(201)), FeedResume::SnapshotRequired);
}

#[test]
fn floor_only_moves_forward() {
    assert_eq!(floor(10).advanced_to(seq(20)), floor(20));
    assert_eq!(floor(30).advanced_to(seq(20)), floor(30));
}

#[test]
fn tombstone_is_pruned_only_when_outside_the_newest_and_old() {
    let age = i64::try_from(TOMBSTONE_KEEP_AGE.as_millis()).expect("millis");
    let now = at(age + 1_000);
    let retention = TombstoneRetention::at(now);
    let old = at(999);
    let young = at(1_000);
    assert_eq!(retention.keep_after(), young);

    assert!(retention.is_prunable(TOMBSTONE_KEEP_NEWEST, old));
    assert!(
        !retention.is_prunable(TOMBSTONE_KEEP_NEWEST - 1, old),
        "newest are kept"
    );
    assert!(
        !retention.is_prunable(TOMBSTONE_KEEP_NEWEST, young),
        "young are kept"
    );
}

#[test]
fn retention_near_the_epoch_prunes_nothing_by_age() {
    let retention = TombstoneRetention::at(at(5));
    assert_eq!(retention.keep_after(), Timestamp::UNIX_EPOCH);
    assert!(!retention.is_prunable(TOMBSTONE_KEEP_NEWEST, Timestamp::UNIX_EPOCH));
}

#[test]
fn view_excluding_archived_reads_an_archived_session_as_removed() {
    let view = SessionFilter {
        project: None,
        archived: ArchivedFilter::Exclude,
    };
    let change = view
        .apply(session(project_id(1), archived()))
        .expect("visible as a removal");
    assert_eq!(change.change, CatalogChange::SessionRemoved(session_id()));
    assert_eq!(change.seq, seq(4));
}

#[test]
fn view_including_archived_keeps_the_upsert() {
    let view = SessionFilter {
        project: None,
        archived: ArchivedFilter::Include,
    };
    let change = view
        .apply(session(project_id(1), archived()))
        .expect("visible");
    assert!(matches!(change.change, CatalogChange::SessionUpsert(_)));
}

#[test]
fn project_view_drops_other_projects_and_keeps_removals() {
    let view = SessionFilter {
        project: Some(project_id(1)),
        archived: ArchivedFilter::Include,
    };
    assert_eq!(
        view.apply(session(project_id(2), SessionLifecycle::Active)),
        None
    );
    assert_eq!(view.apply(project(project_id(2))), None);
    assert!(
        view.apply(session(project_id(1), SessionLifecycle::Active))
            .is_some()
    );
    assert!(view.apply(project(project_id(1))).is_some());

    let removal = FeedChange {
        seq: seq(9),
        change: CatalogChange::SessionRemoved(session_id()),
    };
    assert_eq!(view.apply(removal.clone()), Some(removal));
}
