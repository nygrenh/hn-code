//! Project rename, archive and unarchive intents: wire bodies, replies, typed failures and
//! the pending overlay on the session list.

use hn_code_client_state::view::{
    Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Mutation,
    NotFoundEntity as NotFoundView, PreconditionView, Q, RpcFailureDetail, SessionListView,
};
use protocol::{
    Archived, ClientBody, ErrorDetail, FeedCursor, NotFoundEntity, Page, PreconditionCurrent,
    ProjectInfo, ProjectUpdated, Replayed, ServerBody, SessionListSnapshotPage, UnixMillis,
    WireActor,
};

use crate::common::{FEED_SUB, Harness, PROJECT, master, statuses};
use crate::fixtures::{precondition, request, rpc_error};

fn project(name: &str, revision: u32, archived: Archived) -> ProjectInfo {
    ProjectInfo {
        project_id: PROJECT,
        name: name.to_owned(),
        repo_path: String::from("/repo"),
        default_branch: String::from("main"),
        archived,
        created_by: WireActor::Master,
        created_at_ms: UnixMillis(1),
        revision,
        ext: Vec::new(),
    }
}

/// A ready harness whose feed holds `PROJECT` named "hn-code" at revision 4.
fn with_project() -> Harness {
    let mut harness = Harness::ready();
    harness.push(
        FEED_SUB,
        ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
            page: Page::Last,
            projects: vec![project("hn-code", 4, Archived::No)],
            sessions: Vec::new(),
            cursor: FeedCursor { seq: 1 },
        }),
    );
    harness
}

fn list(harness: &Harness) -> SessionListView {
    harness.state.session_list(master()).unwrap()
}

fn rename(name: &str, revision: u32) -> Mutation {
    Mutation::UpdateProject {
        project: Q::new(master(), PROJECT),
        expected_revision: revision,
        name: Some(name.to_owned()),
        default_branch: None,
    }
}

fn archive() -> Mutation {
    Mutation::ArchiveProject {
        project: Q::new(master(), PROJECT),
    }
}

fn unarchive(revision: u32) -> Mutation {
    Mutation::UnarchiveProject {
        project: Q::new(master(), PROJECT),
        expected_revision: revision,
    }
}

/// `with_project`, but the feed holds `PROJECT` archived at revision 5.
fn with_archived_project() -> Harness {
    let mut harness = Harness::ready();
    harness.push(
        FEED_SUB,
        ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
            page: Page::Last,
            projects: vec![project("hn-code", 5, Archived::Yes)],
            sessions: Vec::new(),
            cursor: FeedCursor { seq: 1 },
        }),
    );
    harness
}

fn rejected(effects: &[hn_code_client_state::Effect], id: IntentId) -> IntentFailure {
    let found = statuses(effects, id);
    let [IntentStatus::Failed(failure)] = found.as_slice() else {
        panic!("a failure, got {found:?}");
    };
    failure.clone()
}

#[test]
fn rename_sends_update_project_with_the_seen_revision() {
    let mut harness = with_project();
    let (_, effects) = harness.intent(Intent::Mutate(rename("core", 4)));
    let (_, body) = request(&effects, |body| {
        matches!(body, ClientBody::UpdateProject(_))
    });
    let ClientBody::UpdateProject(update) = body else {
        panic!("update project");
    };
    assert_eq!(update.project_id, PROJECT);
    assert_eq!(update.expected_revision, 4);
    assert_eq!(update.name.as_deref(), Some("core"));
    assert_eq!(update.default_branch, None);
}

#[test]
fn pending_rename_shows_at_once_and_the_reply_row_replaces_it() {
    let mut harness = with_project();
    let (id, effects) = harness.intent(Intent::Mutate(rename("core", 4)));
    assert_eq!(list(&harness).projects[0].name, "core", "pending overlay");
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::UpdateProject(_))
    });
    let effects = harness.reply(
        corr,
        ServerBody::ProjectUpdated(ProjectUpdated {
            project: project("core", 5, Archived::No),
            replayed: Replayed::No,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::Project(view, _))] if view.revision == 5
    ));
    assert!(harness.state.outbox(master()).is_empty());
    let project = &list(&harness).projects[0];
    assert_eq!((project.name.as_str(), project.revision), ("core", 5));
}

