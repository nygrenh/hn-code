//! Physical work is owned per session by the supervisor, across actor replacement.
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::OperationEnd;
use id_base::{ItemId, SessionId};
use session_runtime::StopRequest;
use tokio::time::timeout;
use work_queue::{ItemState, Mode, StopScope, Title};

use super::fixtures::{
    Env, LingeringTool, WAIT, add_profile, config, create_command, device, enqueue, key, register,
    shutdown, text_round, tool_round, wait_for,
};
use crate::{MasterRuntime, supervisor::CloseMode};

/// A session whose stopped turn left one process behind.
async fn left_behind(env: &Env, tool: &LingeringTool) -> (MasterRuntime, SessionId) {
    let runtime = env
        .try_start(config(|parts| {
            parts.actor_shutdown_deadline = Duration::from_secs(1);
        }))
        .await
        .expect("start runtime");
    let project = register(&runtime, env).await;
    let profile = add_profile(&runtime, "fake", None).await;
    let mut command = create_command(&project, Some(profile.parts().profile_id));
    command.mode = Some(Mode::Agent);
    command.title = Some(Title::new("physical").expect("title"));
    let session_id = runtime
        .create_session(command, device(), key())
        .await
        .expect("create session")
        .value
        .parts()
        .session_id;
    let item = enqueue(&runtime, session_id, "go").await;
    wait_for("the process", || async {
        (!tool.work.lock().expect("work").is_empty()).then_some(())
    })
    .await;
    let request = StopRequest {
        scope: StopScope::RunningTurn,
        by: work_queue::Actor::Master,
        key: key(),
    };
    timeout(WAIT, runtime.stop(session_id, request))
        .await
        .expect("stop in time")
        .expect("stop");
    ended(env, session_id, item).await;
    (runtime, session_id)
}

async fn ended(env: &Env, session_id: SessionId, item: ItemId) {
    wait_for("the item to end", || async {
        env.item(session_id, item)
            .await
            .state()
            .is_terminal()
            .then_some(())
    })
    .await;
}

fn env(tool: &Arc<LingeringTool>) -> Env {
    Env::new(vec![tool_round("call-1"), text_round("done")])
        .with_tool(Arc::clone(tool) as Arc<dyn agent::Tool>)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_actor_waits_for_physical_work_of_the_one_before() {
    let tool = Arc::new(LingeringTool::new());
    let env = env(&tool);
    let (runtime, session_id) = left_behind(&env, &tool).await;
    timeout(
        WAIT,
        runtime.supervisor().close(session_id, CloseMode::Evict),
    )
    .await
    .expect("evicted in time")
    .expect("evicted");

    let item = enqueue(&runtime, session_id, "again").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        env.item(session_id, item).await.state(),
        &ItemState::Queued,
        "no turn starts beside the old process"
    );
    let delete = key();
    let error = timeout(WAIT, runtime.delete_session(session_id, device(), delete))
        .await
        .expect("refused in time")
        .expect_err("files are still in use");
    assert_eq!(error.kind(), ErrorKind::Busy);
    assert!(env.session_dir(session_id).exists());

    for guard in tool.work.lock().expect("work").drain(..) {
        guard.finish(OperationEnd::Completed);
    }
    timeout(WAIT, runtime.delete_session(session_id, device(), delete))
        .await
        .expect("deleted in time")
        .expect("the same delete completes");
    assert!(!env.session_dir(session_id).exists());
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn finished_work_lets_the_replacement_actor_start_its_turn() {
    let tool = Arc::new(LingeringTool::new());
    let env = env(&tool);
    let (runtime, session_id) = left_behind(&env, &tool).await;
    runtime
        .supervisor()
        .close(session_id, CloseMode::Evict)
        .await
        .expect("evicted");
    let item = enqueue(&runtime, session_id, "again").await;
    for guard in tool.work.lock().expect("work").drain(..) {
        guard.finish(OperationEnd::Completed);
    }
    ended(&env, session_id, item).await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_reports_physical_work_it_could_not_drain() {
    let tool = Arc::new(LingeringTool::new());
    let env = env(&tool);
    let (runtime, _session_id) = left_behind(&env, &tool).await;
    // A dropped process guard cannot attest that the process is gone.
    tool.work.lock().expect("work").clear();
    timeout(WAIT, runtime.shutdown())
        .await
        .expect("bounded by the shutdown deadline")
        .expect_err("unresolved physical work");
}
