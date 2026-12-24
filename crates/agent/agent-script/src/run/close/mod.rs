//! The end of a run and of its children.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::CancelReason;
use futures_util::StreamExt;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, timeout_at},
};

use super::{
    Finished, Run, Settled, Stop,
    files::{ENDED, Filing, is_file_call},
    forms,
};
use crate::effects::{CallKind, Intent};

/// What became of the call that was being admitted.
enum Last {
    /// An effect that never started.
    Effect(u64, String),
    /// The write of a file; the text says so if it did not happen.
    Write(Option<String>),
    Other,
}

impl<'a, R, W> Run<'a, R, W>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    /// Closes admission, waits for the children and returns the result.
    ///
    /// Dropping the future leaves the cancelled children to the engine.
    pub(crate) async fn close(mut self, stop: Stop) -> Finished {
        self.children.cancel(match stop {
            Stop::Complete => CancelReason::ScriptEnded,
            Stop::Cancelled => CancelReason::ParentAbort,
            Stop::Refused(_) => CancelReason::ParentAbort,
            _ => CancelReason::ScriptFailed,
        });
        let submitting = self.submitting.take();
        let writing = match self.filing.take() {
            Some(Filing::Write(writing)) => Some(writing),
            _ => None,
        };
        // Until its end is known, a write that left the queue may have happened.
        let mut unwritten = self.unwritten.take().or_else(|| {
            let writing = writing.as_ref()?;
            let is_waiting = |intent: &Intent| intent.call_id == writing.call_id();
            match self.ready.remove(&writing.call_id()) {
                Some(ready) => writing.failed(&ready),
                None if self.intents.queued().any(is_waiting) => Some(writing.dropped(ENDED)),
                None => Some(writing.uncertain()),
            }
        });
        let children = &mut self.children;
        let last = async {
            // An admission in progress may already have made a durable child.
            let Some(submitting) = submitting else {
                return Last::Other;
            };
            let (intent, admitted) = submitting.await;
            let write = writing
                .as_ref()
                .filter(|writing| writing.call_id() == intent.call_id);
            if let Ok(ticket) = admitted {
                children.admit(intent.kind);
                let outcome = ticket.outcome().await;
                write.map_or(Last::Other, |write| Last::Write(write.cut(&outcome)))
            } else if let Some(write) = write {
                Last::Write(Some(write.dropped(ENDED)))
            } else if intent.kind == CallKind::Effect {
                Last::Effect(intent.call_id, intent.name)
            } else {
                Last::Other
            }
        };
        let (open, finished) = (&mut self.open, &mut self.kept);
        let rest = async {
            let mut write = None;
            while let Some(Settled { write: end, result }) = open.next().await {
                write = end.or(write);
                if let Some(kept) = result.ok().and_then(|ready| ready.kept) {
                    finished.add(kept);
                }
            }
            write
        };
        // Children that do not close in time stay with the engine.
        let limit = Instant::now() + self.limits.drain;
        let drained = timeout_at(limit, async { tokio::join!(last, rest) }).await;
        let mut refused = None;
        if let Ok((last, write)) = drained {
            let write = match last {
                Last::Effect(call_id, name) => {
                    refused = Some((call_id, name));
                    write
                }
                Last::Write(end) => Some(end),
                Last::Other => write,
            };
            unwritten = write.unwrap_or(unwritten);
        }
        let mut unstarted = self
            .intents
            .unstarted_effects()
            .filter(|intent| !is_file_call(intent.call_id))
            .map(|intent| (intent.call_id, intent.name.clone()))
            .chain(refused)
            .collect::<Vec<_>>();
        unstarted.sort_unstable();
        let raised = match &stop {
            Stop::Raised(diagnostic) => Some(diagnostic.as_str()),
            _ => None,
        };
        let kept = self.kept.lines(&stop);
        let unclear = self.kept.unclear(&stop, self.context.source().as_str());
        Finished {
            forms: forms::describe(self.context, unclear, limit).await,
            failures: self.failures.line(raised),
            kept,
            recalled: self.recalls.lines(),
            stop,
            output: self.printed || self.value,
            undelivered: self.children.undelivered(),
            unconsumed_reads: self.children.unconsumed_reads(),
            cuts: self.cuts,
            unwritten,
            unstarted: unstarted.into_iter().map(|(_, name)| name).collect(),
        }
    }
}
