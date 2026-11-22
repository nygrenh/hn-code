//! Master resources: exclusive `repo(project)` locks, the executor as the only process
//! bound (E-P4-1), shutdown refusal, and two sessions of one project preparing in turn.
use crate::prelude::*;

use std::time::Duration;

use id_base::{ItemId, ProjectId, SessionId};
use session_runtime::{EnqueueRequest, MasterResources};
use tokio::time::timeout;
use work_queue::{
    Delivery, EnqueueCommand, ExecuteCommand, ExecuteTimeout, FailureClass, ItemPayload, ItemState,
    Lane, Resource, ResourceMode, ResourceRequest, StateKind, TurnOverrides, WorkingDir,
    WorkspacePayload,
};

use super::fixtures::{Env, WAIT, config, create, key, register, shutdown, wait_for};
use crate::resources::Resources;

fn project() -> ProjectId {
    ProjectId::random().expect("entropy")
}

#[tokio::test]
async fn a_repo_lock_is_exclusive_per_project_and_independent_across_projects() {
    let resources = Resources::new(4, 2);
    let (one, other) = (project(), project());
    let held = resources
        .acquire(ResourceRequest::repo(one))
        .await
        .expect("first holder");
    let blocked = timeout(
        Duration::from_millis(100),
        resources.acquire(ResourceRequest::repo(one)),
    )
    .await;
    assert!(blocked.is_err(), "a second holder of one project waits");
    let independent = timeout(WAIT, resources.acquire(ResourceRequest::repo(other)))
        .await
        .expect("another project is free")
        .expect("granted");
    drop(held);
    let next = timeout(WAIT, resources.acquire(ResourceRequest::repo(one)))
        .await
        .expect("released on drop")
        .expect("granted");
    drop((independent, next));
}

#[tokio::test]
async fn closing_refuses_waiters_and_processes_are_never_a_master_resource() {
    let resources = Resources::new(1, 1);
    let one = project();
    let held = resources
        .acquire(ResourceRequest::repo(one))
        .await
        .expect("holder");
    let waiter = resources.acquire(ResourceRequest::repo(one));
    resources.close();
    let refused = timeout(WAIT, waiter).await.expect("the waiter wakes");
    refused.expect_err("the waiter is refused");
    assert!(
        resources
            .acquire(ResourceRequest::repo(project()))
            .await
            .is_err(),
        "a lock created after close refuses too"
    );
    let process = ResourceRequest::new(Resource::Process, ResourceMode::Counted).expect("counted");
    let refused = resources.acquire(process).await.expect_err("not granted");
    assert_eq!(refused.kind(), session_runtime::ErrorKind::Port);
    drop(held);
}

fn execute() -> EnqueueRequest {
    let command = EnqueueCommand::new(
        Lane::Workspace,
        ItemPayload::Workspace(WorkspacePayload::Execute(ExecuteCommand {
            argv: work_queue::Argv::new(vec!["make".to_owned()]).expect("argv"),
            cwd: WorkingDir::new("").expect("cwd"),
            timeout: ExecuteTimeout::from_millis(60_000).expect("timeout"),
        })),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .expect("execute");
    EnqueueRequest {
        command,
        by: work_queue::Actor::Master,
        key: key(),
        uploads: Vec::new(),
    }
}

async fn submit(runtime: &crate::MasterRuntime, session: SessionId) -> ItemId {
    timeout(WAIT, runtime.enqueue(session, execute()))
        .await
        .expect("enqueue in time")
        .expect("enqueue")
        .item
        .id()
}

async fn terminal(env: &Env, session: SessionId, item: ItemId) -> ItemState {
    wait_for("a terminal item", || async move {
        let row = env.item(session, item).await;
        row.state().is_terminal().then(|| row.state().clone())
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn two_sessions_of_one_project_prepare_their_worktrees_one_at_a_time() {
    let env = Env::new(Vec::new());
    env.workspace.set_prepare_delay(Duration::from_millis(200));
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let first = create(&runtime, &project, None).await.parts().session_id;
    let second = create(&runtime, &project, None).await.parts().session_id;
    let items = [
        (first, submit(&runtime, first).await),
        (second, submit(&runtime, second).await),
    ];
    for (session, item) in items {
        assert_eq!(terminal(&env, session, item).await, ItemState::Succeeded);
    }
    assert_eq!(env.workspace.prepares(), 2);
    assert_eq!(
        env.workspace.max_concurrent(),
        1,
        "repo(project) serialises prepares"
    );
    assert_eq!(env.executor.calls(), 2);
    let canonical = std::fs::canonicalize(&env.repo).expect("canonical");
    assert!(
        env.workspace
            .repositories()
            .iter()
            .all(|repo| std::path::Path::new(repo) == canonical),
        "prepares use the project repository"
    );
    for session in [first, second] {
        assert!(env.session_dir(session).join("worktree").is_dir());
    }
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repo_lock_held_past_resource_wait_max_fails_the_item_workspace_busy() {
    let env = Env::new(Vec::new());
    env.workspace.set_prepare_delay(Duration::from_secs(2));
    let runtime = env
        .try_start(config(|parts| {
            let mut actor = *parts.actor.parts();
            actor.resource_wait_max = Duration::from_millis(200);
            parts.actor = session_runtime::ActorConfig::try_new(actor).expect("actor config");
        }))
        .await
        .expect("start");
    let project = register(&runtime, &env).await;
    let first = create(&runtime, &project, None).await.parts().session_id;
    let second = create(&runtime, &project, None).await.parts().session_id;
    let holder = submit(&runtime, first).await;
    wait_for("the first prepare to start", || async {
        (!env.workspace.repositories().is_empty()).then_some(())
    })
    .await;
    let waiter = submit(&runtime, second).await;
    let state = terminal(&env, second, waiter).await;
    assert_eq!(state.kind(), StateKind::Failed);
    assert!(matches!(
        state,
        ItemState::Failed {
            class: FailureClass::WorkspaceBusy,
            ..
        }
    ));
    assert_eq!(terminal(&env, first, holder).await, ItemState::Succeeded);
    shutdown(runtime).await;
}
