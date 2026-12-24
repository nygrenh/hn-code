//! `RespondPlan`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{Kind, ServerBody, WireError};

use super::failed;
use crate::{
    conn::Conn,
    wire::{inbound, outbound},
};

pub(super) async fn respond(
    conn: &Conn,
    body: &protocol::RespondPlan,
) -> Result<ServerBody, WireError> {
    let request = inbound::respond_plan(body, conn.queue_actor())?;
    let responded = conn
        .shared
        .runtime
        .respond_plan(body.session_id, request)
        .await
        .map_err(failed(conn, Kind::RESPOND_PLAN))?;
    Ok(ServerBody::PlanResponded(outbound::plan_responded(
        &responded,
    )))
}
