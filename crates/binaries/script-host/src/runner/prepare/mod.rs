//! Compiles, checks and configures a script before any of it runs.
use crate::prelude::*;

use frame_protocol::Catalog;
use monty::MontyRun;
use monty_type_checking::{SourceFile, TypeChecker};
use monty_types::{
    CompileOptions, DateTimeSource, MontyException, OsPolicy, ProcessTime, RandomSeed, RandomStart,
    SleepMode, TypeCheckingConfig, TypeCheckingFormat,
};

use super::GLOBALS;
use crate::{preflight, sites::CallSites};

const STUBS: &str = "tools_stub.pyi";
const MAX_NESTING: usize = 4096;
/// Most diagnostics reported at once.
const MAX_FINDINGS: usize = 8;

pub(super) fn prepare(source: &str, catalog: &Catalog) -> Result<(MontyRun, CallSites), Error> {
    monty::type_check_nesting_exception(source, SCRIPT, MAX_NESTING).map_err(rejected)?;
    let run = MontyRun::new(
        source.to_owned(),
        SCRIPT,
        GLOBALS.iter().map(|name| (*name).to_owned()).collect(),
        CompileOptions::default(),
    )
    .map_err(rejected)?;
    let parsed = ruff_python_parser::parse_module(source)
        .map_err(|error| host_err!(Check, format!("invalid python source: {error}")))?;
    let findings = preflight::check(source, parsed.syntax());
    if !findings.is_empty() {
        return Err(host_err!(Check, first_findings(&findings)));
    }
    let mut checker = TypeChecker::default();
    let diagnostics = checker
        .run(
            &SourceFile::new(source, SCRIPT),
            Some(&SourceFile::new(&catalog.stubs, STUBS)),
            TypeCheckingConfig {
                format: TypeCheckingFormat::Concise,
                color: false,
            },
        )
        .map_err(|error| host_err!(Checker, format!("type checker failed: {error}")))?;
    if let Some(diagnostics) = diagnostics {
        return Err(host_err!(Check, first_findings(&diagnostics.to_string())));
    }
    let sites = CallSites::find(source, &parsed);
    Ok((run.with_os_policy(os_policy()), sites))
}

/// Renders an exception as one located line, like the type checker's findings.
pub(super) fn located(error: &MontyException) -> String {
    let summary = match error.message() {
        Some(message) if !message.trim().is_empty() => error.summary(),
        _ => format!("{} (no message)", error.exc_type()),
    };
    error
        .traceback()
        .iter()
        .rev()
        .find(|frame| frame.filename == SCRIPT)
        .map_or_else(
            || summary.clone(),
            |frame| {
                format!(
                    "{SCRIPT}:{}:{}: {summary}",
                    frame.start.line, frame.start.column
                )
            },
        )
}

fn rejected(error: MontyException) -> Error {
    host_err!(Check, located(&error))
}

fn first_findings(findings: &str) -> String {
    let mut lines = findings.lines().filter(|line| line.starts_with(SCRIPT));
    let mut text = lines
        .by_ref()
        .take(MAX_FINDINGS)
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        return findings.to_owned();
    }
    let omitted = lines.count();
    if omitted > 0 {
        text.push_str(&format!("\n{omitted} more findings omitted"));
    }
    text
}

/// No real clock, entropy or waiting reaches a script.
fn os_policy() -> OsPolicy {
    OsPolicy {
        datetime: DateTimeSource::Fixed {
            unix_seconds: 1_700_000_000,
            microsecond: 0,
        },
        sleep: SleepMode::CallHost,
        process_time: ProcessTime::Zero,
        random_start: RandomStart::Seed(RandomSeed::Int(0.into())),
        ..OsPolicy::default()
    }
}
