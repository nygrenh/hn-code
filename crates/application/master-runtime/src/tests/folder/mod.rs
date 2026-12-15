//! The project folder survives every path that deletes, recovers or rolls back.
use crate::prelude::*;

use std::{fs, path::Path};

use id_base::SessionId;
use tokio::time::timeout;

use super::fixtures::{
    Env, WAIT, add_profile, create, create_command, device, enqueue,
    folder::{Contents, contents, seed},
    hanging_round, key, register, shutdown, text_round, wait_for,
};
use crate::{MasterRuntime, RegisterProject, create::CreateFault, delete::DeleteFault, janitor};

fn seeded(scripts: Vec<Vec<super::fixtures::Step>>) -> (Env, Contents) {
    let env = Env::new(scripts);
    seed(&env.repo);
    let before = contents(&env.repo);
    (env, before)
}

#[track_caller]
fn assert_untouched(env: &Env, before: &Contents) {
    assert_eq!(&contents(&env.repo), before, "the project folder changed");
}

async fn delete(runtime: &MasterRuntime, session_id: SessionId) {
    timeout(WAIT, runtime.delete_session(session_id, device(), key()))
        .await
        .expect("delete in time")
        .expect("delete");
    janitor::tick(runtime.shared()).await.expect("purge");
}

async fn turn_to_completion(runtime: &MasterRuntime, env: &Env, session_id: SessionId) {
    let item = enqueue(runtime, session_id, "hello").await;
    // Delete checks the live actor status, which settles after the item does.
    wait_for("the turn to end and the actor to idle", || async {
        let ended = env.item(session_id, item).await.state().is_terminal();
        let live = runtime.session_status(session_id).await.ok()?.status;
        (ended && live == session::SessionStatus::Idle).then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_and_trash_purge_leave_the_folder_untouched() {
    let (env, before) = seeded(vec![text_round("done")]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    turn_to_completion(&runtime, &env, session_id).await;
    delete(&runtime, session_id).await;
    assert_untouched(&env, &before);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delete_crashed_at_any_step_leaves_the_folder_untouched() {
    for fault in [
        DeleteFault::Begun,
        DeleteFault::Retired,
        DeleteFault::Trashed,
    ] {
        let (env, before) = seeded(Vec::new());
        let mut runtime = env.start().await;
        let project = register(&runtime, &env).await;
        let session_id = create(&runtime, &project, None).await.parts().session_id;
        runtime.set_delete_fault(Some(fault));
        timeout(WAIT, runtime.delete_session(session_id, device(), key()))
            .await
            .expect("delete in time")
            .expect_err("simulated crash");
        assert_untouched(&env, &before);
        shutdown(runtime).await;
        let runtime = env.start().await;
        janitor::tick(runtime.shared()).await.expect("purge");
        assert_untouched(&env, &before);
        shutdown(runtime).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_of_a_turn_crashed_mid_run_leaves_the_folder_untouched() {
    let (env, before) = seeded(vec![hanging_round()]);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await.parts().profile_id;
    let session_id = create(&runtime, &project, Some(profile))
        .await
        .parts()
        .session_id;
    let item = enqueue(&runtime, session_id, "hello").await;
    wait_for("the turn to run", || async {
        env.item(session_id, item)
            .await
            .state()
            .is_executing()
            .then_some(())
    })
    .await;
    // Dropping without shutdown aborts every task, as a crash would.
    drop(runtime);
    let runtime = wait_for("the lock to free", || async {
        env.try_start(super::fixtures::config(|_| {})).await.ok()
    })
    .await;
    wait_for("the turn to be recovered", || async {
        env.item(session_id, item)
            .await
            .state()
            .is_terminal()
            .then_some(())
    })
    .await;
    assert_untouched(&env, &before);
    delete(&runtime, session_id).await;
    assert_untouched(&env, &before);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_create_crashed_at_any_step_leaves_the_folder_untouched() {
    for fault in [
        CreateFault::Begun,
        CreateFault::DatabaseBuilt,
        CreateFault::Renamed,
    ] {
        let (env, before) = seeded(Vec::new());
        let mut runtime = env.start().await;
        let project = register(&runtime, &env).await;
        runtime.set_create_fault(Some(fault));
        runtime
            .create_session(create_command(&project, None), device(), key())
            .await
            .expect_err("simulated crash");
        assert_untouched(&env, &before);
        shutdown(runtime).await;
        let runtime = env.start().await;
        assert_untouched(&env, &before);
        shutdown(runtime).await;
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_rolled_back_create_leaves_the_folder_untouched() {
    use std::os::unix::fs::PermissionsExt;

    let (env, before) = seeded(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let sessions = env.data.join("sessions");
    let set =
        |mode| fs::set_permissions(&sessions, fs::Permissions::from_mode(mode)).expect("mode");
    set(0o500);
    let failed = runtime
        .create_session(create_command(&project, None), device(), key())
        .await;
    set(0o700);
    failed.expect_err("the session directory cannot be published");
    assert_untouched(&env, &before);
    shutdown(runtime).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn cleanup_removes_links_into_the_folder_and_never_follows_them() {
    let (env, before) = seeded(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let session_id = create(&runtime, &project, None).await.parts().session_id;
    shutdown(runtime).await;
    let link = |at: &Path| std::os::unix::fs::symlink(&env.repo, at).expect("link");
    let stray = |byte| SessionId::from_bytes([byte; 16]);
    link(&env.data.join("tmp").join(format!("create-{}", stray(1))));
    link(&env.data.join("sessions").join(stray(2).to_string()));
    link(&env.data.join("trash").join("old"));
    link(&env.session_dir(session_id).join("worktree"));
    let runtime = env.start().await;
    delete(&runtime, session_id).await;
    janitor::tick(runtime.shared()).await.expect("purge");
    assert_untouched(&env, &before);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_registration_and_project_archive_leave_the_folder_untouched() {
    let (env, before) = seeded(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let again = RegisterProject {
        repo_path: env.repo.clone(),
        name: None,
    };
    runtime
        .register_project(again, device(), key())
        .await
        .expect_err("already registered");
    let inside = RegisterProject {
        repo_path: env.repo.join("untracked"),
        name: None,
    };
    runtime
        .register_project(inside, device(), key())
        .await
        .expect_err("not a repository root");
    runtime
        .archive_project(project.project_id, device(), key())
        .await
        .expect("archive");
    assert_untouched(&env, &before);
    shutdown(runtime).await;
}
