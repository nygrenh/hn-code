use crate::prelude::*;

use std::{
    io::{Read, Write},
    process::ExitCode,
    time::Duration,
};

use frame_protocol::{Catalog, Message, SourceRange, TerminalStatus, Value};
use monty::{MontyRun, RunProgress};
use monty_type_checking::{SourceFile, TypeChecker};
use monty_types::{
    CompileOptions, DateTimeSource, ExcType, ExtFunctionResult, MontyException, MontyObject,
    MontyUuid, NameLookupResult, OsFunctionCall, OsPolicy, PrintWriter, ProcessTime, RandomSeed,
    RandomStart, ResourceLimits, ResourceTracker, SleepMode, TypeCheckingConfig,
    TypeCheckingFormat,
};

use crate::{
    admission::AwaitOperands,
    values::{self, Export},
    wire::Wire,
};

mod output;
mod state;

const STACK: usize = 16 * 1024 * 1024;
const PROCESS_MEMORY: usize = 256 * 1024 * 1024;
const VM_MEMORY: usize = 128 * 1024 * 1024;
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;
const MAX_FEED_MS: u32 = 120_000;
const SCRIPT: &str = "script.py";
const STUBS: &str = "tools_stub.pyi";
const GLOBALS: [&str; 6] = [
    "tools",
    "store",
    "load",
    "delete",
    "describe_tool",
    "read_output",
];

pub(crate) fn main() -> ExitCode {
    if let Err(error) = monty_alloc::set_hard_limit(Some(PROCESS_MEMORY)) {
        eprintln!("cannot set helper memory limit: {error}");
        return ExitCode::FAILURE;
    }
    let watch = match crate::parent::ParentWatch::start() {
        Ok(watch) => watch,
        Err(error) => {
            eprintln!("script host: {error}");
            return ExitCode::FAILURE;
        }
    };
    let thread = std::thread::Builder::new()
        .name("script".into())
        .stack_size(STACK)
        .spawn(|| {
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            serve(stdin.lock(), stdout.lock())
        });
    let status = match thread {
        Ok(thread) => match thread.join() {
            Ok(Ok(())) => ExitCode::SUCCESS,
            Ok(Err(error)) if error.kind() == ErrorKind::Aborted => ExitCode::SUCCESS,
            Ok(Err(error)) => {
                eprintln!("script host: {error}");
                ExitCode::FAILURE
            }
            Err(_) => ExitCode::from(101),
        },
        Err(error) => {
            eprintln!("cannot start script thread: {error}");
            ExitCode::FAILURE
        }
    };
    if let Err(error) = watch.finish() {
        eprintln!("script host: {error}");
        return ExitCode::FAILURE;
    }
    status
}

fn serve(reader: impl Read, writer: impl Write) -> Result<(), Error> {
    let mut wire = Wire::connect(reader, writer)?;
    let (source, catalog, max_output_bytes) = wire.run_input()?;
    let prepared = prepare(&source, &catalog);
    let (run, operands) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            return terminal(
                &mut wire,
                TerminalStatus::Error,
                Some(error.to_string()),
                None,
            );
        }
    };
    wire.send(Message::ComputeReady)?;
    let Message::ComputeStart { lease_ms } = wire.receive()? else {
        return Err(host_err!(Protocol, "missing initial compute lease"));
    };
    if lease_ms == 0 || lease_ms > MAX_FEED_MS {
        return Err(host_err!(Protocol, "invalid initial compute lease"));
    }
    let limit = Duration::from_millis(u64::from(lease_ms));
    let mut output = output::Output::new(max_output_bytes as usize);
    let outcome = execute(
        &mut wire,
        run,
        &catalog,
        &source,
        &operands,
        limit,
        &mut output,
    )?;
    output.flush(&mut wire)?;
    if output.latched() {
        return terminal(
            &mut wire,
            TerminalStatus::Error,
            Some("script output limit exceeded".into()),
            None,
        );
    }
    match outcome {
        Ok(value) => {
            let result = Export::new(OUTPUT_LIMIT).value(value.as_ref());
            match result {
                Ok(Value::None) => terminal(&mut wire, TerminalStatus::Ok, None, None),
                Ok(value) => {
                    output.final_value(&mut wire, &value)?;
                    if output.latched() {
                        terminal(
                            &mut wire,
                            TerminalStatus::Error,
                            Some("script output limit exceeded".into()),
                            None,
                        )
                    } else {
                        terminal(&mut wire, TerminalStatus::Ok, None, None)
                    }
                }
                Err(error) => terminal(
                    &mut wire,
                    TerminalStatus::Error,
                    Some(error.to_string()),
                    None,
                ),
            }
        }
        Err(error) => terminal(
            &mut wire,
            TerminalStatus::Error,
            Some(error.to_string()),
            None,
        ),
    }
}

