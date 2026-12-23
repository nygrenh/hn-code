//! Reads the exact arguments of the approval on screen when its card holds only a preview.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::re_exports::ApprovalId;
use client_state::view::{
    BlobTextStep, ContentView, IntentId, Q, ReadRequest, ToolArgsOf, ToolArgsText, ToolArgsView,
    ToolCallView,
};

/// The read for one approval; at most one runs at a time.
#[derive(Debug)]
pub(crate) struct ArgsRead {
    approval: ApprovalId,
    state: ReadState,
}

#[derive(Debug)]
enum ReadState {
    Reading {
        intent: Option<IntentId>,
        reader: Box<ToolArgsText>,
    },
    Done(String),
    Failed,
}

/// What the prompt can show of the arguments.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Known<'a> {
    Exact(&'a str),
    Reading,
    Unavailable,
}

impl ArgsRead {
    /// Starts reading the arguments of `call`; `None` when they are inline or it has no approval.
    pub(crate) fn start(
        session: Q<client_state::re_exports::SessionId>,
        call: &ToolCallView,
        chunk: Option<u32>,
    ) -> Option<(Self, Option<ReadRequest>)> {
        let ContentView::Blob { .. } = &call.args else {
            return None;
        };
        let approval = call.approval.as_ref()?;
        let failed = Self {
            approval: approval.id,
            state: ReadState::Failed,
        };
        let step = chunk.and_then(|chunk| {
            let mut reader = ToolArgsText::new(
                session,
                ToolArgsOf::Approval(approval.id),
                approval.args_digest,
                approval.args_size,
                chunk,
            )
            .ok()?;
            let step = reader.start().ok()?;
            Some((reader, step))
        });
        Some(match step {
            Some((reader, step)) => {
                let mut read = Self {
                    approval: approval.id,
                    state: ReadState::Reading {
                        intent: None,
                        reader: Box::new(reader),
                    },
                };
                let next = read.step(step);
                (read, next)
            }
            None => (failed, None),
        })
    }

    pub(crate) const fn approval(&self) -> ApprovalId {
        self.approval
    }

    /// Whether `id` is the read this waits for.
    pub(crate) fn waits_for(&self, id: IntentId) -> bool {
        matches!(&self.state, ReadState::Reading { intent, .. } if *intent == Some(id))
    }

    /// Records the read sent for the last step; `None` fails it.
    pub(crate) fn sent(&mut self, id: Option<IntentId>) {
        match (&mut self.state, id) {
            (ReadState::Reading { intent, .. }, Some(id)) => *intent = Some(id),
            (ReadState::Reading { .. }, None) => self.state = ReadState::Failed,
            (ReadState::Done(_) | ReadState::Failed, _) => {}
        }
    }

    /// Takes a verified range; returns the next read.
    pub(crate) fn push(&mut self, range: ToolArgsView) -> Option<ReadRequest> {
        let ReadState::Reading { reader, .. } = &mut self.state else {
            return None;
        };
        match reader.push(range) {
            Ok(step) => self.step(step),
            Err(_) => {
                self.state = ReadState::Failed;
                None
            }
        }
    }

    pub(crate) fn fail(&mut self) {
        self.state = ReadState::Failed;
    }

    pub(crate) const fn failed(&self) -> bool {
        matches!(self.state, ReadState::Failed)
    }

    pub(crate) fn known(&self) -> Known<'_> {
        match &self.state {
            ReadState::Reading { .. } => Known::Reading,
            ReadState::Done(text) => Known::Exact(text),
            ReadState::Failed => Known::Unavailable,
        }
    }

    fn step(&mut self, step: BlobTextStep) -> Option<ReadRequest> {
        match step {
            BlobTextStep::Read(read) => Some(read),
            BlobTextStep::Done(text) => {
                self.state = ReadState::Done(text);
                None
            }
        }
    }
}
