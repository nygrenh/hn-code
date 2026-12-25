//! Lifecycle, archive and delete preconditions, and the `summary_version` guard.
use hn_code_catalog::{
    Actor, ApprovalOutcome, Archival, AttentionChange, AttentionDetail, AttentionRecord,
    AttentionState, AvailabilityReason, CatalogChange, CatalogEntity, ChangeSeq, DeleteRequest,
    ErrorKind, IndexUpdate, IndexUpdateDrop, IndexUpdateOutcome, Precondition, QueuedCount,
    Resolutions, ResolvedApproval, SessionActivity, SessionAvailability, SessionErrorReason,
    SessionIndexEntry, SessionIndexParts, SessionLifecycle, SessionMode, SessionStatus,
    SessionSummary, SessionTitle, SummaryVersion, TitleSource,
    re_exports::{ApprovalId, ProjectId, SessionId, SummaryChoiceId, Timestamp, TurnId},
};

fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).expect("timestamp")
}

fn seq(value: i64) -> ChangeSeq {
    ChangeSeq::try_from(value).expect("seq")
}

fn version(value: i64) -> SummaryVersion {
    SummaryVersion::try_from(value).expect("version")
}

fn session() -> SessionId {
    SessionId::from_bytes([1; 16])
}

fn approval() -> ApprovalId {
    ApprovalId::from_bytes([2; 16])
}

fn turn() -> TurnId {
    TurnId::from_bytes([3; 16])
}

fn resolved() -> ResolvedApproval {
    ResolvedApproval {
        approval_id: approval(),
        outcome: ApprovalOutcome::Approved,
        by: Actor::Master,
    }
}

fn summary(summary_version: i64, title: &str) -> SessionSummary {
    SessionSummary {
        title: SessionTitle::try_from(title).expect("title"),
        summary_version: version(summary_version),
        ..SessionSummary::initial(
            SessionTitle::try_from("").expect("title"),
            TitleSource::User,
            SessionMode::Agent,
            None,
            at(1),
        )
    }
}

fn parts(lifecycle: SessionLifecycle) -> SessionIndexParts {
    SessionIndexParts {
        session_id: session(),
        project_id: ProjectId::from_bytes([9; 16]),
        lifecycle,
        availability: SessionAvailability::Ok,
        summary: summary(5, "current"),
        attention: None,
        last_resolved: None,
        last_resolved_plan: None,
        last_resolved_choice: None,
        open_epoch: None,
        created_by: Actor::Master,
        created_at: at(1),
        change_seq: seq(10),
    }
}

fn entry(lifecycle: SessionLifecycle) -> SessionIndexEntry {
    SessionIndexEntry::from_parts(parts(lifecycle)).expect("entry")
}

fn update(summary_version: i64, title: &str) -> IndexUpdate {
    IndexUpdate::new(
        session(),
        summary(summary_version, title),
        AttentionChange::Keep,
        Resolutions::default(),
    )
    .expect("update")
}

fn archival() -> Archival {
    Archival {
        at: at(5),
        by: Actor::Master,
    }
}

fn delete_request() -> DeleteRequest {
    DeleteRequest {
        at: at(5),
        by: Actor::Master,
    }
}

fn not_found() -> ErrorKind {
    ErrorKind::NotFound {
        entity: CatalogEntity::Session,
    }
}

#[test]
fn newer_summary_version_is_applied_and_takes_the_feed_position() {
    let mut entry = entry(SessionLifecycle::Active);
    let outcome = entry
        .apply_update(update(6, "newer"), seq(11))
        .expect("apply");
    assert_eq!(outcome, IndexUpdateOutcome::Applied(seq(11)));
    assert_eq!(entry.parts().summary.title.as_str(), "newer");
    assert_eq!(entry.parts().change_seq, seq(11));
}

#[test]
fn summary_version_guard_drops_older_and_repeated_updates() {
    for older in [1, 4, 5] {
        let mut entry = entry(SessionLifecycle::Active);
        let before = entry.clone();
        let outcome = entry
            .apply_update(update(older, "stale"), seq(11))
            .expect("apply");
        assert_eq!(outcome, IndexUpdateOutcome::Dropped(IndexUpdateDrop::Stale));
        assert_eq!(
            entry, before,
            "version {older} must leave the row untouched"
        );
    }
}