fn prepare(source: &str, catalog: &Catalog) -> Result<(MontyRun, AwaitOperands), Error> {
    if let Err(error) = monty::type_check_nesting_exception(source, SCRIPT, 4096) {
        return Err(host_err!(Check, error.to_string()));
    }
    let run = MontyRun::new(
        source.to_owned(),
        SCRIPT,
        GLOBALS.iter().map(|name| (*name).to_owned()).collect(),
        CompileOptions::default(),
    )
    .map_err(|error| host_err!(Check, error.to_string()))?;
    let mut checker = TypeChecker::default();
    let diagnostic = checker
        .run(
            &SourceFile::new(source, SCRIPT),
            Some(&SourceFile::new(&catalog.stubs, STUBS)),
            TypeCheckingConfig {
                format: TypeCheckingFormat::Concise,
                color: false,
            },
        )
        .map_err(|error| host_err!(Check, format!("type checker failed: {error}")))?;
    if let Some(diagnostic) = diagnostic {
        return Err(host_err!(Check, diagnostic.to_string()));
    }
    let operands = AwaitOperands::parse(source)?;
    Ok((
        run.with_os_policy(OsPolicy {
            datetime: DateTimeSource::Fixed {
                unix_seconds: 1_700_000_000,
                microsecond: 0,
            },
            sleep: SleepMode::CallHost,
            process_time: ProcessTime::Zero,
            random_start: RandomStart::Seed(RandomSeed::Int(0.into())),
            ..OsPolicy::default()
        }),
        operands,
    ))
}

fn inputs(catalog: &Catalog) -> Vec<MontyObject> {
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
        .collect()
}

