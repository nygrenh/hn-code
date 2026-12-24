//! Drives the VM and answers each of its suspensions.
use crate::prelude::*;

use std::{
    io::{Read, Write},
    time::{Duration, Instant},
};

use frame_protocol::{Catalog, FilesStart, Message, RaisedKind, SafeError};
use monty::{FunctionCall, MontyRun, OsCall, ResolveFutures, RunProgress};
use monty_types::{
    ExcType, ExtFunctionResult, MontyException, MontyObject, MontyUuid, NameLookupResult,
    OsFunctionCall, PrintWriter, ResourceLimits, ResourceTracker,
};

use super::{GLOBALS, PROCESS_MEMORY, VM_MEMORY, files, output::Output, resume, state};
use crate::{shape, sites::CallSites, values, wire::Wire};

const MEMORY: shape::Limits = shape::Limits {
    process: PROCESS_MEMORY,
    script: VM_MEMORY,
};

type Progress = Result<RunProgress, MontyException>;

/// How the VM stopped.
pub(super) enum Ending {
    Complete(MontyObject),
    Raised(MontyException),
    /// The VM used up its compute allowance.
    OutOfTime,
}

/// Counts the script's computing time, which excludes waiting for the master.
#[derive(Clone, Copy)]
struct Clock {
    started: Instant,
    waited: Duration,
    feed: Duration,
}

impl Clock {
    fn expired(self, waited: Duration) -> bool {
        let idle = waited.saturating_sub(self.waited);
        self.started.elapsed().saturating_sub(idle) >= self.feed
    }
}

/// One script run and everything its suspensions need.
pub(super) struct Execution<'a, R, W> {
    pub(super) wire: &'a mut Wire<R, W>,
    pub(super) output: &'a mut Output,
    pub(super) catalog: &'a Catalog,
    pub(super) files: Option<&'a FilesStart>,
    pub(super) source: &'a str,
    pub(super) sites: &'a CallSites,
}