#[test]
fn out_of_order_updates_converge_on_the_newest() {
    let mut entry = entry(SessionLifecycle::Active);
    entry
        .apply_update(update(8, "eight"), seq(11))
        .expect("apply");
    let late = entry
        .apply_update(update(7, "seven"), seq(12))
        .expect("apply");
    assert_eq!(late, IndexUpdateOutcome::Dropped(IndexUpdateDrop::Stale));
    assert_eq!(entry.parts().summary.title.as_str(), "eight");
    assert_eq!(entry.parts().change_seq, seq(11));
}

#[test]
fn hidden_lifecycles_take_no_summary() {
    for lifecycle in [
        SessionLifecycle::Creating,
        SessionLifecycle::Deleting(delete_request()),
    ] {
        let mut entry = entry(lifecycle);
        let outcome = entry.apply_update(update(6, "x"), seq(11)).expect("apply");
        assert_eq!(
            outcome,
            IndexUpdateOutcome::Dropped(IndexUpdateDrop::Lifecycle)
        );
    }
}

#[test]
fn archived_session_accepts_the_final_summary_of_its_closing_actor() {
    let mut entry = entry(SessionLifecycle::Archived(archival()));
    let outcome = entry
        .apply_update(update(6, "closed"), seq(11))
        .expect("apply");
    assert_eq!(outcome, IndexUpdateOutcome::Applied(seq(11)));
}

#[test]
fn update_for_another_session_is_refused() {
    let foreign = IndexUpdate::new(
        SessionId::from_bytes([7; 16]),
        summary(6, "x"),
        AttentionChange::Keep,
        Resolutions::default(),
    )
    .expect("update");
    let mut entry = entry(SessionLifecycle::Active);
    assert_eq!(
        entry
            .apply_update(foreign, seq(11))
            .expect_err("foreign")
            .kind(),
        ErrorKind::Invalid {
            field: "session_id"
        }
    );
}

#[test]
fn attention_transition_records_the_assigned_seq() {
    let mut entry = entry(SessionLifecycle::Active);
    let change = AttentionChange::Set {
        state: AttentionState::TurnFinished { turn_id: turn() },
        at: at(7),
        detail: None,
    };
    let update = IndexUpdate::new(session(), summary(6, "x"), change, Resolutions::default())
        .expect("update");
    entry.apply_update(update, seq(11)).expect("apply");
    let attention = entry.attention_entry().expect("attention");
    assert_eq!(attention.record.seq, seq(11));
    assert_eq!(attention.session_id, session());
}

#[test]
fn attention_keep_leaves_the_previous_transition() {
    let mut entry = entry(SessionLifecycle::Active);
    assert!(entry.attention_entry().is_none());
    entry.apply_update(update(6, "x"), seq(11)).expect("apply");
    assert!(entry.attention_entry().is_none());
}

#[test]
fn approval_resolution_is_announced_on_the_transition_out_of_awaiting() {
    let mut entry = entry(SessionLifecycle::Active);
    let change = AttentionChange::Set {
        state: AttentionState::None,
        at: at(7),
        detail: None,
    };
    let update = IndexUpdate::new(
        session(),
        summary(6, "x"),
        change,
        Resolutions {
            approval: Some(resolved()),
            ..Resolutions::default()
        },
    )
    .expect("update");
    entry.apply_update(update, seq(11)).expect("apply");
    let attention = entry.attention_entry().expect("resolution entry");
    assert_eq!(attention.record.state, AttentionState::None);
    assert_eq!(attention.resolved, Some(resolved()));
}

#[test]
fn cleared_attention_without_a_resolution_is_refused() {
    let change = AttentionChange::Set {
        state: AttentionState::None,
        at: at(7),
        detail: None,
    };
    let error = IndexUpdate::new(session(), summary(6, "x"), change, Resolutions::default())
        .expect_err("refused");
    assert_eq!(error.kind(), ErrorKind::Invalid { field: "attention" });
}

#[test]
fn awaiting_attention_must_agree_with_the_status() {
    let change = AttentionChange::Set {
        state: AttentionState::AwaitingApproval {
            approval_id: approval(),
            turn_id: None,
        },
        at: at(7),
        detail: None,
    };
    let idle = summary(6, "x");
    IndexUpdate::new(
        session(),
        idle.clone(),
        change.clone(),
        Resolutions::default(),
    )
    .expect_err("status is idle");

    let awaiting = SessionSummary {
        status: SessionStatus::AwaitingApproval(approval(), std::num::NonZeroU32::MIN),
        ..idle
    };
    IndexUpdate::new(session(), awaiting, change, Resolutions::default()).expect("consistent");
}

