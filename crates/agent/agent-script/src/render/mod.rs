//! Turns the end of a script into what the model reads.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{MAX_TOOL_SUMMARY_BYTES, ToolOutcome, ToolStatus};

use crate::{
    catalog::ScriptCatalog,
    run::{Finished, Stop},
};

mod finding;

/// The error of a script whose remaining effects can never start.
const STALLED: &str = "script cannot settle: an effect is not awaited where it is called; await it directly or pass it to gather";

/// Builds the model-facing outcome of one script.
///
/// The engine adds the printed output, so the outcome carries no preview.
pub(crate) fn outcome(source: &str, tools: &ScriptCatalog, finished: &Finished) -> ToolOutcome {
    let status = |summary: &str| ToolStatus::Error {
        message: summary.lines().next().unwrap_or_default().to_owned(),
    };
    let (status, mut summary) = match &finished.stop {
        Stop::Complete => (ToolStatus::Ok, "script finished".to_owned()),
        Stop::Raised(diagnostic) => {
            let text = finding::render(diagnostic, source, tools);
            (status(&text), text)
        }
        Stop::Stalled => (status(STALLED), STALLED.to_owned()),
        Stop::Refused(text) | Stop::Failed(text) => (status(text), text.clone()),
        Stop::OutOfTime(text) => (
            ToolStatus::TimedOut,
            format!("{text}; process less data per script or raise timeout_ms"),
        ),
        Stop::ChildTimedOut(text) => (ToolStatus::TimedOut, text.clone()),
        // The caller explains a lost helper from its exit status; the engine says who cancelled.
        Stop::Lost | Stop::Cancelled => (ToolStatus::Cancelled, String::new()),
    };
    for line in finished.failures.iter().chain(&finished.cuts.line()) {
        summary.push('\n');
        summary.push_str(line);
    }
    if let Some(line) = &finished.unwritten {
        summary.push('\n');
        summary.push_str(line);
    }
    if let Some(names) = unstarted(finished) {
        summary.push_str(&names);
    }
    if finished.unconsumed_reads > 0 {
        summary.push_str(&format!(
            "\nthe script ended without the result of {}",
            plural(finished.unconsumed_reads as usize, "read")
        ));
    }
    if matches!(finished.stop, Stop::Complete) && !finished.output {
        summary.push_str(no_output(source));
    }
    let least = notes(finished, 0);
    // The notes stay whole; a long error gives way.
    let room = MAX_TOOL_SUMMARY_BYTES.saturating_sub(least.len());
    summary.truncate(summary.floor_char_boundary(room));
    // Forms only take what is left then.
    let spare = room.saturating_sub(summary.len());
    summary.push_str(&notes(finished, spare));
    ToolOutcome::new(status, summary.trim_start())
}

/// The kept and recalled lines, and after each kept line its form while `spare` bytes last.
fn notes(finished: &Finished, mut spare: usize) -> String {
    let mut text = String::new();
    for (at, line) in finished.kept.iter().enumerate() {
        text.push_str(&format!("\n{line}"));
        let form = finished.forms.iter().find(|form| form.line == at);
        if let Some(form) = form.filter(|form| form.text.len() < spare) {
            spare -= form.text.len() + 1;
            text.push_str(&format!("\n{}", form.text));
        }
    }
    for line in &finished.recalled {
        text.push_str(&format!("\n{line}"));
    }
    text
}

fn unstarted(finished: &Finished) -> Option<String> {
    let count = finished.unstarted.len();
    if count == 0 {
        return None;
    }
    let mut names = finished
        .unstarted
        .iter()
        .take(4)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if count > 4 {
        names.push_str(", ...");
    }
    Some(format!(
        "\n{} never started because the script did not await it in place: {names}",
        plural(count, "call")
    ))
}

fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

fn no_output(source: &str) -> &'static str {
    let defines_main = source
        .lines()
        .any(|line| line.starts_with("def main(") || line.starts_with("async def main("));
    // `main` is called at most where it is defined if its name appears once.
    if defines_main && source.matches("main(").count() == 1 {
        "\nno output: the script defined main but never called it; add `await main()` at top level"
    } else {
        "\nno output; print values or end the script with an expression to see them"
    }
}
