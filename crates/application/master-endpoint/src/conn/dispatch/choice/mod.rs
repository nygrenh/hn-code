//! `RespondSummaryChoice` and `ReadSummaryChoice`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{Kind, ReadSummaryChoice, RespondSummaryChoice, ServerBody, WireError};

use super::failed;
use crate::{
    conn::Conn,
    wire::{inbound, outbound},
};

pub(super) async fn respond(
    conn: &Conn,
    body: &RespondSummaryChoice,
) -> Result<ServerBody, WireError> {
    let request = inbound::respond_summary_choice(body, conn.queue_actor())?;
    let runtime = &conn.shared.runtime;
    let responded = runtime
        .respond_summary_choice(body.session_id, request)
        .await
        .map_err(failed(conn, Kind::RESPOND_SUMMARY_CHOICE))?;
    Ok(ServerBody::SummaryChoiceResponded(
        outbound::summary_choice_responded(responded),
    ))
}

pub(super) async fn read(conn: &Conn, body: &ReadSummaryChoice) -> Result<ServerBody, WireError> {
    let runtime = &conn.shared.runtime;
    let readout = runtime
        .read_summary_choice(body.session_id, body.choice_id)
        .await
        .map_err(failed(conn, Kind::READ_SUMMARY_CHOICE))?;
    Ok(ServerBody::SummaryChoiceInfo(
        outbound::summary_choice_info(readout),
    ))
}