#[test]
fn stored_attention_is_validated_against_the_row() {
    let newer = SessionIndexParts {
        attention: Some(AttentionRecord {
            state: AttentionState::TurnFinished { turn_id: turn() },
            at: at(1),
            seq: seq(11),
            detail: None,
        }),
        ..parts(SessionLifecycle::Active)
    };
    assert!(matches!(
        SessionIndexEntry::from_parts(newer)
            .expect_err("corrupt")
            .kind(),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Session,
            ..
        }
    ));

    let unexplained = SessionIndexParts {
        attention: Some(AttentionRecord {
            state: AttentionState::None,
            at: at(1),
            seq: seq(9),
            detail: None,
        }),
        ..parts(SessionLifecycle::Active)
    };
    SessionIndexEntry::from_parts(unexplained).expect_err("cleared attention needs a resolution");
}

fn activity(
    queued_items: u16,
    running_or_stopping: bool,
    pending_approval: bool,
) -> SessionActivity {
    SessionActivity {
        queued_items,
        running_or_stopping,
        pending_approval,
    }
}

#[test]
fn archive_and_delete_precondition_table() {
    // (queued, running/stopping, pending approval, archive ok, delete ok)
    let cases = [
        (0, false, false, true, true),
        (1, false, false, false, true),
        (0, true, false, false, false),
        (0, false, true, false, false),
        (3, true, false, false, false),
        (3, false, true, false, false),
    ];
    for (queued, running, pending, archive_ok, delete_ok) in cases {
        let work = activity(queued, running, pending);
        assert_eq!(
            work.ensure_archivable().is_ok(),
            archive_ok,
            "archive {work:?}"
        );
        assert_eq!(
            work.ensure_deletable().is_ok(),
            delete_ok,
            "delete {work:?}"
        );
    }
}

#[test]
fn busy_refusal_reports_precondition_with_the_activity() {
    let work = activity(1, false, false);
    assert_eq!(
        work.ensure_archivable().expect_err("busy").kind(),
        ErrorKind::PreconditionFailed {
            reason: Precondition::SessionBusy(work)
        }
    );
}

#[test]
fn delete_is_not_blocked_by_index_error_or_queued_status() {
    let queued = QueuedCount::try_from(2_u16).expect("count");
    for status in [
        SessionStatus::Idle,
        SessionStatus::Queued,
        SessionStatus::Error(SessionErrorReason::Failed),
        SessionStatus::Error(SessionErrorReason::Interrupted),
    ] {
        SessionActivity::from_index(status, queued)
            .ensure_deletable()
            .expect("does not block delete");
    }
}

#[test]
fn delete_is_blocked_by_index_running_and_awaiting_approval() {
    for status in [
        SessionStatus::Running,
        SessionStatus::AwaitingApproval(approval(), std::num::NonZeroU32::MIN),
    ] {
        SessionActivity::from_index(status, QueuedCount::ZERO)
            .ensure_deletable()
            .expect_err("blocks delete");
    }
}

#[test]
fn pending_approvals_counter_follows_status() {
    assert_eq!(
        SessionStatus::AwaitingApproval(
            approval(),
            std::num::NonZeroU32::new(70000).expect("count")
        )
        .pending_approvals(),
        70000
    );
    assert_eq!(SessionStatus::Running.pending_approvals(), 0);
}

#[test]
fn work_on_an_archived_session_is_refused() {
    assert_eq!(
        entry(SessionLifecycle::Archived(archival()))
            .ensure_accepts_work()
            .expect_err("archived")
            .kind(),
        ErrorKind::PreconditionFailed {
            reason: Precondition::SessionArchived
        }
    );
}

#[test]
fn work_on_a_hidden_session_reads_as_not_found() {
    for lifecycle in [
        SessionLifecycle::Creating,
        SessionLifecycle::Deleting(delete_request()),
    ] {
        assert_eq!(
            entry(lifecycle)
                .ensure_accepts_work()
                .expect_err("hidden")
                .kind(),
            not_found()
        );
    }
}

#[test]
fn work_on_an_unavailable_or_missing_session_is_refused() {
    let reason = AvailabilityReason::try_from("corrupt").expect("reason");
    for availability in [
        SessionAvailability::Unavailable(reason.clone()),
        SessionAvailability::Missing(reason.clone()),
    ] {
        let entry = SessionIndexEntry::from_parts(SessionIndexParts {
            availability,
            ..parts(SessionLifecycle::Active)
        })
        .expect("entry");
        assert_eq!(
            entry.ensure_accepts_work().expect_err("unavailable").kind(),
            ErrorKind::SessionUnavailable
        );
    }
    entry(SessionLifecycle::Active)
        .ensure_accepts_work()
        .expect("active and available");
}

