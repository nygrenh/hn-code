//! Answers to the question which model writes a summary, from wire DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{RespondSummaryChoice, SummaryWriterCode, WireError};
use session::SummaryWriter;
use session_runtime::RespondSummaryChoiceRequest;

use crate::wire::errors::malformed_request;

/// An answer; the acting party comes from the connection.
pub(crate) fn respond_summary_choice(
    body: &RespondSummaryChoice,
    by: work_queue::Actor,
) -> Result<RespondSummaryChoiceRequest, WireError> {
    Ok(RespondSummaryChoiceRequest {
        choice: body.choice_id,
        writer: match body.writer {
            SummaryWriterCode::OLD => SummaryWriter::Old,
            SummaryWriterCode::NEW => SummaryWriter::New,
            _ => return Err(malformed_request("writer")),
        },
        by,
        key: body.idempotency_key,
    })
}
