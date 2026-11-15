//! Session work requests: workspace items, approvals and the session detail.
use crate::prelude::*;

use master_runtime::{ApprovalListing, MasterRuntime};
use protocol::{ApprovalFilter, ApprovalList, Kind, ServerBody, WireError};
use session_runtime::EnqueueRequest;

use super::failed;
use crate::{
    conn::Conn,
    wire::{errors::local, inbound, outbound},
};

/// Most approvals one `ApprovalList` carries.
const MAX_APPROVALS: usize = 64;

/// Enqueues a converted `Enqueue*` request and answers `Enqueued`.
pub(super) async fn enqueue(
    conn: &Conn,
    kind: Kind,
    session_id: id_base::SessionId,
    request: EnqueueRequest,
) -> Result<ServerBody, WireError> {
    let enqueued = conn
        .shared
        .runtime
        .enqueue(session_id, request)
        .await
        .map_err(failed(conn, kind))?;
    Ok(ServerBody::Enqueued(protocol::Enqueued {
        item: outbound::work_item(&enqueued.item),
        queue_change_seq: enqueued.queue_change_seq,
        replayed: outbound::replayed(enqueued.replayed),
    }))
}

/// Titles the session from its active leaf; an empty session has nothing to title.
pub(super) async fn generate_title(
    conn: &Conn,
    body: &protocol::EnqueueGenerateTitle,
) -> Result<ServerBody, WireError> {
    let kind = Kind::ENQUEUE_GENERATE_TITLE;
    let readout = conn
        .shared
        .runtime
        .session_readout(body.session_id)
        .await
        .map_err(failed(conn, kind))?;
    let Some(leaf) = readout.active_leaf else {
        return Err(local(
            &protocol::ErrorDetail::NotFound {
                entity: protocol::NotFoundEntity::TURN,
            },
            "the session has no turn to title",
            None,
        ));
    };
    let request = inbound::generate_title(leaf, conn.queue_actor(), body.idempotency_key)?;
    enqueue(conn, kind, body.session_id, request).await
}

pub(super) async fn respond_approval(
    conn: &Conn,
    body: &protocol::RespondApproval,
) -> Result<ServerBody, WireError> {
    let request = crate::wire::inbound::respond_approval(body, conn.queue_actor())?;
    let responded = conn
        .shared
        .runtime
        .respond_approval(body.session_id, request)
        .await
        .map_err(failed(conn, Kind::RESPOND_APPROVAL))?;
    Ok(ServerBody::ApprovalResponded(protocol::ApprovalResponded {
        approval_id: responded.approval,
        outcome: match responded.outcome {
            session_runtime::re_exports::ApprovalOutcome::Denied => {
                protocol::ApprovalOutcome::DENIED
            }
            // Only `approved` and `denied` answer a respond; anything else is approved.
            _ => protocol::ApprovalOutcome::APPROVED,
        },
        by: outbound::queue_actor(responded.by),
        resolved_seq: responded.resolved_seq.get(),
        replayed: outbound::replayed(responded.replayed),
    }))
}

pub(super) async fn list_approvals(
    conn: &Conn,
    body: &protocol::ListApprovals,
) -> Result<ServerBody, WireError> {
    let runtime: &MasterRuntime = &conn.shared.runtime;
    let listing = match body.state {
        ApprovalFilter::Pending => ApprovalListing::Pending,
        ApprovalFilter::Recent => ApprovalListing::Recent,
    };
    let limit = usize::from(body.limit).min(MAX_APPROVALS);
    let listed = runtime
        .list_approvals(body.session_id, listing, limit)
        .await
        .map_err(failed(conn, Kind::LIST_APPROVALS))?;
    let mut list = ApprovalList {
        approvals: listed
            .iter()
            .map(|listed| outbound::approval_summary(listed.session_id, &listed.approval))
            .collect(),
    };
    while !super::fits(conn, ServerBody::ApprovalList(list.clone())) && !list.approvals.is_empty() {
        list.approvals.truncate(list.approvals.len() / 2);
    }
    Ok(ServerBody::ApprovalList(list))
}

pub(super) async fn session_detail(
    conn: &Conn,
    session_id: id_base::SessionId,
) -> Result<ServerBody, WireError> {
    let runtime: &MasterRuntime = &conn.shared.runtime;
    let entry = runtime
        .get_session(session_id)
        .await
        .map_err(failed(conn, Kind::GET_SESSION))?;
    let readout = runtime
        .session_readout(session_id)
        .await
        .map_err(failed(conn, Kind::GET_SESSION))?;
    Ok(ServerBody::SessionDetail(outbound::session_detail(
        &entry, &readout,
    )))
}
