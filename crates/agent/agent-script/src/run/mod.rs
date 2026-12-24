//! Drives one script from its first frame to its last child.
use crate::prelude::*;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use agent::{OutputWrite, ScriptContext, SubCallTicket, re_exports::BoxFuture};
use frame_protocol::{Message, TerminalStatus};
use futures_util::{StreamExt, stream::FuturesUnordered};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{sleep_until, timeout},
};

use crate::{
    catalog::ScriptCatalog,
    effects::{Intent, Intents},
    wire::Wire,
};
use calls::Ready;
use children::Children;
use clock::ComputeClock;
use cuts::Cuts;
use data::Recalls;
use failures::Failures;
use files::Filing;
pub(crate) use forms::Form;
use kept::KeptCalls;

mod admission;
mod calls;
mod check;
mod children;
mod clock;
mod close;
mod cuts;
mod data;
mod failures;
mod files;
mod forms;
mod kept;

/// Memory all held and queued calls may take.
const MAX_PENDING_BYTES: usize = 32 * 1024 * 1024;
/// Most result bytes answered at once; the script blocks again for the rest.
const MAX_BATCH_BYTES: usize = 16 * 1024 * 1024;
/// Separates the final value from printed text.
const RESULT_HEADER: &str = "Result:\n";
/// A helper that broke the protocol; its claims are not repeated.
const BROKEN: &str = "the script engine sent an invalid request and was stopped";

/// Bounds of one script run.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Bound of greeting the helper, and of handing it one answer.
    pub(crate) startup: Duration,
    /// Bound of compiling and type checking.
    pub(crate) check: Duration,
    /// Computing time of the script.
    pub(crate) compute: Duration,
    /// Extra computing time before the helper is killed.
    pub(crate) grace: Duration,
    /// Bound of waiting for cancelled children to close.
    pub(crate) drain: Duration,
    /// Bound of printed text and the final value.
    pub(crate) output_bytes: u32,
}

/// Why a script ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Stop {
    Complete,
    /// A check or an uncaught exception stopped it; located text.
    Raised(String),
    /// It waits for an effect that can never start.
    Stalled,
    /// A child was refused; no exception handler may see this.
    Refused(String),
    ChildTimedOut(String),
    OutOfTime(String),
    /// A limit was hit or the engine misbehaved.
    Failed(String),
    /// The helper ended; its exit status says why.
    Lost,
    Cancelled,
}

/// Everything known when a script and its children are over.
#[derive(Debug)]
pub(crate) struct Finished {
    pub(crate) stop: Stop,
    /// Whether anything was printed or returned.
    pub(crate) output: bool,
    /// Admitted children whose results the script never got.
    pub(crate) undelivered: u32,
    /// Reads among them.
    pub(crate) unconsumed_reads: u32,
    /// Truncated results the script got.
    pub(crate) cuts: Cuts,
    /// One line on the failed calls the script went on after.
    pub(crate) failures: Option<String>,
    /// Lines that name the calls whose results can be recalled.
    pub(crate) kept: Vec<String>,
    /// Forms of results that the script seems to have misread.
    pub(crate) forms: Vec<Form>,
    /// Lines on recalled results that may be stale.
    pub(crate) recalled: Vec<String>,
    /// Names of effects that never started, in call order.
    pub(crate) unstarted: Vec<String>,
    /// Says that a file was not written because the script ended.
    pub(crate) unwritten: Option<String>,
}

type Submission<'a> = BoxFuture<'a, (Intent, Result<SubCallTicket, agent::Error>)>;
type Outcome<'a> = BoxFuture<'a, Settled>;

/// What the end of a child means.
struct Settled {
    /// Set for the write of a file: why it did not happen, if so.
    write: Option<Option<String>>,
    result: Result<Ready, Stop>,
}

/// One script while it runs.
pub(crate) struct Run<'a, R, W> {
    wire: Wire<R, W>,
    context: &'a ScriptContext<'a>,
    catalog: &'a ScriptCatalog,
    limits: Limits,
    clock: ComputeClock,
    intents: Intents,
    /// The one call being admitted, so children keep the script's order.
    submitting: Option<Submission<'a>>,
    /// Every open child; all are polled together.
    open: FuturesUnordered<Outcome<'a>>,
    ready: BTreeMap<u64, Ready>,
    /// The commands that are being admitted or still run.
    commands: BTreeSet<u64>,
    /// The file request that the script waits for.
    filing: Option<Filing<'a>>,
    /// Says that a file was not written, once that ended the script.
    unwritten: Option<String>,
    /// Whether the script waits for results.
    blocked: bool,
    children: Children<'a>,
    cuts: Cuts,
    failures: Failures,
    kept: KeptCalls,
    recalls: Recalls,
    printed: bool,
    /// Whether the final value began.
    value: bool,
}