#[test]
fn lifecycle_transitions_follow_the_table() {
    let first = archival();
    let later = Archival {
        at: at(99),
        by: Actor::Master,
    };
    let archived = SessionLifecycle::Active.archive(first).expect("archive");
    assert_eq!(archived, SessionLifecycle::Archived(first));
    assert_eq!(
        archived.archive(later).expect("repeat"),
        archived,
        "first attribution stays"
    );
    assert_eq!(
        archived.unarchive().expect("unarchive"),
        SessionLifecycle::Active
    );
    assert_eq!(
        SessionLifecycle::Active.unarchive().expect("repeat"),
        SessionLifecycle::Active
    );

    let deleting = SessionLifecycle::Deleting(delete_request());
    assert_eq!(archived.delete(delete_request()).expect("delete"), deleting);
    assert_eq!(deleting.delete(delete_request()).expect("resume"), deleting);

    assert_eq!(
        deleting.archive(first).expect_err("hidden").kind(),
        not_found()
    );
    assert_eq!(
        deleting.unarchive().expect_err("hidden").kind(),
        not_found()
    );
    let creating = SessionLifecycle::Creating;
    assert_eq!(
        creating.archive(first).expect_err("hidden").kind(),
        not_found()
    );
    assert_eq!(
        creating.unarchive().expect_err("hidden").kind(),
        not_found()
    );
    assert_eq!(
        creating
            .delete(delete_request())
            .expect_err("hidden")
            .kind(),
        not_found()
    );
}

#[test]
fn feed_hides_creating_and_removes_deleting_rows() {
    assert_eq!(entry(SessionLifecycle::Creating).feed_change(), None);

    let deleting = entry(SessionLifecycle::Deleting(delete_request()))
        .feed_change()
        .expect("change");
    assert_eq!(deleting.change, CatalogChange::SessionRemoved(session()));

    for lifecycle in [
        SessionLifecycle::Active,
        SessionLifecycle::Archived(archival()),
    ] {
        let visible = entry(lifecycle).feed_change().expect("change");
        assert_eq!(visible.seq, seq(10));
        assert!(matches!(visible.change, CatalogChange::SessionUpsert(_)));
    }
}

#[test]
fn attention_detail_debug_prints_only_its_length() {
    let secret_bytes = b"tool args with sk-secret".to_vec();
    let detail = AttentionDetail::try_from(secret_bytes.clone()).expect("detail");
    let record = AttentionRecord {
        state: AttentionState::TurnFailed { turn_id: turn() },
        at: at(1),
        seq: seq(1),
        detail: Some(detail),
    };
    let output = format!("{record:?}");
    assert!(
        output.contains(&format!("{} bytes", secret_bytes.len())),
        "{output}"
    );
    assert!(!output.contains("115, 107"), "{output}");
}

#[test]
fn a_choice_waits_with_the_status_and_its_end_clears_the_attention() {
    let choice_id = SummaryChoiceId::from_bytes([8; 16]);
    let set = |state| AttentionChange::Set {
        state,
        at: at(7),
        detail: None,
    };
    let asked = set(AttentionState::AwaitingChoice { choice_id });
    let nothing = Resolutions::default();
    IndexUpdate::new(session(), summary(6, "x"), asked.clone(), nothing).expect_err("idle");
    let waiting = SessionSummary {
        status: SessionStatus::AwaitingChoice(choice_id),
        ..summary(6, "x")
    };
    assert_eq!(waiting.status.pending_approvals(), 0);
    let update = IndexUpdate::new(session(), waiting, asked, nothing).expect("consistent");
    let mut entry = entry(SessionLifecycle::Active);
    entry.apply_update(update, seq(11)).expect("apply");
    assert_eq!(entry.parts().last_resolved_choice, None);

    let ended = Resolutions {
        choice: Some(choice_id),
        ..nothing
    };
    let cleared = set(AttentionState::None);
    let update = IndexUpdate::new(session(), summary(7, "x"), cleared, ended).expect("announced");
    entry.apply_update(update, seq(12)).expect("apply");
    assert_eq!(entry.parts().last_resolved_choice, Some(choice_id));
    SessionIndexEntry::from_parts(entry.into_parts()).expect("a valid row");
}
