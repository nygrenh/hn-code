//! Reads of recorded calls and their output, for calls on the running turn's ancestry only.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{
    BranchReads, ByteRange, CallQuery, CallRow, KeptResult, OutputHandle, RangeRead,
    re_exports::BoxFuture,
};
use session::{ToolCallRecord, re_exports::TurnId};
use tokio::{sync::oneshot, time::timeout};

use super::{
    super::{ChildMessage, ChildRequest},
    Resources, rejected,
};

mod result;
mod rows;

impl BranchReads for Resources {
    fn read_range(
        &self,
        handle: OutputHandle,
        range: ByteRange,
    ) -> BoxFuture<'_, Result<RangeRead, agent::Error>> {
        Box::pin(async move {
            let row = self.ended(handle).await?;
            let capture = rows::capture(&row).ok_or_else(no_output)?;
            let len = usize::try_from(range.len()).unwrap_or(usize::MAX);
            if let Some(blob) = row.output {
                let read = self.blobs.read_range(&blob, range.offset(), len);
                let bytes = timeout(self.deadline, read)
                    .await
                    .map_err(|_elapsed| timed_out())?
                    .map_err(unreadable)?
                    .ok_or_else(rejected)?;
                return Ok(RangeRead::new(bytes, blob.size).with_capture(capture));
            }
            let inline = row.capture.and_then(|capture| capture.inline);
            let bytes = inline
                .as_ref()
                .map_or(&[][..], |text| text.as_str().as_bytes());
            let start = usize::try_from(range.offset())
                .unwrap_or(usize::MAX)
                .min(bytes.len());
            let end = start.saturating_add(len).min(bytes.len());
            let part = bytes.get(start..end).unwrap_or_default().to_vec();
            Ok(RangeRead::new(part, bytes.len() as u64).with_capture(capture))
        })
    }

    fn find_calls(&self, query: CallQuery) -> BoxFuture<'_, Result<Vec<CallRow>, agent::Error>> {
        Box::pin(self.find(query))
    }

    fn read_result(&self, handle: OutputHandle) -> BoxFuture<'_, Result<KeptResult, agent::Error>> {
        Box::pin(async move {
            let row = self.ended(handle).await?;
            Ok(KeptResult {
                capture: rows::capture(&row),
                summary: row
                    .summary
                    .map_or_else(String::new, |text| text.as_str().to_owned()),
                result: match row.result {
                    Some(stored) => Some(self.structure(stored).await?),
                    None => None,
                },
            })
        })
    }
}

impl Resources {
    /// Reads the row of an ended call of this branch, or says why there is none.
    async fn ended(&self, handle: OutputHandle) -> Result<ToolCallRecord, agent::Error> {
        let row = timeout(self.deadline, self.db.tool_call(handle.call_id()))
            .await
            .map_err(|_elapsed| timed_out())?
            .map_err(unreadable)?
            .ok_or_else(|| refused("no call of this conversation has this id"))?;
        if !self.may_read(&row).await? {
            return Err(refused(
                "that call belongs to another branch of this session",
            ));
        }
        if row.completed_seq.is_none() {
            return Err(refused("that call has not ended"));
        }
        Ok(row)
    }

    async fn may_read(&self, row: &ToolCallRecord) -> Result<bool, agent::Error> {
        if row.turn_id == self.turn && row.origin.parent() == Some(self.parent) {
            return Ok(true);
        }
        self.may_read_turn(row.turn_id).await
    }

    async fn may_read_turn(&self, turn: TurnId) -> Result<bool, agent::Error> {
        timeout(self.deadline, self.on_ancestry(turn))
            .await
            .map_err(|_elapsed| timed_out())?
    }

    async fn on_ancestry(&self, turn: TurnId) -> Result<bool, agent::Error> {
        let (reply, answer) = oneshot::channel();
        let message = ChildMessage {
            turn: self.turn,
            request: ChildRequest::OnAncestry(turn, reply),
        };
        self.requests
            .send(message)
            .await
            .map_err(|_closed| stopped())?;
        answer
            .await
            .map_err(|_dropped| stopped())?
            .map_err(unreadable)
    }
}

fn unreadable(source: impl std::error::Error + Send + Sync + 'static) -> agent::Error {
    agent::Error::new_with_source(
        agent::ErrorKind::Blobs,
        "stored output could not be read",
        Some(Box::new(source)),
    )
}

fn no_output() -> agent::Error {
    refused("the call recorded no output")
}

fn refused(message: &'static str) -> agent::Error {
    agent::Error::new(agent::ErrorKind::InvalidRequest, message)
}

fn lost(source: impl std::error::Error + Send + Sync + 'static) -> agent::Error {
    agent::Error::new_with_source(
        agent::ErrorKind::Blobs,
        "the stored result of this call is missing or damaged",
        Some(Box::new(source)),
    )
}

fn timed_out() -> agent::Error {
    agent::Error::new(agent::ErrorKind::Blobs, "stored output read timed out")
}

fn stopped() -> agent::Error {
    agent::Error::new(agent::ErrorKind::Blobs, "session actor stopped")
}