#[test]
fn renaming_an_unknown_project_fails_with_not_found_project() {
    let mut harness = with_project();
    let (id, effects) = harness.intent(Intent::Mutate(rename("core", 4)));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::UpdateProject(_))
    });
    let effects = harness.reply(
        corr,
        rpc_error(&ErrorDetail::NotFound {
            entity: NotFoundEntity::PROJECT,
        }),
    );
    let IntentFailure::Rejected(failure) = rejected(&effects, id) else {
        panic!("a rejection");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::NotFound(NotFoundView::Project)
    );
    assert!(harness.state.outbox(master()).is_empty());
    assert_eq!(
        list(&harness).projects[0].name,
        "hn-code",
        "overlay dropped"
    );
}

#[test]
fn stale_rename_revision_fails_as_a_conflict_and_is_not_rebased() {
    let mut harness = with_project();
    let (id, effects) = harness.intent(Intent::Mutate(rename("core", 3)));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::UpdateProject(_))
    });
    let effects = harness.reply(corr, precondition(&PreconditionCurrent::Revision(4)));
    let IntentFailure::Conflict(failure) = rejected(&effects, id) else {
        panic!("a conflict");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::Precondition(PreconditionView::Revision(4))
    );
    assert!(harness.state.outbox(master()).is_empty());
    assert_eq!(list(&harness).projects[0].name, "hn-code");
}

#[test]
fn taken_project_name_fails_as_a_conflict() {
    let mut harness = with_project();
    let (id, effects) = harness.intent(Intent::Mutate(rename("taken", 4)));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::UpdateProject(_))
    });
    let effects = harness.reply(corr, precondition(&PreconditionCurrent::NameTaken));
    let IntentFailure::Conflict(failure) = rejected(&effects, id) else {
        panic!("a conflict");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::Precondition(PreconditionView::NameTaken)
    );
}

#[test]
fn empty_or_oversized_name_is_refused_before_sending() {
    for name in [String::new(), "x".repeat(protocol::MAX_PROJECT_NAME + 1)] {
        let mut harness = with_project();
        let (id, effects) = harness.intent(Intent::Mutate(rename(&name, 4)));
        assert!(
            crate::fixtures::requests(&effects)
                .iter()
                .all(|(_, body)| !matches!(body, ClientBody::UpdateProject(_)))
        );
        assert!(matches!(
            rejected(&effects, id),
            IntentFailure::InvalidRequest { .. }
        ));
    }
}

#[test]
fn archive_marks_the_project_pending_then_takes_the_reply_row() {
    let mut harness = with_project();
    let (id, effects) = harness.intent(Intent::Mutate(archive()));
    let (corr, body) = request(&effects, |body| {
        matches!(body, ClientBody::ArchiveProject(_))
    });
    let ClientBody::ArchiveProject(sent) = body else {
        panic!("archive project");
    };
    assert_eq!(sent.project_id, PROJECT);
    assert!(list(&harness).projects[0].archived, "pending overlay");
    let effects = harness.reply(
        corr,
        ServerBody::ProjectUpdated(ProjectUpdated {
            project: project("hn-code", 5, Archived::Yes),
            replayed: Replayed::No,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::Project(view, _))] if view.archived
    ));
    assert!(list(&harness).projects[0].archived);
}

#[test]
fn archiving_a_project_with_active_sessions_fails_and_clears_the_overlay() {
    let mut harness = with_project();
    let (id, effects) = harness.intent(Intent::Mutate(archive()));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::ArchiveProject(_))
    });
    let effects = harness.reply(corr, precondition(&PreconditionCurrent::ActiveSessions(2)));
    let IntentFailure::Conflict(failure) = rejected(&effects, id) else {
        panic!("a conflict");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::Precondition(PreconditionView::ActiveSessions(2))
    );
    assert!(!list(&harness).projects[0].archived);
}

