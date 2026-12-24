//! Session delete: the full procedure, crash after each step, retry and busy refusal.
use crate::prelude::*;

use std::fs;

use catalog::{CatalogChange, FeedCursor, FeedRead, PageLimit, Precondition};
use id_base::SessionId;
use tokio::time::timeout;
use work_queue::ItemState;

use super::fixtures::{
    Env, WAIT, add_profile, create, device, enqueue, hanging_round, key, register, shutdown,
    wait_for,
};
use crate::{MasterRuntime, delete::DeleteFault, janitor};

fn entries(path: &std::path::Path) -> usize {
    fs::read_dir(path).expect("read dir").count()
}

fn is_gone(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::NotFound {
                entity: catalog::CatalogEntity::Session
            }
        }
    )
}

async fn removed_since(runtime: &MasterRuntime, cursor: FeedCursor, session_id: SessionId) -> bool {
    let limit = PageLimit::try_from(256_u16).expect("limit");
    match runtime
        .session_list_since(cursor, limit)
        .await
        .expect("feed read")
    {
        FeedRead::Changes(page) => page
            .items
            .iter()
            .any(|change| change.change == CatalogChange::SessionRemoved(session_id)),
        FeedRead::SnapshotRequired => panic!("unexpected snapshot"),
    }
}

