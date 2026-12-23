//! `ReadBlob` reference checks, `CancelRequest` for reads and mutations, the in-flight
//! cap, and the error mapping of approval and workspace kinds.

use std::path::PathBuf;

use blobs::{BlobStore, PutExpect};
use blobs_fs::{FileBlobStore, FsLimits};
use event_records::{Content, EventBody};
use id_base::SessionId;
use master_runtime::RuntimeCapacities;
use protocol::{
    BusyScope, CancelRequest, ClientBody, Corr, DeltaMode, ErrorCode, ErrorDetail, GetMasterInfo,
    Kind, PreconditionCurrent, ReadBlob, ServerBody, SubId, WireCodec, WireDigest,
};

use crate::{
    client::{Client, error},
    fixture::{Master, bounded, text_round},
    session,
    streaming::{body, events_until, subscribe, subscribed, turn_finished},
    turn,
};

/// Runs a turn whose reply is stored as a blob; returns its digest.
pub(crate) async fn referenced_blob(
    master: &Master,
    client: &mut Client,
) -> (SessionId, WireDigest) {
    master
        .factory
        .provider
        .push(text_round(&"x".repeat(40 * 1024)));
    let session = session(master, client).await;
    client.request(turn(session, "long")).await;
    subscribed(client, SubId(9), subscribe(session, None, DeltaMode::Off)).await;
    let mut events = Vec::new();
    events_until(client, SubId(9), &mut events, turn_finished).await;
    let blob = events
        .iter()
        .find_map(|event| match body(event) {
            EventBody::BlockCompleted(completed) => match completed.content {
                Content::Blob { blob, .. } => Some(blob),
                Content::Inline(_) => None,
            },
            _ => None,
        })
        .expect("the reply is a blob");
    (session, WireDigest::from_bytes(blob.digest.into_bytes()))
}

