//! Master resources: who works first, shutdown refusal, and commands running in the project
//! folder.
use crate::prelude::*;

use std::time::Duration;

use id_base::{ItemId, SessionId};
use session_runtime::{Asker, EnqueueRequest, MasterResources, WorkOrigin};
use tokio::time::timeout;
use work_queue::{
    Delivery, EnqueueCommand, ExecuteCommand, ExecuteTimeout, ItemPayload, ItemState, Lane,
    TurnOverrides, WorkingDir,
};

use super::fixtures::{Env, WAIT, create, key, register, shutdown, wait_for};
use crate::resources::Resources;

fn asker(session: u8, origin: WorkOrigin) -> Asker {
    Asker::of_session(SessionId::from_bytes([session; 16]), origin)
}

#[tokio::test]
async fn closing_refuses_waiters_and_later_requests() {
    let resources = Resources::new(1);
    let person = asker(1, WorkOrigin::Person);
    let held = resources.work_permit(person).await.expect("holder");
    let mut waiter = resources.work_permit(asker(2, WorkOrigin::Person));
    let waits = timeout(Duration::ZERO, &mut waiter).await;
    waits.expect_err("the only permit is held");
    resources.close();
    let refused = timeout(WAIT, waiter).await.expect("the waiter wakes");
    let refused = refused.expect_err("the waiter is refused");
    assert_eq!(refused.kind(), session_runtime::ErrorKind::Port);
    let later = resources.work_permit(person).await;
    later.expect_err("a later request is refused too");
    drop(held);
}

#[tokio::test]
async fn persons_work_first_then_groups_in_turn_then_titles() {
    let resources = Resources::new(1);
    let held = resources.work_permit(asker(9, WorkOrigin::Person)).await;
    let agent = |group: u8, agent: u8| Asker {
        group: SessionId::from_bytes([group; 16]).into(),
        ..asker(agent, WorkOrigin::Agent)
    };
    let order = [
        ("title", asker(1, WorkOrigin::Nobody)),
        ("group 1", agent(1, 11)),
        ("group 2", agent(2, 21)),
        ("group 1 again", agent(1, 12)),
        ("person", asker(3, WorkOrigin::Person)),
    ];
    let mut waiters = Vec::new();
    for (name, asker) in order {
        let mut waiter = resources.work_permit(asker);
        let waits = timeout(Duration::ZERO, &mut waiter).await;
        waits.expect_err("the only permit is held");
        waiters.push((name, waiter));
    }
    drop(held);
    let mut worked = Vec::new();
    while !waiters.is_empty() {
        let mut granted = None;
        for (at, (_, waiter)) in waiters.iter_mut().enumerate() {
            if let Ok(permit) = timeout(Duration::ZERO, waiter).await {
                granted = Some((at, permit.expect("open")));
                break;
            }
        }
        let (at, permit) = granted.expect("a free permit is given at once");
        worked.push(waiters.remove(at).0);
        drop(permit);
    }
    // Group 1 used none of its stretch, so it goes on before group 2.
    let expected = ["person", "group 1", "group 1 again", "group 2", "title"];
    assert_eq!(worked, expected);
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
