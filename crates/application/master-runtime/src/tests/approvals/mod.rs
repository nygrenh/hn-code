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
    script_round, shutdown, text_round, tool_round, wait_for,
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
            SessionStatus::AwaitingApproval(approval, _) => Some(approval),
            _ => None,
        }
    })
    .await
}

pub(super) async fn idle_after_turn(runtime: &MasterRuntime, session_id: SessionId) {
    wait_for("an idle session after a turn", || async {
        let entry = runtime.get_session(session_id).await.ok()?;
        let summary = &entry.parts().summary;
        (summary.status == SessionStatus::Idle && summary.indexed_through.get() > 2).then_some(())
    })
    .await;
}

/// Two titled `agent` sessions of one project sharing a model server that takes one
/// request at a time;
/// the titles keep auto-title jobs from taking scripted rounds.
async fn two_sessions(env: &Env) -> (MasterRuntime, SessionId, SessionId) {
    let runtime = env.start().await;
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
    let address = profile.server().clone();
    runtime
        .set_model_server(catalog::SetModelServer {
            settings: catalog::ModelServerSettings {
                requests_at_once: Some(1_u16.try_into().expect("one")),
                ..catalog::ModelServerSettings::for_address(&address)
            },
            address,
        })
        .await
        .expect("one at a time");
    let profile = Some(profile.parts().profile_id);
    let first = titled(&runtime, &project, profile, "first").await;
    let second = titled(&runtime, &project, profile, "second").await;
    (runtime, first, second)
}

pub(super) async fn titled(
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
        SessionStatus::AwaitingApproval(approval, std::num::NonZeroU32::MIN),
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

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_approvals_are_paged_and_their_arguments_are_read_exactly() {
    let long = "x".repeat(40_000);
    let tool = Arc::new(ProcessTool::new());
    let env = Env::new(vec![
        script_round("call-1", &["one", "two", "x*40000"]),
        text_round("done"),
    ])
    .with_tool(Arc::clone(&tool) as Arc<dyn agent::Tool>);
    let (runtime, session_id, _second) = two_sessions(&env).await;
    enqueue(&runtime, session_id, "run them").await;
    wait_for("three pending approvals", || async {
        match status(&runtime, session_id).await {
            SessionStatus::AwaitingApproval(_, count) if count.get() == 3 => Some(()),
            _ => None,
        }
    })
    .await;

    let mut rows = Vec::new();
    let mut before = None;
    loop {
        let page = runtime
            .approval_page(session_id, ApprovalListing::Pending, before, 2)
            .await
            .expect("page");
        assert!(page.len() <= 2);
        let Some(last) = page.last() else { break };
        before = Some(last.approval.requested_seq);
        rows.extend(page);
    }
    assert_eq!(rows.len(), 3);
    assert!(rows.is_sorted_by(|newer, older| {
        newer.approval.requested_seq > older.approval.requested_seq
    }));
    let oldest = &rows.last().expect("three rows").approval;
    assert_eq!(awaiting(&runtime, session_id).await, oldest.approval_id);

    let exact = format!("{{\"command\":\"{long}\"}}");
    let row = rows
        .iter()
        .find(|row| row.approval.args.is_some())
        .expect("a blob-backed request");
    let id = row.approval.approval_id;
    assert_eq!(row.approval.args_size, exact.len() as u64);
    let mut read = Vec::new();
    while read.len() < exact.len() {
        let part = runtime
            .read_approval_args(session_id, id, read.len() as u64, 30_000)
            .await
            .expect("range");
        assert_eq!(part.digest, row.approval.args_digest);
        assert_eq!(part.total_size, exact.len() as u64);
        read.extend(part.data);
    }
    assert_eq!(read, exact.as_bytes());
    let inline = runtime
        .read_approval_args(session_id, oldest.approval_id, 2, 7)
        .await
        .expect("inline range");
    assert_eq!(inline.data, b"command");

    for (id, offset, len) in [
        (id, 0, 0),
        (id, 0, 48 * 1024 + 1),
        (id, exact.len() as u64 + 1, 1),
        (id, u64::MAX, 1),
    ] {
        let error = runtime
            .read_approval_args(session_id, id, offset, len)
            .await
            .expect_err("invalid range");
        assert_eq!(error.kind(), ErrorKind::Invalid { field: "range" });
    }
    let missing = ApprovalId::random().expect("entropy");
    let error = runtime
        .read_approval_args(session_id, missing, 0, 1)
        .await
        .expect_err("unknown approval");
    assert!(matches!(
        error.kind(),
        ErrorKind::SessionStore {
            kind: session::ErrorKind::NotFound { .. }
        }
    ));

    for row in &rows {
        approve(&runtime, session_id, row.approval.approval_id).await;
    }
    idle_after_turn(&runtime, session_id).await;
    assert_eq!(tool.invoked.load(std::sync::atomic::Ordering::SeqCst), 3);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn more_sessions_wait_for_approval_than_may_execute_while_another_works() {
    let tool = Arc::new(ProcessTool::new());
    let titles = ["one", "two", "three", "four"];
    // The last round repeats for every later request.
    let rounds = titles.into_iter().map(tool_round);
    let env = Env::new(rounds.chain([text_round("done")]).collect())
        .with_tool(Arc::clone(&tool) as Arc<dyn agent::Tool>);
    let runtime = env
        .try_start(config(|parts| {
            parts.max_executing_sessions = 2;
        }))
        .await
        .expect("start runtime");
    let project = register(&runtime, &env).await;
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
    let mut waiting = Vec::new();
    for title in titles {
        let session = titled(&runtime, &project, profile, title).await;
        enqueue(&runtime, session, "run the tests").await;
        waiting.push((session, awaiting(&runtime, session).await));
    }
    let working = titled(&runtime, &project, profile, "five").await;
    enqueue(&runtime, working, "hello").await;
    idle_after_turn(&runtime, working).await;

    for (session, approval) in waiting {
        approve(&runtime, session, approval).await;
        idle_after_turn(&runtime, session).await;
    }
    assert_eq!(tool.invoked.load(std::sync::atomic::Ordering::SeqCst), 4);
    shutdown(runtime).await;
}
