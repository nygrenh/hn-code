//! Reads what the approval on screen is about: its stored diff, or the exact arguments
//! when its card holds only a preview.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use client_present::ProposedChange;
use client_state::re_exports::{ApprovalId, SessionId};
use client_state::view::{
    BlobText, BlobTextStep, ContentView, DiffSummaryView, IntentId, IntentReply, IntentStatus, Q,
    ReadRequest, ToolArgsOf, ToolArgsText, ToolCallView,
};
use tui_inline::ChangeState;

/// Lines of a diff the prompt can scroll through.
const MAX_DIFF_LINES: usize = 5_000;

/// The read for one approval; at most one runs at a time.
#[derive(Debug)]
pub(crate) struct ArgsRead {
    approval: ApprovalId,
    /// The proposed change; `None` for a call without a stored diff.
    change: Option<ChangeState>,
    /// Reads the arguments if the diff cannot be read; `None` when they are inline.
    fallback: Option<Box<ToolArgsText>>,
    state: ReadState,
}

#[derive(Debug)]
enum ReadState {
    Reading {
        intent: Option<IntentId>,
        reader: Reader,
    },
    Done(String),
    Failed,
    /// The arguments are not needed: the diff is shown, or they are inline.
    Skipped,
}

#[derive(Debug)]
enum Reader {
    Args(Box<ToolArgsText>),
    Diff(Box<BlobText>, DiffSummaryView),
}

/// What the prompt can show of the arguments.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Known<'a> {
    Exact(&'a str),
    Reading,
    Unavailable,
}

impl ArgsRead {
    /// Starts reading for `call`; `None` when it has no approval, or its arguments are
    /// inline and it proposes no change.
    pub(crate) fn start(
        session: Q<SessionId>,
        call: &ToolCallView,
        chunk: Option<u32>,
    ) -> Option<(Self, Option<ReadRequest>)> {
        let approval = call.approval.as_ref()?;
        let long = matches!(call.args, ContentView::Blob { .. });
        let args = chunk.filter(|_| long).and_then(|chunk| {
            let of = ToolArgsOf::Approval(approval.id);
            let (digest, size) = (approval.args_digest, approval.args_size);
            let reader = ToolArgsText::new(session, of, digest, size, chunk).ok()?;
            Some(Box::new(reader))
        });
        let mut read = Self {
            approval: approval.id,
            change: approval
                .proposed_diff
                .is_some()
                .then_some(ChangeState::Reading),
            fallback: args,
            state: if long {
                ReadState::Failed
            } else {
                ReadState::Skipped
            },
        };
        let Some(diff) = &approval.proposed_diff else {
            if !long {
                return None;
            }
            let next = read.start_args();
            return Some((read, next));
        };
        let step = chunk.and_then(|chunk| {
            let mut reader = BlobText::new(session, diff.blob.clone(), chunk).ok()?;
            let step = reader.start().ok()?;
            Some((Reader::Diff(Box::new(reader), diff.clone()), step))
        });
        let next = match step {
            Some((reader, step)) => read.step(reader, step),
            None => read.without_diff(),
        };
        Some((read, next))
    }

    pub(crate) const fn approval(&self) -> ApprovalId {
        self.approval
    }

    /// The proposed change as far as it is read.
    pub(crate) const fn change(&self) -> Option<&ChangeState> {
        self.change.as_ref()
    }

    /// Whether `id` is the read this waits for.
    pub(crate) fn waits_for(&self, id: IntentId) -> bool {
        matches!(&self.state, ReadState::Reading { intent, .. } if *intent == Some(id))
    }

    /// Records the read sent for the last step.
    pub(crate) const fn sent(&mut self, id: IntentId) {
        if let ReadState::Reading { intent, .. } = &mut self.state {
            *intent = Some(id);
        }
    }

    /// Takes the reply to the last read; returns the next one.
    pub(crate) fn push(&mut self, reply: &IntentReply) -> Option<ReadRequest> {
        let state = std::mem::replace(&mut self.state, ReadState::Failed);
        let ReadState::Reading { mut reader, .. } = state else {
            self.state = state;
            return None;
        };
        let step = match (&mut reader, reply) {
            (Reader::Args(args), IntentReply::ToolArgs(range)) => args.push(range.clone()).ok(),
            (Reader::Diff(diff, _), IntentReply::BlobChunk(chunk)) => diff.push(chunk.clone()).ok(),
            _ => None,
        };
        match (step, reader) {
            (Some(step), reader) => self.step(reader, step),
            (None, Reader::Diff(..)) => self.without_diff(),
            (None, Reader::Args(_)) => None,
        }
    }

    /// Gives up on the read in flight; returns the read to try in its place.
    pub(crate) fn fail(&mut self) -> Option<ReadRequest> {
        let diff = matches!(
            &self.state,
            ReadState::Reading {
                reader: Reader::Diff(..),
                ..
            }
        );
        self.state = ReadState::Failed;
        if diff { self.without_diff() } else { None }
    }

    /// Takes what became of the read in flight; returns the next one.
    pub(crate) fn settle(&mut self, status: &IntentStatus) -> Option<ReadRequest> {
        match status {
            IntentStatus::Completed(reply) => self.push(reply),
            IntentStatus::Failed(_) | IntentStatus::Conflict(_) => self.fail(),
            IntentStatus::Queued | IntentStatus::Uncertain => None,
        }
    }

    /// Ends a read whose answer may be among missed events, so that it never waits forever.
    pub(crate) fn missed(&mut self) -> Option<ReadRequest> {
        if matches!(self.state, ReadState::Reading { .. }) {
            self.fail()
        } else {
            None
        }
    }

    /// Whether something could not be read.
    pub(crate) const fn failed(&self) -> bool {
        matches!(self.state, ReadState::Failed)
            || matches!(self.change, Some(ChangeState::Unreadable))
    }

    /// What is known of the arguments; `None` when they were not asked for.
    pub(crate) fn known(&self) -> Option<Known<'_>> {
        match &self.state {
            ReadState::Reading { .. } => Some(Known::Reading),
            ReadState::Done(text) => Some(Known::Exact(text)),
            ReadState::Failed => Some(Known::Unavailable),
            ReadState::Skipped => None,
        }
    }

    /// Shows the arguments in place of the diff, reading them first when they are long.
    fn without_diff(&mut self) -> Option<ReadRequest> {
        self.change = Some(ChangeState::Unreadable);
        self.start_args()
    }

    fn start_args(&mut self) -> Option<ReadRequest> {
        let mut reader = self.fallback.take()?;
        let step = reader.start().ok()?;
        self.step(Reader::Args(reader), step)
    }

    fn step(&mut self, reader: Reader, step: BlobTextStep) -> Option<ReadRequest> {
        let text = match step {
            BlobTextStep::Read(read) => {
                self.state = ReadState::Reading {
                    intent: None,
                    reader,
                };
                return Some(read);
            }
            BlobTextStep::Done(text) => text,
        };
        match reader {
            Reader::Args(_) => {
                self.state = ReadState::Done(text);
                None
            }
            Reader::Diff(_, summary) => {
                let Some(change) = ProposedChange::read(&text, &summary, MAX_DIFF_LINES) else {
                    self.state = ReadState::Failed;
                    return self.without_diff();
                };
                self.change = Some(ChangeState::Ready(Arc::new(change)));
                self.state = ReadState::Skipped;
                None
            }
        }
    }
}
