//! Archive, unarchive, title search, the session-list feed transitions and the title
//! profile.
use crate::prelude::*;

use catalog::{
    ArchivedFilter, CatalogChange, FeedCursor, FeedRead, PageLimit, Precondition, SessionFilter,
    SessionLifecycle, TitleSearchQuery,
};
use id_base::SessionId;
use session_runtime::ModelResolver;
use tokio::time::timeout;
use work_queue::{ItemState, Title};

use super::fixtures::{
    Env, WAIT, add_profile, create, create_command, device, enqueue, hanging_round, key, register,
    shutdown, text_round, turn_request, wait_for,
};
use crate::MasterRuntime;

const ALL: SessionFilter = SessionFilter {
    project: None,
    archived: ArchivedFilter::Include,
};

fn limit(value: u16) -> PageLimit {
    PageLimit::try_from(value).expect("limit")
}

fn is_session_busy(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Session {
            kind: session_runtime::ErrorKind::SessionBusy { .. }
        }
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_with_queued_or_running_work_fails_session_busy() {
    let env = Env::new(vec![hanging_round()]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    let running = enqueue(&runtime, session_id, "hang").await;
    enqueue(&runtime, session_id, "queued behind").await;
    wait_for("a running turn", || async {
        let state = env.item(session_id, running).await.state().clone();
        (state == ItemState::Running).then_some(())
    })
    .await;
    let error = runtime
        .archive_session(session_id, device(), key())
        .await
        .expect_err("busy");
    assert!(is_session_busy(&error), "{error}");
    let entry = runtime.get_session(session_id).await.expect("row");
    assert_eq!(entry.parts().lifecycle, SessionLifecycle::Active);
    // The gate stayed open: work is still accepted.
    enqueue(&runtime, session_id, "more").await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn archived_session_refuses_work_and_unarchive_restores_it() {
    let env = Env::new(vec![text_round("ok")]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    runtime
        .session_status(session_id)
        .await
        .expect("open actor");
    let key = key();
    let archived = timeout(WAIT, runtime.archive_session(session_id, device(), key))
        .await
        .expect("archive in time")
        .expect("archive");
    assert!(matches!(
        archived.value.parts().lifecycle,
        SessionLifecycle::Archived(_)
    ));
    assert_eq!(runtime.open_actors().await.expect("count"), 0, "evicted");
    let replay = runtime
        .archive_session(session_id, device(), key)
        .await
        .expect("replay");
    assert!(replay.replayed);
    let error = runtime
        .enqueue(session_id, turn_request("refused"))
        .await
        .expect_err("archived");
    assert_eq!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::PreconditionFailed {
                reason: Precondition::SessionArchived
            }
        }
    );
    let unarchived = runtime
        .unarchive_session(session_id, device(), super::fixtures::key())
        .await
        .expect("unarchive");
    assert_eq!(unarchived.value.parts().lifecycle, SessionLifecycle::Active);
    enqueue(&runtime, session_id, "accepted again").await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archived_session_opened_for_reading_keeps_its_work_gate_closed() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    runtime
        .archive_session(session_id, device(), key())
        .await
        .expect("archive");
    let handle = runtime.actor_handle(session_id).await.expect("open");
    let error = handle
        .enqueue(turn_request("past the catalog"))
        .await
        .expect_err("gate closed at open");
    assert_eq!(error.kind(), session_runtime::ErrorKind::Archived);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_of_unknown_session_is_not_found() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let error = runtime
        .archive_session(SessionId::random().expect("id"), device(), key())
        .await
        .expect_err("unknown");
    assert!(matches!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::NotFound { .. }
        }
    ));
    shutdown(runtime).await;
}

async fn titled(runtime: &MasterRuntime, env: &Env, title: &str) -> SessionId {
    let project = register(runtime, env).await;
    let mut command = create_command(&project, None);
    command.title = Some(Title::new(title).expect("title"));
    runtime
        .create_session(command, device(), key())
        .await
        .expect("create")
        .value
        .parts()
        .session_id
}

