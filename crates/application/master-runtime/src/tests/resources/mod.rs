//! Master resources: the executor as the only process bound (E-P4-1), shutdown refusal, and
//! commands running in the project folder.
use crate::prelude::*;

use id_base::{ItemId, ProfileId, SessionId};
use session_runtime::{EnqueueRequest, MasterResources};
use tokio::time::timeout;
use work_queue::{
    Delivery, EnqueueCommand, ExecuteCommand, ExecuteTimeout, ItemPayload, ItemState, Lane,
    Resource, ResourceMode, ResourceRequest, TurnOverrides, WorkingDir,
};

use super::fixtures::{Env, WAIT, create, key, register, shutdown, wait_for};
use crate::resources::Resources;

fn profile() -> ProfileId {
    ProfileId::random().expect("entropy")
}

#[tokio::test]
async fn closing_refuses_waiters_and_processes_are_never_a_master_resource() {
    let resources = Resources::new(1, 1);
    let one = profile();
    let held = resources
        .acquire(ResourceRequest::model(one))
        .await
        .expect("holder");
    let waiter = resources.acquire(ResourceRequest::model(one));
    resources.close();
    let refused = timeout(WAIT, waiter).await.expect("the waiter wakes");
    refused.expect_err("the waiter is refused");
    assert!(
        resources
            .acquire(ResourceRequest::model(profile()))
            .await
            .is_err(),
        "a semaphore created after close refuses too"
    );
    let process = ResourceRequest::new(Resource::Process, ResourceMode::Counted).expect("counted");
    let refused = resources.acquire(process).await.expect_err("not granted");
    assert_eq!(refused.kind(), session_runtime::ErrorKind::Port);
    drop(held);
}

fn execute() -> EnqueueRequest {
    let command = EnqueueCommand::new(
        Lane::Workspace,
        ItemPayload::Workspace(ExecuteCommand {
            argv: work_queue::Argv::new(vec!["make".to_owned()]).expect("argv"),
            cwd: WorkingDir::new("").expect("cwd"),
            timeout: ExecuteTimeout::from_millis(60_000).expect("timeout"),
        }),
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
async fn sessions_of_one_project_run_in_the_project_folder() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let first = create(&runtime, &project, None).await.parts().session_id;
    let second = create(&runtime, &project, None).await.parts().session_id;
    for session in [first, second] {
        let item = submit(&runtime, session).await;
        assert_eq!(terminal(&env, session, item).await, ItemState::Succeeded);
        assert!(!env.session_dir(session).join("worktree").exists());
    }
    let canonical = std::fs::canonicalize(&env.repo).expect("canonical");
    assert_eq!(env.executor.roots(), vec![canonical.clone(), canonical]);
    shutdown(runtime).await;
}