impl<'a, R, W> Run<'a, R, W>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    pub(crate) fn new(
        wire: Wire<R, W>,
        context: &'a ScriptContext<'a>,
        catalog: &'a ScriptCatalog,
        limits: Limits,
    ) -> Self {
        Self {
            wire,
            context,
            catalog,
            limits,
            clock: ComputeClock::new(limits.compute, limits.grace),
            intents: Intents::new(MAX_PENDING_BYTES),
            submitting: None,
            open: FuturesUnordered::new(),
            ready: BTreeMap::new(),
            commands: BTreeSet::new(),
            filing: None,
            unwritten: None,
            blocked: false,
            children: Children::new(context.sub_calls()),
            cuts: Cuts::default(),
            failures: Failures::default(),
            kept: KeptCalls::default(),
            recalls: Recalls::default(),
            printed: false,
            value: false,
        }
    }

    /// Checks the script and runs it to an end; children may still be open.
    ///
    /// # Errors
    /// The helper did not start or does not match. No child exists.
    pub(crate) async fn drive(&mut self) -> Result<Stop, Error> {
        let cancellation = self.context.cancellation().clone();
        let checked = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Ok(Stop::Cancelled),
            checked = self.check() => checked.inspect_err(|_error| self.children.abandon())?,
        };
        if let Some(stop) = checked {
            return Ok(stop);
        }
        loop {
            let step = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Ok(Stop::Cancelled),
                step = self.step() => step,
            };
            if let Err(stop) = step {
                return Ok(stop);
            }
        }
    }

    /// Makes one unit of progress; `Err` ends the script.
    async fn step(&mut self) -> Result<(), Stop> {
        if self.blocked && !self.ready.is_empty() {
            self.go_on().await?;
            return self.answer().await;
        }
        if self.write_ended() {
            self.go_on().await?;
        }
        if let Some(answer) = self.written() {
            return self.reply(answer).await;
        }
        if self.submitting.is_none()
            && let Some(intent) = self.intents.pop()
        {
            if intent.name == files::RUN_COMMAND {
                self.commands.insert(intent.call_id);
            }
            self.submitting = Some(self.submission(intent));
        }
        if self.blocked && self.submitting.is_none() && self.open.is_empty() {
            return Err(Stop::Stalled);
        }
        let expiry = self.clock.deadline();
        if self.only_waits(expiry.is_some()) {
            self.context.work().rest();
        }
        tokio::select! {
            biased;
            () = async {
                match expiry {
                    Some(expiry) => sleep_until(expiry).await,
                    None => std::future::pending().await,
                }
            } => Err(Stop::OutOfTime(format!(
                "script used its {} ms of compute time",
                self.limits.compute.as_millis()
            ))),
            (intent, admitted) = async {
                match &mut self.submitting {
                    Some(submission) => submission.await,
                    None => std::future::pending().await,
                }
            } => {
                self.submitting = None;
                self.admitted(&intent, admitted)
            }
            Some(outcome) = self.open.next() => {
                let mut ready = outcome.result.inspect_err(|_stop| {
                    self.unwritten = outcome.write.flatten();
                })?;
                self.commands.remove(&ready.result.call_id);
                if let Some(kept) = ready.kept.take() {
                    self.kept.add(kept);
                }
                self.ready.insert(ready.result.call_id, ready);
                Ok(())
            }
            (request_id, result) = files::answered(&mut self.filing) => {
                self.filing = None;
                self.reply(Message::FileResult { request_id, result }).await
            }
            message = self.wire.receive() => {
                let message = message.map_err(|error| lost(&error))?;
                self.message(message).await
            }
        }
    }

    async fn message(&mut self, message: Message) -> Result<(), Stop> {
        match message {
            Message::Call {
                call_id,
                name,
                args,
                site,
                range,
            } => self.call(call_id, name, args, site, range),
            Message::Blocked { await_range, .. } => {
                self.clock.pause();
                self.blocked = true;
                self.intents.blocked(await_range);
                Ok(())
            }
            Message::State {
                request_id,
                operation,
                key,
                value,
            } => {
                self.clock.pause();
                let result = data::answer(
                    self.context,
                    self.catalog,
                    operation,
                    key,
                    value,
                    &mut self.recalls,
                )
                .await;
                self.reply(Message::StateResult { request_id, result })
                    .await
            }
            Message::File {
                request_id,
                range,
                request,
            } => {
                self.clock.pause();
                self.file(request_id, range, request)
            }
            Message::Print { bytes, final_value } => self.print(&bytes, final_value),
            Message::Terminal { status, diagnostic } => {
                self.clock.pause();
                // A helper that dies between its result and this did not end cleanly.
                let acknowledged = self.wire.send(Message::TerminalAck).await.is_ok();
                let text = diagnostic.unwrap_or_default();
                Err(match status {
                    TerminalStatus::Ok if acknowledged => Stop::Complete,
                    TerminalStatus::Ok => Stop::Lost,
                    TerminalStatus::TimedOut => Stop::OutOfTime(text),
                    _ => Stop::Raised(text),
                })
            }
            _ => Err(broken()),
        }
    }

    /// Gives the blocked script every ready result, up to the batch bound.
    async fn answer(&mut self) -> Result<(), Stop> {
        self.failures.answered();
        let mut items = Vec::new();
        let mut bytes = 0;
        while let Some(entry) = self.ready.first_entry() {
            if !items.is_empty() && bytes + entry.get().bytes > MAX_BATCH_BYTES {
                break;
            }
            let ready = entry.remove();
            bytes += ready.bytes;
            if ready.child {
                self.children.deliver(ready.kind);
            }
            if let Some(cut) = ready.cut {
                self.cuts.add(cut);
            }
            if let Some(failure) = ready.failure {
                self.failures.add(failure);
            }
            items.push(ready.result);
        }
        self.blocked = false;
        self.reply(Message::Results { items }).await
    }

    /// Whether nothing happens before a call ends: the helper is suspended, and the master
    /// neither starts a call nor works on a file.
    fn only_waits(&self, computes: bool) -> bool {
        !computes
            && self.submitting.is_none()
            && !self.open.is_empty()
            && matches!(self.filing, None | Some(Filing::Write(_)))
    }

    /// Waits until the script may work again; a result leaves its queue only then.
    async fn go_on(&mut self) -> Result<(), Stop> {
        let resumed = self.context.work().resume().await;
        resumed.map_err(|error| {
            Stop::Failed(format!("the script could not go on: {}", error.message()))
        })
    }

    /// Answers the suspended helper and lets it compute on.
    async fn reply(&mut self, message: Message) -> Result<(), Stop> {
        let replied = async {
            self.wire.send(message).await?;
            self.wire.send(Message::Resume).await
        };
        match timeout(self.limits.startup, replied).await {
            Ok(Ok(())) => {
                self.clock.start();
                Ok(())
            }
            Ok(Err(error)) => Err(lost(&error)),
            Err(_elapsed) => Err(broken()),
        }
    }

    fn print(&mut self, bytes: &[u8], final_value: bool) -> Result<(), Stop> {
        let text = std::str::from_utf8(bytes)
            .map_err(|error| lost(&script_err!(Protocol, "output is not text", error)))?;
        let output = self.context.output();
        let mut kept = OutputWrite::Accepted;
        if final_value && !self.value {
            self.value = true;
            kept = output.print(RESULT_HEADER);
        }
        self.printed |= !final_value;
        self.kept.printed(text);
        if kept == OutputWrite::Truncated || output.print(text) == OutputWrite::Truncated {
            return Err(Stop::Failed(format!(
                "the script printed more than its {} byte output limit; print less or store a summary",
                self.limits.output_bytes
            )));
        }
        Ok(())
    }
}

fn broken() -> Stop {
    Stop::Failed(BROKEN.to_owned())
}

fn lost(error: &Error) -> Stop {
    if error.kind() == ErrorKind::HelperLost {
        Stop::Lost
    } else {
        tracing::warn!(%error, "script helper broke the protocol");
        broken()
    }
}

#[cfg(test)]
mod tests;
