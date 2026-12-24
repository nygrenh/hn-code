//! Compiles, checks and configures a script before any of it runs.
use crate::prelude::*;

use frame_protocol::{Catalog, FilesStart};
use monty::MontyRun;
use monty_type_checking::{SourceFile, TypeChecker};
use monty_types::{
    CompileOptions, DateTimeSource, JsonErrorData, MontyException, OsPolicy, ProcessTime,
    RandomSeed, RandomStart, SleepMode, TypeCheckingConfig, TypeCheckingFormat,
};

use super::{GLOBALS, SCRATCH};
use crate::{preflight, shape, sites::CallSites};

const STUBS: &str = "tools_stub.pyi";
/// Monty's stub of `asyncio`, with overloads that type each awaitable of `gather` by itself.
const ASYNCIO: SourceFile<'static> = SourceFile {
    source_code: include_str!("asyncio.pyi"),
    path: "asyncio.pyi",
};
const CONFIG: TypeCheckingConfig = TypeCheckingConfig {
    format: TypeCheckingFormat::Concise,
    color: false,
};
const MAX_NESTING: usize = 4096;
/// Most diagnostics reported at once.
const MAX_FINDINGS: usize = 8;
/// Characters shown on each side of a parse error.
const NEAR: usize = 30;

pub(super) fn prepare(
    source: &str,
    catalog: &Catalog,
    files: Option<&FilesStart>,
) -> Result<(MontyRun, CallSites), Error> {
    monty::type_check_nesting_exception(source, SCRIPT, MAX_NESTING)
        .map_err(|error| rejected(&error, ""))?;
    let lead = shape::lead(source);
    let globals = GLOBALS.iter().copied().chain(files.map(|_| SCRATCH));
    let mut run = MontyRun::new(
        format!("{lead}{source}"),
        SCRIPT,
        globals.map(str::to_owned).collect(),
        CompileOptions::default(),
    )
    .map_err(|error| rejected(&error, lead))?;
    if let Some(files) = files {
        run.set_cwd(files.project_root.as_str());
    }
    let parsed = ruff_python_parser::parse_module(source)
        .map_err(|error| host_err!(Check, format!("invalid python source: {error}")))?;
    let findings = preflight::check(source, &parsed, MAX_FINDINGS);
    if !findings.is_empty() {
        return Err(host_err!(Check, first_findings(&findings)));
    }
    let mut checker = TypeChecker::default();
    // A checked file stays importable for later checks and comes before Monty's own stubs.
    if source.contains("asyncio")
        && let Some(diagnostics) = checker
            .run(&ASYNCIO, None, CONFIG)
            .map_err(|error| host_err!(Checker, format!("type checker failed: {error}")))?
    {
        let message = format!("asyncio declarations are invalid: {diagnostics}");
        return Err(host_err!(Checker, message));
    }
    let diagnostics = checker
        .run(
            &SourceFile::new(source, SCRIPT),
            Some(&SourceFile::new(&catalog.stubs, STUBS)),
            CONFIG,
        )
        .map_err(|error| host_err!(Checker, format!("type checker failed: {error}")))?;
    if let Some(diagnostics) = diagnostics {
        return Err(host_err!(Check, first_findings(&diagnostics.to_string())));
    }
    let sites = CallSites::find(source, &parsed);
    Ok((run.with_os_policy(os_policy()), sites))
}

/// Renders an exception as one located line, like the type checker's findings.
///
/// Lines count from the end of `lead`, which ran before the script.
pub(super) fn located(error: &MontyException, lead: &str) -> String {
    let before = u32::try_from(lead.lines().count()).unwrap_or(u32::MAX);
    let mut summary = match error.message() {
        Some(message) if !message.trim().is_empty() => error.summary(),
        _ => format!("{} (no message)", error.exc_type()),
    };
    if let Some(near) = error.json_data().and_then(near) {
        summary.push_str(&near);
    }
    error
        .traceback()
        .iter()
        .rev()
        .find(|frame| frame.filename == SCRIPT && frame.start.line > before)
        .map_or_else(
            || summary.clone(),
            |frame| {
                format!(
                    "{SCRIPT}:{}:{}: {summary}",
                    frame.start.line - before,
                    frame.start.column
                )
            },
        )
}

/// Shows the text around a parse error; a document too large to be kept shows none.
fn near(error: &JsonErrorData) -> Option<String> {
    let document = error.doc.as_ref()?;
    let start = error.pos.saturating_sub(NEAR);
    let excerpt: String = document.chars().skip(start).take(2 * NEAR).collect();
    Some(if excerpt.is_empty() {
        "; the text is empty".to_owned()
    } else {
        format!("; near {excerpt:?}")
    })
}

fn rejected(error: &MontyException, lead: &str) -> Error {
    host_err!(Check, located(error, lead))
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

#[cfg(test)]
mod tests;