fn execute<R: Read, W: Write>(
    wire: &mut Wire<R, W>,
    run: MontyRun,
    catalog: &Catalog,
    source: &str,
    operands: &AwaitOperands,
    feed: Duration,
    output: &mut output::Output,
) -> Result<Result<MontyObject, MontyException>, Error> {
    let tracker = ResourceTracker::new(
        ResourceLimits::default()
            .max_feed_duration(feed)
            .max_memory(VM_MEMORY)
            .max_recursion_depth(128),
    );
    let mut progress = run.start(
        inputs(catalog),
        tracker,
        PrintWriter::Callback(&mut output.callback(wire)),
    );
    loop {
        output.flush(wire)?;
        if output.latched() {
            return Ok(Err(exception("script output limit exceeded")));
        }
        let next = match progress {
            Ok(progress) => progress,
            Err(error) => return Ok(Err(error)),
        };
        progress = match next {
            RunProgress::Complete(value) => return Ok(Ok(value)),
            RunProgress::FunctionCall(call) => {
                if let Some(name) = call.function_name.strip_prefix("tools.") {
                    if !catalog.names.iter().any(|entry| entry == name) {
                        let name = call.function_name.clone();
                        call.resume(
                            ExtFunctionResult::NotFound(name),
                            PrintWriter::Callback(&mut output.callback(wire)),
                        )
                    } else {
                        let args = match values::args_json(&call.args) {
                            Ok(args) => args,
                            Err(error) => {
                                return Ok(Err(exception(&error.to_string())));
                            }
                        };
                        let range = SourceRange {
                            start: call.position.start,
                            end: call.position.end,
                        };
                        range
                            .validate_source(source)
                            .map_err(|error| host_err!(Protocol, "invalid call range", error))?;
                        wire.send(Message::Call {
                            call_id: u64::from(call.call_id),
                            name: name.to_owned(),
                            args,
                            eager: false,
                            direct_await: operands.contains(range),
                            range,
                        })?;
                        call.resume_pending(PrintWriter::Callback(&mut output.callback(wire)))
                    }
                } else if let Some(operation) = state::operation(&call.function_name) {
                    match state::invoke(wire, operation, &call)? {
                        Ok(value) => call.resume(
                            values::import(value),
                            PrintWriter::Callback(&mut output.callback(wire)),
                        ),
                        Err(error) => call.resume(
                            ExtFunctionResult::Error(error),
                            PrintWriter::Callback(&mut output.callback(wire)),
                        ),
                    }
                } else {
                    let name = call.function_name.clone();
                    call.resume(
                        ExtFunctionResult::NotFound(name),
                        PrintWriter::Callback(&mut output.callback(wire)),
                    )
                }
            }
            RunProgress::ResolveFutures(blocked) => {
                let mut ids = blocked
                    .pending_call_ids()
                    .iter()
                    .map(|id| u64::from(*id))
                    .collect::<Vec<_>>();
                ids.sort_unstable();
                let range = SourceRange {
                    start: blocked.position().start,
                    end: blocked.position().end,
                };
                range
                    .validate_source(source)
                    .map_err(|error| host_err!(Protocol, "invalid await range", error))?;
                wire.send(Message::Blocked {
                    call_ids: ids,
                    await_range: range,
                })?;
                let Message::Results { items } = wire.receive()? else {
                    return Err(host_err!(Protocol, "missing call results"));
                };
                let mut results = Vec::with_capacity(items.len());
                for item in items {
                    let id = u32::try_from(item.call_id)
                        .map_err(|error| host_err!(Protocol, "invalid call id", error))?;
                    let result = match item.result {
                        Ok(value) => ExtFunctionResult::Return(values::import(value)),
                        Err(error) => ExtFunctionResult::Error(exception(&error.message)),
                    };
                    results.push((id, result));
                }
                resume(wire)?;
                blocked.resume(results, PrintWriter::Callback(&mut output.callback(wire)))
            }
            RunProgress::NameLookup(lookup) => lookup.resume(
                NameLookupResult::Undefined,
                PrintWriter::Callback(&mut output.callback(wire)),
            ),
            RunProgress::OsCall(call) => match &call.function_call {
                OsFunctionCall::Sleep(delay) | OsFunctionCall::AsyncSleep(delay)
                    if delay.is_zero() =>
                {
                    call.resume(
                        MontyObject::none(),
                        PrintWriter::Callback(&mut output.callback(wire)),
                    )
                }
                OsFunctionCall::Sleep(_) | OsFunctionCall::AsyncSleep(_) => call.resume(
                    ExtFunctionResult::Error(exception(
                        "sleep is unavailable; use bounded tools and return to the model",
                    )),
                    PrintWriter::Callback(&mut output.callback(wire)),
                ),
                _ => call.resume_with(PrintWriter::Callback(&mut output.callback(wire)), |call| {
                    call.no_handler_result()
                }),
            },
        };
    }
}

fn terminal<R: Read, W: Write>(
    wire: &mut Wire<R, W>,
    status: TerminalStatus,
    diagnostic: Option<String>,
    result: Option<Value>,
) -> Result<(), Error> {
    let diagnostic = diagnostic.map(|mut text| {
        text.truncate(text.floor_char_boundary(4096));
        text
    });
    wire.send(Message::Terminal {
        status,
        diagnostic,
        result,
    })?;
    match wire.receive()? {
        Message::TerminalAck => Ok(()),
        _ => Err(host_err!(Protocol, "missing terminal acknowledgment")),
    }
}

pub(super) fn resume<R: Read, W: Write>(wire: &mut Wire<R, W>) -> Result<(), Error> {
    match wire.receive()? {
        Message::Resume { lease_ms } if lease_ms > 0 && lease_ms <= MAX_FEED_MS => Ok(()),
        _ => Err(host_err!(Protocol, "invalid resume lease")),
    }
}

pub(super) fn exception(message: &str) -> MontyException {
    MontyException::new(ExcType::RuntimeError, Some(message.to_owned()))
}

#[cfg(test)]
mod tests;
