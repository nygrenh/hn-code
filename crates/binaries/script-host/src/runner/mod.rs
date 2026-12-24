//! The helper's process entry and the life of its one script.
use crate::prelude::*;

use std::{
    io::{Read, Write},
    process::ExitCode,
    time::Duration,
};

use frame_protocol::{Message, TerminalStatus, Value};

use crate::{
    shape,
    values::Export,
    wire::{Input, Wire},
};
use execute::{Ending, Execution};

mod execute;
mod files;
mod output;
mod prepare;
mod state;

const STACK: usize = 16 * 1024 * 1024;
const PROCESS_MEMORY: usize = 384 * 1024 * 1024;
/// Holds a walk over the largest listing with paths of about 90 bytes.
const VM_MEMORY: usize = 256 * 1024 * 1024;
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;
const MAX_FEED_MS: u32 = 120_000;
const OUTPUT_EXCEEDED: &str = "script output limit exceeded";
const GLOBALS: [&str; 10] = [
    "tools",
    "store",
    "load",
    "delete",
    "describe_tool",
    "read_output",
    "recall",
    "recent_calls",
    "propose_plan",
    shape::HOST,
];
/// The scratch folder's path, which only a script with file access has.
const SCRATCH: &str = "SCRATCH";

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
    let Input {
        source,
        catalog,
        max_output_bytes,
        files,
    } = wire.run_input()?;
    let (run, sites) = match prepare::prepare(&source, &catalog, files.as_ref()) {
        Ok(prepared) => prepared,
        Err(error) if error.kind() == ErrorKind::Check => {
            return terminal(&mut wire, TerminalStatus::Error, Some(error.to_string()));
        }
        Err(error) => return Err(error),
    };
    wire.send(Message::ComputeReady)?;
    let Message::ComputeStart { lease_ms } = wire.receive()? else {
        return Err(host_err!(Protocol, "missing compute lease"));
    };
    if lease_ms > MAX_FEED_MS {
        return Err(host_err!(Protocol, "invalid compute lease"));
    }
    let feed = Duration::from_millis(u64::from(lease_ms));
    let mut output = output::Output::new(max_output_bytes as usize);
    let ending = Execution {
        wire: &mut wire,
        output: &mut output,
        catalog: &catalog,
        files: files.as_ref(),
        source: &source,
        sites: &sites,
    }
    .run(run, feed)?;
    output.flush(&mut wire)?;
    let failure = match ending {
        // A script can finish after swallowing the output error.
        _ if output.latched() => Some(OUTPUT_EXCEEDED.to_owned()),
        Ending::OutOfTime => {
            let message = format!("script used its {lease_ms} ms of compute time");
            return terminal(&mut wire, TerminalStatus::TimedOut, Some(message));
        }
        Ending::Raised(error) => Some(prepare::located(&error, shape::lead(&source))),
        Ending::Complete(value) => match Export::new(OUTPUT_LIMIT).value(value.as_ref()) {
            Ok(Value::None) => None,
            Ok(value) => {
                output.final_value(&mut wire, &value)?;
                output.latched().then(|| OUTPUT_EXCEEDED.to_owned())
            }
            Err(error) => Some(format!(
                "the script's last expression has no result: {error}"
            )),
        },
    };
    let status = if failure.is_some() {
        TerminalStatus::Error
    } else {
        TerminalStatus::Ok
    };
    terminal(&mut wire, status, failure)
}

fn terminal<R: Read, W: Write>(
    wire: &mut Wire<R, W>,
    status: TerminalStatus,
    diagnostic: Option<String>,
) -> Result<(), Error> {
    let diagnostic = diagnostic.map(|mut text| {
        text.truncate(text.floor_char_boundary(4096));
        text
    });
    wire.send(Message::Terminal { status, diagnostic })?;
    match wire.receive()? {
        Message::TerminalAck => Ok(()),
        _ => Err(host_err!(Protocol, "missing terminal acknowledgment")),
    }
}

pub(super) fn resume<R: Read, W: Write>(wire: &mut Wire<R, W>) -> Result<(), Error> {
    match wire.receive()? {
        Message::Resume => Ok(()),
        _ => Err(host_err!(Protocol, "missing resume")),
    }
}

#[cfg(test)]
mod tests;
