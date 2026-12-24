//! The read behind one approval card: its stored diff, or its exact arguments.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::{
    ApprovalView, BlobText, BlobTextStep, ContentView, DiffSummaryView, IntentReply, Q, ToolArgsOf,
    ToolArgsText, ToolCallView,
};

/// What is being read.
#[derive(Debug)]
pub(crate) enum Reader {
    Args(Box<ToolArgsText>),
    Diff(Box<BlobText>, DiffSummaryView),
}

impl Reader {
    /// The arguments of `call`; `None` when the card already holds them.
    pub(super) fn args(
        session: Q<SessionId>,
        call: &ToolCallView,
        approval: &ApprovalView,
        chunk: u32,
    ) -> Option<Result<(Self, BlobTextStep), client_state::Error>> {
        if !matches!(call.args, ContentView::Blob { .. }) {
            return None;
        }
        let start = || {
            let mut reader = ToolArgsText::new(
                session,
                ToolArgsOf::Approval(approval.id),
                approval.args_digest,
                approval.args_size,
                chunk,
            )?;
            let step = reader.start()?;
            Ok((Self::Args(Box::new(reader)), step))
        };
        Some(start())
    }

    pub(super) fn diff(
        session: Q<SessionId>,
        diff: &DiffSummaryView,
        chunk: u32,
    ) -> Result<(Self, BlobTextStep), client_state::Error> {
        let mut reader = BlobText::new(session, diff.blob.clone(), chunk)?;
        let step = reader.start()?;
        Ok((Self::Diff(Box::new(reader), diff.clone()), step))
    }

    /// Takes the range `reply` holds; `None` when it is not the one asked for.
    pub(super) fn push(&mut self, reply: &IntentReply) -> Option<BlobTextStep> {
        match (self, reply) {
            (Self::Args(reader), IntentReply::ToolArgs(range)) => reader.push(range.clone()).ok(),
            (Self::Diff(reader, _), IntentReply::BlobChunk(chunk)) => {
                reader.push(chunk.clone()).ok()
            }
            _ => None,
        }
    }
}