pub(crate) fn read(session: SessionId, digest: WireDigest) -> ClientBody {
    ClientBody::ReadBlob(ReadBlob {
        session_id: session,
        digest,
        offset: 0,
        len: 1024,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_blob_stored_but_not_referenced_by_the_session_reads_as_not_found() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, referenced) = referenced_blob(&master, &mut client).await;
        assert!(matches!(
            client.request(read(session, referenced)).await,
            ServerBody::BlobChunk(_)
        ));
        let dir = master.data.join("sessions").join(session.to_string());
        let source: PathBuf = dir.join("stray.txt");
        std::fs::write(&source, b"stored without a reference").unwrap();
        let store = FileBlobStore::new(dir, master.pool.clone(), FsLimits::DEFAULT).unwrap();
        let stray = store
            .put_file(source, PutExpect::up_to(1024))
            .await
            .unwrap();
        let refused = error(
            client
                .request(read(
                    session,
                    WireDigest::from_bytes(stray.digest().into_bytes()),
                ))
                .await,
        );
        assert_eq!(refused.code, ErrorCode::NOT_FOUND);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_ends_a_read_in_flight_but_a_routed_mutation_still_answers() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, digest) = referenced_blob(&master, &mut client).await;
        master.blob_gate.close();
        let held = client.send(read(session, digest), SubId(0)).await;
        client
            .send(
                ClientBody::CancelRequest(CancelRequest { target: held }),
                SubId(0),
            )
            .await;
        let cancelled = error(client.reply(held).await);
        assert_eq!(cancelled.code, ErrorCode::CANCELLED);
        master.blob_gate.open();

        master.factory.provider.push(text_round("ok"));
        let mutation = client.send(turn(session, "again"), SubId(0)).await;
        client
            .send(
                ClientBody::CancelRequest(CancelRequest { target: mutation }),
                SubId(0),
            )
            .await;
        assert!(
            matches!(client.reply(mutation).await, ServerBody::Enqueued(_)),
            "a routed mutation is never cancelled"
        );
        // A cancel for an unknown or finished request is ignored.
        client
            .send(
                ClientBody::CancelRequest(CancelRequest { target: Corr(999) }),
                SubId(0),
            )
            .await;
        let ServerBody::MasterInfo(info) = client
            .request(ClientBody::GetMasterInfo(GetMasterInfo::default()))
            .await
        else {
            panic!("no master info");
        };
        let tools: Vec<_> = info
            .tools
            .iter()
            .map(|tool| (tool.name.as_str(), tool.effects.clone()))
            .collect();
        assert_eq!(
            tools,
            [
                ("run_command", vec![protocol::ToolEffect::RUN_PROCESS]),
                ("run_script", vec![protocol::ToolEffect::DELEGATES]),
            ],
            "native tools, then the script"
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_over_the_in_flight_cap_are_busy_until_one_finishes() {
    bounded(async {
        let master = Master::start_with(|parts| parts.max_inflight = 2).await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, digest) = referenced_blob(&master, &mut client).await;
        master.blob_gate.close();
        let first = client.send(read(session, digest), SubId(0)).await;
        let second = client.send(read(session, digest), SubId(0)).await;
        let over = error(
            client
                .request(ClientBody::GetMasterInfo(GetMasterInfo::default()))
                .await,
        );
        assert_eq!(over.code, ErrorCode::BUSY);
        assert_eq!(
            over.detail().unwrap(),
            Some(ErrorDetail::Busy {
                scope: BusyScope::CONNECTION_INFLIGHT
            })
        );
        assert!(over.retry_after_ms.is_some());
        master.blob_gate.open();
        assert!(matches!(
            client.reply(first).await,
            ServerBody::BlobChunk(_)
        ));
        assert!(matches!(
            client.reply(second).await,
            ServerBody::BlobChunk(_)
        ));
        assert!(matches!(
            client
                .request(ClientBody::GetMasterInfo(GetMasterInfo::default()))
                .await,
            ServerBody::MasterInfo(_)
        ));
        master.stop().await;
    })
    .await;
}

fn capacities() -> RuntimeCapacities {
    RuntimeCapacities {
        max_executing_sessions: 16,
        process_slots: 8,
        max_queue_items: 64,
        max_queue_bytes: 1024,
    }
}

fn session_error(kind: session_runtime::ErrorKind) -> master_runtime::Error {
    master_runtime::Error::new(master_runtime::ErrorKind::Session { kind }, "test")
}

#[test]
fn a_late_approval_answer_maps_to_precondition_failed_approval_resolved() {
    let error = hn_code_master_endpoint::wire_error(
        &session_error(session_runtime::ErrorKind::ApprovalResolved {
            outcome: event_records::ApprovalOutcome::CancelledByStop,
            by: Some(work_queue::Actor::Master),
        }),
        Kind::RESPOND_APPROVAL,
        None,
        capacities(),
    );
    assert_eq!(error.code, ErrorCode::PRECONDITION_FAILED);
    let Some(ErrorDetail::PreconditionFailed { current }) = error.detail().unwrap() else {
        panic!("expected precondition_failed");
    };
    assert_eq!(
        PreconditionCurrent::from_open(&current).unwrap(),
        Some(PreconditionCurrent::ApprovalResolved {
            outcome: protocol::ApprovalState::CANCELLED_BY_STOP,
            by: Some(protocol::WireActor::Master),
        })
    );
}

#[test]
fn workspace_kinds_map_to_busy_and_internal_and_an_unknown_approval_to_not_found() {
    let busy = hn_code_master_endpoint::wire_error(
        &session_error(session_runtime::ErrorKind::WorkspaceBusy),
        Kind::ENQUEUE_EXECUTE,
        None,
        capacities(),
    );
    assert_eq!(busy.code, ErrorCode::BUSY);
    assert!(busy.retry_after_ms.is_some());
    let failed = hn_code_master_endpoint::wire_error(
        &session_error(session_runtime::ErrorKind::Workspace),
        Kind::ENQUEUE_EXECUTE,
        None,
        capacities(),
    );
    assert_eq!(failed.code, ErrorCode::INTERNAL);
    assert_eq!(failed.message, "internal error");
    let missing = hn_code_master_endpoint::wire_error(
        &session_error(session_runtime::ErrorKind::NotFound {
            entity: session_runtime::RuntimeEntity::Approval,
        }),
        Kind::RESPOND_APPROVAL,
        None,
        capacities(),
    );
    assert_eq!(
        missing.detail().unwrap(),
        Some(ErrorDetail::NotFound {
            entity: protocol::NotFoundEntity::APPROVAL
        })
    );
}