#[test]
fn archiving_an_unknown_project_fails_with_not_found_project() {
    let mut harness = with_project();
    let (id, effects) = harness.intent(Intent::Mutate(archive()));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::ArchiveProject(_))
    });
    let effects = harness.reply(
        corr,
        rpc_error(&ErrorDetail::NotFound {
            entity: NotFoundEntity::PROJECT,
        }),
    );
    let IntentFailure::Rejected(failure) = rejected(&effects, id) else {
        panic!("a rejection");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::NotFound(NotFoundView::Project)
    );
}

#[test]
fn unarchive_sends_the_revision_shows_pending_then_takes_the_reply_row() {
    let mut harness = with_archived_project();
    let (id, effects) = harness.intent(Intent::Mutate(unarchive(5)));
    let (corr, body) = request(&effects, |body| {
        matches!(body, ClientBody::UnarchiveProject(_))
    });
    let ClientBody::UnarchiveProject(sent) = body else {
        panic!("unarchive project");
    };
    assert_eq!((sent.project_id, sent.expected_revision), (PROJECT, 5));
    assert!(!list(&harness).projects[0].archived, "pending overlay");
    let effects = harness.reply(
        corr,
        ServerBody::ProjectUpdated(ProjectUpdated {
            project: project("hn-code", 6, Archived::No),
            replayed: Replayed::No,
        }),
    );
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::Project(view, _))] if !view.archived && view.revision == 6
    ));
    assert!(harness.state.outbox(master()).is_empty());
    let project = &list(&harness).projects[0];
    assert_eq!((project.archived, project.revision), (false, 6));
}

#[test]
fn stale_or_not_archived_unarchive_fails_as_a_conflict_and_is_not_rebased() {
    let mut harness = with_archived_project();
    let (id, effects) = harness.intent(Intent::Mutate(unarchive(4)));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::UnarchiveProject(_))
    });
    let effects = harness.reply(corr, precondition(&PreconditionCurrent::Revision(5)));
    let IntentFailure::Conflict(failure) = rejected(&effects, id) else {
        panic!("a conflict");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::Precondition(PreconditionView::Revision(5))
    );
    assert!(harness.state.outbox(master()).is_empty());
    assert!(list(&harness).projects[0].archived, "overlay dropped");
}

#[test]
fn unarchiving_an_unknown_project_fails_with_not_found_project() {
    let mut harness = with_archived_project();
    let (id, effects) = harness.intent(Intent::Mutate(unarchive(5)));
    let (corr, _) = request(&effects, |body| {
        matches!(body, ClientBody::UnarchiveProject(_))
    });
    let effects = harness.reply(
        corr,
        rpc_error(&ErrorDetail::NotFound {
            entity: NotFoundEntity::PROJECT,
        }),
    );
    let IntentFailure::Rejected(failure) = rejected(&effects, id) else {
        panic!("a rejection");
    };
    assert_eq!(
        failure.detail,
        RpcFailureDetail::NotFound(NotFoundView::Project)
    );
    assert!(list(&harness).projects[0].archived);
}

#[test]
fn unarchive_at_revision_zero_is_refused_before_sending() {
    let mut harness = with_archived_project();
    let (id, effects) = harness.intent(Intent::Mutate(unarchive(0)));
    assert!(
        crate::fixtures::requests(&effects)
            .iter()
            .all(|(_, body)| !matches!(body, ClientBody::UnarchiveProject(_)))
    );
    assert!(matches!(
        rejected(&effects, id),
        IntentFailure::InvalidRequest { field } if field == "expected_revision"
    ));
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn project_changes_are_scoped_to_their_master_and_no_session() {
    for mutation in [rename("core", 4), archive(), unarchive(5)] {
        assert_eq!(mutation.master(), master());
        assert_eq!(mutation.session(), None);
        assert_eq!(mutation.item_kind(), None);
        assert_eq!(mutation.expected_revision(), None, "never rebased");
    }
}
