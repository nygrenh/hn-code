//! Reads of recorded calls and their output, for calls on the running turn's ancestry only.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{
    BranchReads, ByteRange, CallPage, OutputHandle, PageCursor, RangeRead, re_exports::BoxFuture,
};
use session::{ToolCallRecord, re_exports::TurnId};
use tokio::{sync::oneshot, time::timeout};

use super::{
    super::{ChildMessage, ChildRequest},
    Resources, rejected,
};

mod pages;

impl BranchReads for Resources {
    fn read_range(
        &self,
        handle: OutputHandle,
        range: ByteRange,
    ) -> BoxFuture<'_, Result<RangeRead, agent::Error>> {
        Box::pin(async move {
            let row = timeout(self.deadline, self.db.tool_call(handle.call_id()))
                .await
                .map_err(|_elapsed| timed_out())?
                .map_err(unreadable)?
                .filter(|row| row.completed_seq.is_some())
                .ok_or_else(rejected)?;
            if !self.may_read(&row).await? {
                return Err(rejected());
            }
            let capture = pages::capture(&row).ok_or_else(no_output)?;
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

    fn read_calls<'a>(
        &'a self,
        parent: OutputHandle,
        cursor: Option<&'a PageCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'a, Result<CallPage, agent::Error>> {
        Box::pin(self.calls_page(parent, cursor, byte_limit))
    }

    fn read_scripts<'a>(
        &'a self,
        turn: TurnId,
        cursor: Option<&'a PageCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'a, Result<CallPage, agent::Error>> {
        Box::pin(self.scripts_page(turn, cursor, byte_limit))
    }
}

impl Resources {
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
    agent::Error::new(
        agent::ErrorKind::InvalidRequest,
        "the call recorded no output",
    )
}

fn timed_out() -> agent::Error {
    agent::Error::new(agent::ErrorKind::Blobs, "stored output read timed out")
}

fn stopped() -> agent::Error {
    agent::Error::new(agent::ErrorKind::Blobs, "session actor stopped")
}
