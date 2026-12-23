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

use super::{Finished, Run, Stop, forms};
use crate::effects::CallKind;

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
        let children = &mut self.children;
        let last = async {
            // An admission in progress may already have made a durable child.
            let (intent, admitted) = submitting?.await;
            if let Ok(ticket) = admitted {
                children.admit(intent.kind);
                ticket.outcome().await;
                None
            } else {
                (intent.kind == CallKind::Effect).then_some((intent.call_id, intent.name))
            }
        };
        let (open, finished) = (&mut self.open, &mut self.kept);
        let rest = async {
            while let Some(outcome) = open.next().await {
                if let Some(kept) = outcome.ok().and_then(|ready| ready.kept) {
                    finished.add(kept);
                }
            }
        };
        // Children that do not close in time stay with the engine.
        let limit = Instant::now() + self.limits.drain;
        let drained = timeout_at(limit, async { tokio::join!(last, rest) }).await;
        let refused = drained.ok().and_then(|(refused, ())| refused);
        let mut unstarted = self
            .intents
            .unstarted_effects()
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
            unstarted: unstarted.into_iter().map(|(_, name)| name).collect(),
        }
    }
}
