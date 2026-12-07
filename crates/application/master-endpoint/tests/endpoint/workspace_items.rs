//! `EnqueueExecute`, `EnqueueCommit` and `EnqueueApply` over the wire, with live output
//! deltas keyed by the item id, and the attempts and retries `GetWorkItem` reports.

use event_records::{EventBody, WorkspaceOutcome};
use id_base::{ItemId, SessionId};
use protocol::{
    ApplyItem, ApplyTarget, AttemptState, ClientBody, CommitItem, DeltaMode, EnqueueApply,
    EnqueueCommit, EnqueueExecute, EnqueueRetry, ErrorCode, ExecuteItem, GetWorkItem, ServerBody,
    SubId, WireCodec, WorkItemDetail,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded},
    key, session,
    streaming::{body, subscribe, subscribed},
};

const SUB: SubId = SubId(3);

fn execute(session: SessionId, argv: &[&str]) -> ClientBody {
    ClientBody::EnqueueExecute(EnqueueExecute {
        session_id: session,
        idempotency_key: key(),
        item: ExecuteItem {
            argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
            cwd: String::new(),
            timeout_s: 60,
        },
    })
}

async fn enqueued(client: &mut Client, request: ClientBody) -> id_base::ItemId {
    match client.request(request).await {
        ServerBody::Enqueued(enqueued) => {
            assert_eq!(enqueued.item.lane.kind, protocol::LaneKind::WORKSPACE);
            enqueued.item.item_id
        }
        other => panic!("not enqueued: {other:?}"),
    }
}

/// Waits for `WorkspaceActionFinished` of `item` and returns its outcome.
async fn finished(client: &mut Client, item: id_base::ItemId) -> WorkspaceOutcome {
    loop {
        if let ServerBody::SessionEvents(batch) = client.push(SUB).await {
            for event in batch.events {
                if let EventBody::WorkspaceActionFinished(finished) = body(&event)
                    && finished.item_id == item
                {
                    return finished.outcome;
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn execute_commit_and_apply_run_in_the_workspace_lane_with_output_deltas() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        subscribed(&mut client, SUB, subscribe(session, None, DeltaMode::On)).await;

        let item = enqueued(&mut client, execute(session, &["make", "test"])).await;
        let output = loop {
            match client.push(SUB).await {
                ServerBody::ToolOutputDelta(delta) => break delta,
                ServerBody::SessionEvents(_)
                | ServerBody::Live(_)
                | ServerBody::SessionStatusPush(_) => {}
                other => panic!("unexpected frame: {other:?}"),
            }
        };
        assert_eq!(output.tool_call_id.into_bytes(), item.into_bytes());
        assert_eq!(output.stream, protocol::OutputStream::STDOUT);
        assert_eq!(output.offset, 0);
        assert_eq!(output.data.as_slice(), b"built\n");
        assert_eq!(
            finished(&mut client, item).await,
            WorkspaceOutcome::Succeeded
        );

        let commit = enqueued(
            &mut client,
            ClientBody::EnqueueCommit(EnqueueCommit {
                session_id: session,
                idempotency_key: key(),
                item: CommitItem {
                    message: String::from("save work"),
                },
            }),
        )
        .await;
        assert_eq!(
            finished(&mut client, commit).await,
            WorkspaceOutcome::Succeeded
        );
        let apply = enqueued(
            &mut client,
            ClientBody::EnqueueApply(EnqueueApply {
                session_id: session,
                idempotency_key: key(),
                item: ApplyItem {
                    target: ApplyTarget::DefaultBranch,
                },
            }),
        )
        .await;
        assert_eq!(
            finished(&mut client, apply).await,
            WorkspaceOutcome::Succeeded
        );
        assert_eq!(
            master
                .workspace
                .prepares
                .load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the worktree is prepared once"
        );
        let detail = match client
            .request(ClientBody::GetSession(protocol::GetSession {
                session_id: session,
            }))
            .await
        {
            ServerBody::SessionDetail(detail) => detail,
            other => panic!("no detail: {other:?}"),
        };
        let worktree = detail.worktree.expect("the worktree is reported");
        assert!(worktree.branch.starts_with("hn-code/"));
        assert!(!worktree.base_revision.is_empty());
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_workspace_items_are_invalid_requests() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        let mut escape = execute(session, &["true"]);
        if let ClientBody::EnqueueExecute(body) = &mut escape {
            body.item.cwd = String::from("../outside");
        }
        assert_eq!(
            error(client.request(escape).await).code,
            ErrorCode::INVALID_REQUEST
        );
        let bad_branch = ClientBody::EnqueueApply(EnqueueApply {
            session_id: session,
            idempotency_key: key(),
            item: ApplyItem {
                target: ApplyTarget::Branch(String::from("--force")),
            },
        });
        assert_eq!(
            error(client.request(bad_branch).await).code,
            ErrorCode::INVALID_REQUEST
        );
        master.stop().await;
    })
    .await;
}

async fn detail(client: &mut Client, session: SessionId, item: ItemId) -> WorkItemDetail {
    match client
        .request(ClientBody::GetWorkItem(GetWorkItem {
            session_id: session,
            item_id: item,
        }))
        .await
    {
        ServerBody::WorkItemDetail(detail) => detail,
        other => panic!("no detail: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retried_item_reports_its_attempts_and_linked_retries() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        subscribed(&mut client, SUB, subscribe(session, None, DeltaMode::Off)).await;

        let failed = enqueued(&mut client, execute(session, &["false"])).await;
        assert_eq!(
            finished(&mut client, failed).await,
            WorkspaceOutcome::Failed
        );
        let before = detail(&mut client, session, failed).await;
        assert!(before.linked.is_empty(), "nothing retries it yet");
        assert!(!before.attempts.is_empty(), "the action ran");

        let retry = match client
            .request(ClientBody::EnqueueRetry(EnqueueRetry {
                session_id: session,
                idempotency_key: key(),
                item_id: failed,
                overrides: None,
            }))
            .await
        {
            ServerBody::Enqueued(enqueued) => enqueued.item.item_id,
            other => panic!("not retried: {other:?}"),
        };
        assert_eq!(finished(&mut client, retry).await, WorkspaceOutcome::Failed);

        let original = detail(&mut client, session, failed).await;
        assert_eq!(original.linked, vec![retry]);
        assert_eq!(
            original.attempts, before.attempts,
            "a retry is its own item"
        );
        for (index, attempt) in original.attempts.iter().enumerate() {
            assert_eq!(usize::from(attempt.attempt), index + 1);
            assert_eq!(attempt.state, AttemptState::FINISHED);
            let end = attempt.finished_at_ms.expect("finished");
            assert!(end.0 >= attempt.started_at_ms.0);
        }
        let retried = detail(&mut client, session, retry).await;
        assert_eq!(retried.item.retry_of, Some(failed));
        assert!(retried.linked.is_empty());
        assert_eq!(retried.attempts.len(), 1, "one workspace action");
        assert_eq!(retried.attempts[0].attempt, 1);
        master.stop().await;
    })
    .await;
}
