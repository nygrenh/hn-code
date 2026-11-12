//! Session create: crash points resolved at startup, idempotent replay, and rename.
use crate::prelude::*;

use std::fs;

use catalog::{ArchivedFilter, PageLimit, SessionFilter, SessionLifecycle};
use id_base::SessionId;
use tokio::time::timeout;
use work_queue::Title;

use super::fixtures::{
    Env, WAIT, create, create_command, device, key, register, shutdown, wait_for,
};
use crate::{MasterRuntime, create::CreateFault};

async fn session_ids(runtime: &MasterRuntime) -> Vec<SessionId> {
    let filter = SessionFilter {
        project: None,
        archived: ArchivedFilter::Include,
    };
    let limit = PageLimit::try_from(64_u16).expect("limit");
    runtime
        .list_sessions(filter, None, limit)
        .await
        .expect("list sessions")
        .items
        .iter()
        .map(|entry| entry.parts().session_id)
        .collect()
}

fn dir_entries(path: &std::path::Path) -> usize {
    fs::read_dir(path).expect("read dir").count()
}

/// Crashes a create at `fault`, restarts, retries the same key, and returns whether the
/// retry replayed and the session ids then listed.
async fn crash_and_retry(fault: CreateFault) -> (bool, Vec<SessionId>, Env) {
    let env = Env::new(Vec::new());
    let mut runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let key = key();
    runtime.set_create_fault(Some(fault));
    timeout(
        WAIT,
        runtime.create_session(create_command(&project, None), device(), key),
    )
    .await
    .expect("create in time")
    .expect_err("simulated crash");
    shutdown(runtime).await;
    let runtime = env.start().await;
    assert!(
        session_ids(&runtime).await.len() <= 1,
        "at most one session"
    );
    let retried = timeout(
        WAIT,
        runtime.create_session(create_command(&project, None), device(), key),
    )
    .await
    .expect("retry in time")
    .expect("retry");
    let ids = session_ids(&runtime).await;
    assert_eq!(ids, vec![retried.value.parts().session_id]);
    assert_eq!(retried.value.parts().lifecycle, SessionLifecycle::Active);
    shutdown(runtime).await;
    (retried.replayed, ids, env)
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_after_catalog_begin_is_rolled_back_and_retry_creates_one_session() {
    let (replayed, ids, env) = crash_and_retry(CreateFault::Begun).await;
    assert!(!replayed, "the pending record was discarded");
    assert_eq!(ids.len(), 1);
    assert_eq!(dir_entries(&env.data.join("tmp")), 0);
    assert_eq!(dir_entries(&env.data.join("sessions")), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_after_database_creation_is_rolled_back_and_retry_creates_one_session() {
    let (replayed, ids, env) = crash_and_retry(CreateFault::DatabaseBuilt).await;
    assert!(!replayed, "the staged database was removed");
    assert_eq!(ids.len(), 1);
    assert_eq!(dir_entries(&env.data.join("tmp")), 0);
    assert_eq!(dir_entries(&env.data.join("sessions")), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_after_rename_is_finished_at_startup_and_retry_replays_it() {
    let (replayed, ids, env) = crash_and_retry(CreateFault::Renamed).await;
    assert!(replayed, "startup finished the create");
    assert_eq!(ids.len(), 1);
    let session_id = *ids.first().expect("one session");
    assert!(env.session_dir(session_id).join("session.db").exists());
    assert_eq!(dir_entries(&env.data.join("sessions")), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn create_with_the_same_key_replays_and_another_command_conflicts() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let key = key();
    let first = runtime
        .create_session(create_command(&project, None), device(), key)
        .await
        .expect("create");
    let again = runtime
        .create_session(create_command(&project, None), device(), key)
        .await
        .expect("replay");
    assert!(again.replayed);
    assert_eq!(
        again.value.parts().session_id,
        first.value.parts().session_id
    );
    let mut other = create_command(&project, None);
    other.title = Some(Title::new("other").expect("title"));
    let error = runtime
        .create_session(other, device(), key)
        .await
        .expect_err("key reused for another command");
    assert_eq!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::IdempotencyConflict
        }
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_reaches_the_index_through_the_actor() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    runtime
        .rename_session(
            session_id,
            Title::new("renamed").expect("title"),
            device(),
            key(),
        )
        .await
        .expect("rename");
    wait_for("renamed index row", || async {
        let entry = runtime.get_session(session_id).await.ok()?;
        (entry.parts().summary.title.as_str() == "renamed").then_some(())
    })
    .await;
    shutdown(runtime).await;
}