#[tokio::test(flavor = "multi_thread")]
async fn title_search_is_case_insensitive_bounded_and_escapes_wildcards() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let first = titled(&runtime, &env, "Fix the Parser").await;
    let project = runtime
        .get_session(first)
        .await
        .expect("row")
        .parts()
        .project_id;
    let mut ids = vec![first];
    for title in ["parser cleanup", "PARSER 100% done", "unrelated"] {
        let mut command = create_command(
            &runtime
                .list_projects(ArchivedFilter::Include, limit(8))
                .await
                .expect("projects")
                .into_iter()
                .find(|candidate| candidate.project_id == project)
                .expect("project"),
            None,
        );
        command.title = Some(Title::new(title).expect("title"));
        ids.push(
            runtime
                .create_session(command, device(), key())
                .await
                .expect("create")
                .value
                .parts()
                .session_id,
        );
    }
    let search = |query: &str, bound: u16| {
        let query = TitleSearchQuery::try_from(query).expect("query");
        runtime.search_sessions(query, ALL, limit(bound))
    };
    assert_eq!(search("parser", 10).await.expect("search").len(), 3);
    assert_eq!(
        search("PaRsEr", 2).await.expect("search").len(),
        2,
        "bounded"
    );
    let percent = search("100%", 10).await.expect("search");
    assert_eq!(percent.len(), 1);
    assert_eq!(
        percent.first().expect("hit").parts().summary.title.as_str(),
        "PARSER 100% done"
    );
    assert!(
        search("%", 10).await.expect("search").len() == 1,
        "literal %"
    );
    runtime
        .archive_session(*ids.get(1).expect("id"), device(), key())
        .await
        .expect("archive");
    let active_only = SessionFilter {
        project: None,
        archived: ArchivedFilter::Exclude,
    };
    let query = TitleSearchQuery::try_from("parser").expect("query");
    assert_eq!(
        runtime
            .search_sessions(query, active_only, limit(10))
            .await
            .expect("search")
            .len(),
        2
    );
    shutdown(runtime).await;
}

async fn changes(runtime: &MasterRuntime, cursor: FeedCursor) -> Vec<CatalogChange> {
    match runtime
        .session_list_since(cursor, limit(256))
        .await
        .expect("feed")
    {
        FeedRead::Changes(page) => page.items.into_iter().map(|change| change.change).collect(),
        FeedRead::SnapshotRequired => panic!("unexpected snapshot"),
    }
}

fn session_upsert(changes: &[CatalogChange], session_id: SessionId) -> Option<SessionLifecycle> {
    changes.iter().find_map(|change| match change {
        CatalogChange::SessionUpsert(entry) if entry.parts().session_id == session_id => {
            Some(entry.parts().lifecycle)
        }
        _ => None,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn session_list_feed_carries_create_archive_unarchive_and_delete() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let start = runtime.feed_position().await.expect("position").head();
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    assert_eq!(
        session_upsert(&changes(&runtime, start).await, session_id),
        Some(SessionLifecycle::Active)
    );
    let created = runtime.feed_position().await.expect("position").head();
    runtime
        .archive_session(session_id, device(), key())
        .await
        .expect("archive");
    assert!(matches!(
        session_upsert(&changes(&runtime, created).await, session_id),
        Some(SessionLifecycle::Archived(_))
    ));
    let archived = runtime.feed_position().await.expect("position").head();
    runtime
        .unarchive_session(session_id, device(), key())
        .await
        .expect("unarchive");
    assert_eq!(
        session_upsert(&changes(&runtime, archived).await, session_id),
        Some(SessionLifecycle::Active)
    );
    runtime
        .delete_session(session_id, device(), key())
        .await
        .expect("delete");
    let all = changes(&runtime, start).await;
    assert!(all.contains(&CatalogChange::SessionRemoved(session_id)));
    assert_eq!(session_upsert(&all, session_id), None, "coalesced");
    let beyond = FeedCursor::try_from(
        i64::try_from(
            runtime
                .feed_position()
                .await
                .expect("position")
                .head()
                .to_u64(),
        )
        .expect("seq")
            + 10,
    )
    .expect("cursor");
    assert_eq!(
        runtime
            .session_list_since(beyond, limit(8))
            .await
            .expect("read"),
        FeedRead::SnapshotRequired,
        "a cursor from another history gets a snapshot"
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn title_profile_overrides_the_session_default_when_set() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let session_default = add_profile(&runtime, "session", None)
        .await
        .parts()
        .profile_id;
    let title = add_profile(&runtime, "titles", None)
        .await
        .parts()
        .profile_id;
    let shared = &runtime;
    let resolved = |profile| async move {
        shared
            .models()
            .resolve_title(profile)
            .await
            .expect("resolve")
            .expect("a model")
            .choice
            .profile_id
    };
    assert_eq!(resolved(Some(session_default)).await, session_default);
    runtime
        .set_title_profile(Some(title))
        .await
        .expect("set title profile");
    assert_eq!(runtime.title_profile().await.expect("read"), Some(title));
    assert_eq!(resolved(Some(session_default)).await, title);
    runtime.set_title_profile(None).await.expect("clear");
    assert_eq!(resolved(Some(session_default)).await, session_default);
    shutdown(runtime).await;
}