impl<R: Read, W: Write> Execution<'_, R, W> {
    /// Runs to an ending. Classifies a timeout from measured compute, never from its text alone.
    pub(super) fn run(&mut self, run: MontyRun, feed: Duration) -> Result<Ending, Error> {
        let tracker = ResourceTracker::new(
            ResourceLimits::default()
                .max_feed_duration(feed)
                .max_memory(VM_MEMORY)
                .max_recursion_depth(128),
        );
        let clock = Clock {
            started: Instant::now(),
            waited: self.wire.waited(),
            feed,
        };
        let mut progress = run.start(
            inputs(self.catalog, self.files),
            tracker,
            PrintWriter::Callback(&mut self.output.callback(self.wire)),
        );
        loop {
            self.output.flush(self.wire)?;
            if self.output.latched() {
                return Ok(Ending::Raised(exception("script output limit exceeded")));
            }
            progress = match progress {
                Ok(RunProgress::Complete(value)) => return Ok(Ending::Complete(value)),
                Ok(RunProgress::FunctionCall(call)) if call.function_name == shape::HOST => {
                    match self.shape(call, clock) {
                        Some(progress) => progress,
                        None => return Ok(Ending::OutOfTime),
                    }
                }
                Ok(RunProgress::FunctionCall(call)) => self.function(call)?,
                Ok(RunProgress::ResolveFutures(blocked)) => self.blocked(blocked)?,
                Ok(RunProgress::NameLookup(lookup)) => lookup.resume(
                    NameLookupResult::Undefined,
                    PrintWriter::Callback(&mut self.output.callback(self.wire)),
                ),
                Ok(RunProgress::OsCall(call))
                    if self.files.is_some() && files::handles(&call.function_call) =>
                {
                    match self.file(call, clock)? {
                        Some(progress) => progress,
                        None => return Ok(Ending::OutOfTime),
                    }
                }
                Ok(RunProgress::OsCall(call)) => self.os(call),
                Err(error) => {
                    let expired = error.exc_type() == ExcType::TimeoutError
                        && clock.expired(self.wire.waited());
                    return Ok(if expired {
                        Ending::OutOfTime
                    } else {
                        Ending::Raised(error)
                    });
                }
            };
        }
    }

    /// Describes a value here, on the script's computing time; `None` when that ran out.
    fn shape(&mut self, mut call: FunctionCall, clock: Clock) -> Option<Progress> {
        let waited = self.wire.waited();
        let result = shape::answer(&mut call, MEMORY, &mut || clock.expired(waited))?;
        let result = result.map_or_else(ExtFunctionResult::Error, ExtFunctionResult::Return);
        Some(call.resume(
            result,
            PrintWriter::Callback(&mut self.output.callback(self.wire)),
        ))
    }

    fn function(&mut self, call: FunctionCall) -> Result<Progress, Error> {
        if let Some(name) = call.function_name.strip_prefix("tools.")
            && self.catalog.names.iter().any(|entry| entry == name)
        {
            let name = name.to_owned();
            return self.tool(call, name);
        }
        let result = match state::operation(&call.function_name) {
            Some(operation) => match state::invoke(self.wire, operation, &call)? {
                Ok(value) => ExtFunctionResult::Return(values::import(value)),
                Err(error) => ExtFunctionResult::Error(error),
            },
            None => ExtFunctionResult::NotFound(call.function_name.clone()),
        };
        Ok(call.resume(
            result,
            PrintWriter::Callback(&mut self.output.callback(self.wire)),
        ))
    }

    /// Announces a tool call and lets the script run on; its value is only ever a future.
    fn tool(&mut self, call: FunctionCall, name: String) -> Result<Progress, Error> {
        let args = match values::args_json(&call.args) {
            Ok(args) => args,
            Err(error) => {
                return Ok(call.resume(
                    ExtFunctionResult::Error(MontyException::new(
                        ExcType::TypeError,
                        Some(format!("tools.{name}: {error}")),
                    )),
                    PrintWriter::Callback(&mut self.output.callback(self.wire)),
                ));
            }
        };
        let (range, site) = match self.range(&call.position)? {
            Some(range) => (range, self.sites.get(range)),
            None => (SourceRange { start: 0, end: 0 }, CallSite::Unproven),
        };
        self.wire.send(Message::Call {
            call_id: u64::from(call.call_id),
            name,
            args,
            site,
            range,
        })?;
        Ok(call.resume_pending(PrintWriter::Callback(&mut self.output.callback(self.wire))))
    }

    fn blocked(&mut self, blocked: ResolveFutures) -> Result<Progress, Error> {
        let mut call_ids = blocked
            .pending_call_ids()
            .iter()
            .map(|id| u64::from(*id))
            .collect::<Vec<_>>();
        call_ids.sort_unstable();
        let await_range = self
            .range(blocked.position())?
            .unwrap_or(SourceRange { start: 0, end: 0 });
        self.wire.send(Message::Blocked {
            call_ids,
            await_range,
        })?;
        let Message::Results { items } = self.wire.receive()? else {
            return Err(host_err!(Protocol, "missing call results"));
        };
        let mut results = Vec::with_capacity(items.len());
        for item in items {
            let id = u32::try_from(item.call_id)
                .map_err(|error| host_err!(Protocol, "invalid call id", error))?;
            let result = match item.result {
                Ok(value) => ExtFunctionResult::Return(values::import(value)),
                Err(error) => ExtFunctionResult::Error(raised(error)),
            };
            results.push((id, result));
        }
        resume(self.wire)?;
        Ok(blocked.resume(
            results,
            PrintWriter::Callback(&mut self.output.callback(self.wire)),
        ))
    }

    /// Asks the master for a file operation; `None` when the computing time ran out.
    fn file(&mut self, mut call: OsCall, clock: Clock) -> Result<Option<Progress>, Error> {
        let range = self
            .range(&call.position)?
            .unwrap_or(SourceRange { start: 0, end: 0 });
        // Taken out, so that large data is not copied; resuming does not look at it.
        let request = std::mem::replace(&mut call.function_call, OsFunctionCall::GetEnviron);
        let is_late = |waited| clock.expired(waited);
        let result = match files::answer(self.wire, range, request, &is_late)? {
            Ok(value) => ExtFunctionResult::Return(value),
            Err(files::Failed::Raised(error)) => ExtFunctionResult::Error(error),
            Err(files::Failed::OutOfTime) => return Ok(None),
        };
        Ok(Some(call.resume(
            result,
            PrintWriter::Callback(&mut self.output.callback(self.wire)),
        )))
    }

    fn os(&mut self, call: OsCall) -> Progress {
        let print = PrintWriter::Callback(&mut self.output.callback(self.wire));
        match &call.function_call {
            OsFunctionCall::Sleep(delay) | OsFunctionCall::AsyncSleep(delay) if delay.is_zero() => {
                call.resume(MontyObject::none(), print)
            }
            OsFunctionCall::Sleep(_) | OsFunctionCall::AsyncSleep(_) => call.resume(
                ExtFunctionResult::Error(exception(
                    "sleep is unavailable; use bounded tools and return to the model",
                )),
                print,
            ),
            _ => call.resume_with(print, |call| call.no_handler_result()),
        }
    }

    /// Returns a position in the script, or `None` for code from `eval` or a library.
    fn range(&self, position: &monty_types::SourceRange) -> Result<Option<SourceRange>, Error> {
        if position.filename != SCRIPT {
            return Ok(None);
        }
        let lead = u32::try_from(shape::lead(self.source).len()).unwrap_or(u32::MAX);
        let Some(start) = position.start.checked_sub(lead) else {
            return Ok(None);
        };
        SourceRange {
            start,
            end: position.end.saturating_sub(lead),
        }
        .validate_source(self.source)
        .map(Some)
        .map_err(|error| host_err!(Protocol, "invalid source range", error))
    }
}

pub(super) fn exception(message: &str) -> MontyException {
    MontyException::new(ExcType::RuntimeError, Some(message.to_owned()))
}

pub(super) fn raised(error: SafeError) -> MontyException {
    let kind = match error.kind {
        RaisedKind::Runtime => ExcType::RuntimeError,
        RaisedKind::Type => ExcType::TypeError,
        RaisedKind::Value => ExcType::ValueError,
    };
    MontyException::new(kind, Some(error.message))
}

fn inputs(catalog: &Catalog, files: Option<&FilesStart>) -> Vec<MontyObject> {
    let tools = MontyObject::module(
        "tools",
        MontyUuid::from_u128(0x7001),
        catalog.names.iter().map(|name| {
            (
                MontyObject::string(name),
                MontyObject::function(format!("tools.{name}"), None),
            )
        }),
    );
    std::iter::once(tools)
        .chain(
            GLOBALS
                .iter()
                .skip(1)
                .map(|name| MontyObject::function(*name, None)),
        )
        .chain(files.map(|files| MontyObject::path(files.scratch_root.as_str())))
        .collect()
}
