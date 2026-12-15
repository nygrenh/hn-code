//! Approvals across sessions: a wait in one session does not block another's turn
//! (G-003), and `Recent` without a session lists resolved approvals of every session
//! (D-31).
use crate::prelude::*;

use std::sync::Arc;

use catalog::SessionStatus;
use id_base::{ApprovalId, SessionId};
use session_runtime::{RespondApprovalRequest, re_exports::ApprovalDecision};
use tokio::time::timeout;
use work_queue::{Mode, Title};

use super::fixtures::{
    Env, ProcessTool, WAIT, add_profile, config, create_command, device, enqueue, key, register,
    shutdown, text_round, tool_round, wait_for,
};
use crate::{ApprovalListing, MasterRuntime};

async fn status(runtime: &MasterRuntime, session_id: SessionId) -> SessionStatus {
    runtime
        .get_session(session_id)
        .await
        .expect("index row")
        .parts()
        .summary
        .status
}

async fn awaiting(runtime: &MasterRuntime, session_id: SessionId) -> ApprovalId {
    wait_for("a pending approval", || async {
        match status(runtime, session_id).await {
            SessionStatus::AwaitingApproval(approval) => Some(approval),
            _ => None,
        }
    })
    .await
}

async fn idle_after_turn(runtime: &MasterRuntime, session_id: SessionId) {
    wait_for("an idle session after a turn", || async {
        let entry = runtime.get_session(session_id).await.ok()?;
        let summary = &entry.parts().summary;
        (summary.status == SessionStatus::Idle && summary.indexed_through.get() > 2).then_some(())
    })
    .await;
}

/// Two titled `agent` sessions of one project sharing a profile with one model permit;
/// the titles keep auto-title jobs from taking scripted rounds.
async fn two_sessions(env: &Env) -> (MasterRuntime, SessionId, SessionId) {
    let runtime = env
        .try_start(config(|parts| parts.model_calls_per_profile = 1))
        .await
        .expect("start runtime");
    let project = register(&runtime, env).await;
    runtime
        .set_session_defaults(catalog::SessionDefaults {
            edit: catalog::Permission::Ask,
            run_commands: catalog::Permission::Ask,
            ..catalog::SessionDefaults::initial()
        })
        .await
        .expect("defaults ask");
    let profile = add_profile(&runtime, "fake", None).await;
    let profile = Some(profile.parts().profile_id);
    let first = titled(&runtime, &project, profile, "first").await;
    let second = titled(&runtime, &project, profile, "second").await;
    (runtime, first, second)
}

async fn titled(
    runtime: &MasterRuntime,
    project: &catalog::Project,
    profile: Option<id_base::ProfileId>,
    title: &str,
) -> SessionId {
    let mut command = create_command(project, profile);
    command.mode = Some(Mode::Agent);
    command.title = Some(Title::new(title).expect("title"));
    timeout(WAIT, runtime.create_session(command, device(), key()))
        .await
        .expect("create in time")
        .expect("create session")
        .value
        .parts()
        .session_id
}

async fn approve(runtime: &MasterRuntime, session_id: SessionId, approval: ApprovalId) {
    let request = RespondApprovalRequest {
        approval,
        decision: ApprovalDecision::Approve { remember: None },
        by: work_queue::Actor::Master,
        key: key(),
    };
    timeout(WAIT, runtime.respond_approval(session_id, request))
        .await
        .expect("answer in time")
        .expect("approved");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_wait_in_one_session_does_not_block_a_turn_in_another() {
    let tool = Arc::new(ProcessTool::new());
    let env = Env::new(vec![tool_round("call-1"), text_round("second done")])
        .with_tool(Arc::clone(&tool) as Arc<dyn agent::Tool>);
    let (runtime, first, second) = two_sessions(&env).await;
    enqueue(&runtime, first, "run the tests").await;
    let approval = awaiting(&runtime, first).await;

    enqueue(&runtime, second, "hello").await;
    idle_after_turn(&runtime, second).await;
    assert_eq!(
        status(&runtime, first).await,
        SessionStatus::AwaitingApproval(approval),
        "the first session still waits"
    );
    assert_eq!(tool.invoked.load(std::sync::atomic::Ordering::SeqCst), 0);

    approve(&runtime, first, approval).await;
    idle_after_turn(&runtime, first).await;
    assert_eq!(tool.invoked.load(std::sync::atomic::Ordering::SeqCst), 1);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn recent_approvals_without_a_session_include_resolved_ones_of_every_session() {
    let tool = Arc::new(ProcessTool::new());
    let env = Env::new(vec![
        tool_round("call-1"),
        text_round("first done"),
        tool_round("call-2"),
    ])
    .with_tool(Arc::clone(&tool) as Arc<dyn agent::Tool>);
    let (runtime, first, second) = two_sessions(&env).await;
    enqueue(&runtime, first, "run the tests").await;
    let resolved = awaiting(&runtime, first).await;
    approve(&runtime, first, resolved).await;
    idle_after_turn(&runtime, first).await;
    enqueue(&runtime, second, "run them again").await;
    let pending = awaiting(&runtime, second).await;

    let shared = &runtime;
    let listed = |listing| async move {
        timeout(WAIT, shared.list_approvals(None, listing, 10))
            .await
            .expect("listed in time")
            .expect("listed")
            .iter()
            .map(|listed| (listed.session_id, listed.approval.approval_id))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        listed(ApprovalListing::Pending).await,
        vec![(second, pending)]
    );
    assert_eq!(
        listed(ApprovalListing::Recent).await,
        vec![(second, pending), (first, resolved)],
        "newest request first, across sessions"
    );
    let one = timeout(
        WAIT,
        runtime.list_approvals(None, ApprovalListing::Recent, 1),
    )
    .await
    .expect("listed in time")
    .expect("listed");
    assert_eq!(one.len(), 1, "the limit applies across sessions");
    shutdown(runtime).await;
}