/// Asserts the row and the directory of `session_id` are gone.
async fn assert_deleted(runtime: &MasterRuntime, env: &Env, session_id: SessionId) {
    let error = runtime
        .get_session(session_id)
        .await
        .expect_err("row removed");
    assert!(is_gone(&error), "{error}");
    assert!(
        !env.session_dir(session_id).exists(),
        "directory moved away"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_removes_directory_and_row_and_replays() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    let cursor = runtime.feed_position().await.expect("position").head();
    let key = key();
    let deleted = timeout(WAIT, runtime.delete_session(session_id, device(), key))
        .await
        .expect("delete in time")
        .expect("delete");
    assert_eq!(deleted.value, session_id);
    assert!(!deleted.replayed);
    assert_deleted(&runtime, &env, session_id).await;
    assert!(removed_since(&runtime, cursor, session_id).await);
    assert_eq!(entries(&env.data.join("trash")), 1);
    let purged = janitor::tick(runtime.shared()).await.expect("janitor tick");
    assert_eq!(purged, 1);
    assert_eq!(entries(&env.data.join("trash")), 0);
    let again = runtime
        .delete_session(session_id, device(), key)
        .await
        .expect("replay");
    assert!(again.replayed);
    let other = runtime
        .delete_session(session_id, device(), super::fixtures::key())
        .await
        .expect_err("a new key on a deleted session");
    assert!(is_gone(&other));
    shutdown(runtime).await;
}

/// Crashes a delete at `fault`, restarts, and checks startup finished it.
async fn crash_and_resume(fault: DeleteFault) {
    let env = Env::new(Vec::new());
    let mut runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    let key = key();
    runtime.set_delete_fault(Some(fault));
    timeout(WAIT, runtime.delete_session(session_id, device(), key))
        .await
        .expect("delete in time")
        .expect_err("simulated crash");
    let hidden = runtime
        .get_session(session_id)
        .await
        .expect_err("a deleting session is hidden");
    assert!(is_gone(&hidden));
    shutdown(runtime).await;
    let runtime = env.start().await;
    assert_deleted(&runtime, &env, session_id).await;
    assert_eq!(entries(&env.data.join("sessions")), 0);
    let retried = runtime
        .delete_session(session_id, device(), key)
        .await
        .expect("retry replays");
    assert!(retried.replayed, "{fault:?}");
    assert_eq!(retried.value, session_id);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_after_delete_begin_resumes_at_startup() {
    crash_and_resume(DeleteFault::Begun).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_after_actor_retired_resumes_at_startup() {
    crash_and_resume(DeleteFault::Retired).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_after_trash_rename_resumes_at_startup() {
    crash_and_resume(DeleteFault::Trashed).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_with_a_running_item_fails_session_busy_and_changes_nothing() {
    let env = Env::new(vec![hanging_round()]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    let item = enqueue(&runtime, session_id, "hang").await;
    wait_for("a running turn", || async {
        let state = env.item(session_id, item).await.state().clone();
        (state == ItemState::Running).then_some(())
    })
    .await;
    let error = runtime
        .delete_session(session_id, device(), key())
        .await
        .expect_err("busy");
    assert!(
        matches!(
            error.kind(),
            ErrorKind::Catalog {
                kind: catalog::ErrorKind::PreconditionFailed {
                    reason: Precondition::SessionBusy(_)
                }
            }
        ),
        "{error}"
    );
    runtime.get_session(session_id).await.expect("row kept");
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_retires_an_open_actor_and_refuses_reactivation() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    runtime
        .session_status(session_id)
        .await
        .expect("open actor");
    assert_eq!(runtime.open_actors().await.expect("count"), 1);
    runtime
        .delete_session(session_id, device(), key())
        .await
        .expect("delete");
    assert_eq!(runtime.open_actors().await.expect("count"), 0);
    let error = runtime.session_status(session_id).await.expect_err("gone");
    assert!(is_gone(&error));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn janitor_purges_trash_at_startup_in_bounded_ticks() {
    let env = Env::new(Vec::new());
    shutdown(env.start().await).await;
    for n in 0..3 {
        fs::create_dir_all(
            env.data
                .join("trash")
                .join(format!("leftover.{n}"))
                .join("inner"),
        )
        .expect("trash entry");
    }
    let runtime = env
        .try_start(super::fixtures::config(|parts| {
            parts.trash_purge_per_tick = 2;
        }))
        .await
        .expect("start");
    // The first tick runs at startup and removes at most two entries.
    wait_for("the startup purge", || async {
        (entries(&env.data.join("trash")) == 1).then_some(())
    })
    .await;
    assert_eq!(janitor::tick(runtime.shared()).await.expect("tick"), 1);
    assert_eq!(entries(&env.data.join("trash")), 0);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delete_drops_the_catalog_attention_state_of_the_session() {
    let env = Env::new(vec![super::fixtures::text_round("done")]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await;
    let session_id = create(&runtime, &project, Some(profile.parts().profile_id))
        .await
        .parts()
        .session_id;
    let item = enqueue(&runtime, session_id, "hi").await;
    // Delete checks the live actor status, so wait for the item and the actor, not the index.
    wait_for("a finished turn and an idle actor", || async {
        let state = env.item(session_id, item).await.state().clone();
        let live = runtime.session_status(session_id).await.ok()?.status;
        (state == ItemState::Succeeded && live == session::SessionStatus::Idle).then_some(())
    })
    .await;
    wait_for("an idle catalog entry", || async {
        let entry = runtime.get_session(session_id).await.ok()?;
        (entry.parts().summary.status == catalog::SessionStatus::Idle).then_some(())
    })
    .await;
    assert_eq!(runtime.catalog_tracked().await, Some(1));
    timeout(WAIT, runtime.delete_session(session_id, device(), key()))
        .await
        .expect("delete in time")
        .expect("deleted");
    assert_eq!(
        runtime.catalog_tracked().await,
        Some(0),
        "the deleted session's state is gone"
    );
    shutdown(runtime).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_delete_takes_scratch_along_with_closed_folders_and_follows_no_link() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    let outside = env.data.join("outside");
    fs::create_dir(&outside).expect("folder");
    fs::write(outside.join("kept"), "").expect("file");
    let mode = |path: &std::path::Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("mode");
    };
    mode(&outside, 0o500);
    let scratch = env.session_dir(session_id).join("scratch");
    let cache = scratch.join("cache/module");
    fs::create_dir_all(&cache).expect("folders");
    fs::write(cache.join("source"), "").expect("file");
    symlink(&outside, cache.join("link")).expect("link");
    mode(&cache, 0o500);
    mode(&scratch.join("cache"), 0o000);
    runtime
        .delete_session(session_id, device(), key())
        .await
        .expect("delete");
    let purged = janitor::tick(runtime.shared()).await.expect("tick");
    assert_eq!((purged, entries(&env.data.join("trash"))), (1, 0));
    assert_eq!(entries(&outside), 1);
    let kept = fs::metadata(&outside).expect("metadata").permissions();
    assert_eq!(kept.mode() & 0o777, 0o500);
    mode(&outside, 0o700);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn trash_that_cannot_be_removed_holds_up_no_other_and_is_tried_again() {
    let env = Env::new(Vec::new());
    let runtime = env
        .try_start(super::fixtures::config(|parts| {
            parts.trash_purge_per_tick = 1;
        }))
        .await
        .expect("start");
    let trash = env.data.join("trash");
    // A file is no folder tree, so its removal fails.
    for name in ["a", "b", "c"] {
        fs::write(trash.join(name), "").expect("file");
    }
    fs::create_dir(trash.join("z")).expect("folder");
    wait_for("the removable entry", || async {
        janitor::tick(runtime.shared()).await.expect("tick");
        (!trash.join("z").exists()).then_some(())
    })
    .await;
    assert_eq!(entries(&trash), 3);
    fs::remove_file(trash.join("b")).expect("remove");
    fs::create_dir(trash.join("b")).expect("folder");
    // The runtime's own janitor may remove it first.
    wait_for("the retried entry", || async {
        janitor::tick(runtime.shared()).await.expect("tick");
        (!trash.join("b").exists()).then_some(())
    })
    .await;
    assert_eq!(entries(&trash), 2);
    shutdown(runtime).await;
}
