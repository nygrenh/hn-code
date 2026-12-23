//! Wording for a project's captured command environment: its state, what a capture
//! reads, what an activation changes and which command rules it leaves behind.
use crate::prelude::*;

use client_state::re_exports::{EnvironmentIdentity, SourceIdentity, Timestamp};
use client_state::view::{
    CaptureStateView, CapturedEnvironmentView, EnvironmentSourceView, EnvironmentStatus,
    EnvironmentSummaryView, ProjectEnvironmentView, SessionRuleView, SourceState, StaleSource,
    ToolEffect,
};

use crate::plural;

pub use problem::{environment_failure, environment_problem};

mod problem;
#[cfg(test)]
mod tests;

/// Characters of an identity shown where the full one does not fit.
const SHORT_ID: usize = 12;

/// The feature, as a title.
pub const fn environment_title() -> Wording {
    Wording::label("Command environment")
}

/// What the feature does, for a project that does not use it.
pub fn environment_intro() -> Wording {
    Wording::label("Commands use the master's own environment").with_detail(
        "A project with a Nix flake can capture its dev shell once, and commands then run with the tools it pins.",
    )
}

/// What the project's commands use now. `source` compares the active environment with the
/// project's files.
pub fn environment_state(view: &ProjectEnvironmentView, source: SourceState) -> Wording {
    let Some(active) = view.active() else {
        return environment_intro();
    };
    if view.status == EnvironmentStatus::Unavailable {
        return Wording::label("The active environment cannot be used").with_detail(
            "Commands are refused. Capture it again, or clear it to use the master's own environment.",
        );
    }
    match (active.stale, source == SourceState::Changed) {
        (StaleSource::Refuse, true) => Wording::label("The active environment is stale")
            .with_detail(
                "Its source changed since the capture, so commands are refused. Capture again, or keep using the old one.",
            ),
        (StaleSource::Accept, true) => Wording::label("Commands use an old capture").with_detail(
            "Its source changed since, and using it anyway was approved.",
        ),
        (StaleSource::Accept, false) => Wording::label("Commands use the captured dev shell")
            .with_detail("Changes to its source are accepted; they do not refuse commands."),
        (StaleSource::Refuse, false) => Wording::label("Commands use the captured dev shell")
            .with_detail("They are refused when its source changes, until you capture again."),
    }
}

/// The capture attempt; `None` when there is nothing to say. `when` words a time.
pub fn capture_state(
    capture: &CaptureStateView,
    when: impl Fn(Timestamp) -> String,
) -> Option<Wording> {
    match capture {
        CaptureStateView::Idle => None,
        CaptureStateView::Running { at, .. } => Some(
            Wording::label("Capturing the dev shell").with_detail(format!(
                "Started {}. A first build can take a while.",
                when(*at)
            )),
        ),
        CaptureStateView::Failed {
            problem,
            message,
            at,
        } => {
            let why = environment_problem(*problem);
            let next = why.next;
            let wording = Wording::label("The last capture failed").with_detail(format!(
                "{}, {}: {message}",
                why.headline,
                when(*at)
            ));
            Some(match next {
                Some(next) => wording.with_next(next),
                None => wording,
            })
        }
    }
}

/// A capture that waits for its activation. `when` words a time.
pub fn waiting_capture(
    captured: &CapturedEnvironmentView,
    when: impl Fn(Timestamp) -> String,
) -> Wording {
    Wording::label("A capture is ready to use").with_detail(format!(
        "Captured {} from commit {}. Commands use it once you activate it.",
        when(captured.captured_at),
        short_commit(&captured.commit)
    ))
}

/// The note next to a project that has an environment; `None` for the baseline.
pub const fn environment_badge(summary: &EnvironmentSummaryView) -> Option<Wording> {
    use client_state::view::CapturePhase;
    match (summary.capture, summary.active, summary.captured) {
        (CapturePhase::Running, _, _) => Some(Wording::label("Capturing environment")),
        (CapturePhase::Failed, _, _) => Some(Wording::label("Environment capture failed")),
        (_, Some(_), _) => Some(Wording::label("Captured environment")),
        (_, None, Some(_)) => Some(Wording::label("Environment not activated")),
        (_, None, None) => None,
    }
}

/// What approving a capture means.
pub fn capture_warning() -> Wording {
    Wording::label("Capturing runs this project's Nix code").with_detail(
        "Nix evaluates and builds the dev shell on the master and may download what it pins. Commands do not use the result until you activate it.",
    )
}

/// What approving an activation means.
pub fn activation_effect(accept: StaleSource) -> Wording {
    let wording = Wording::label("Commands will use exactly this capture");
    match accept {
        StaleSource::Refuse => wording.with_detail(
            "Commands you allowed without asking ask again, and every command is refused when the source changes.",
        ),
        StaleSource::Accept => wording.with_detail(
            "Commands you allowed without asking ask again. The source may differ from the project, now and later.",
        ),
    }
}

/// What clearing means.
pub fn clear_effect() -> Wording {
    Wording::label("Commands go back to the master's own environment").with_detail(
        "The captures and the chosen inputs are forgotten, and commands allowed only in the captured environment ask again.",
    )
}

/// What a capture reads, one line per fact: commit, identity, inputs, files, variables.
pub fn source_facts(source: &EnvironmentSourceView) -> Vec<(&'static str, String)> {
    let mut files = source.files.join(", ");
    if source.files_omitted() > 0 {
        files.push_str(&format!(" and {} more", source.files_omitted()));
    }
    vec![
        ("Commit", source.commit.clone()),
        ("Source", source.source.to_string()),
        ("Inputs", source.inputs.join(", ")),
        (
            "Files",
            format!(
                "{}: {files}",
                plural(u64::from(source.files_total), "file", "files")
            ),
        ),
        ("Variables it may set", source.variables.join(", ")),
    ]
}

/// What a capture holds, one line per fact, for its activation. Values are never shown.
pub fn capture_facts(captured: &CapturedEnvironmentView) -> Vec<(&'static str, String)> {
    vec![
        ("Environment", captured.identity.to_string()),
        ("Dev shell", captured.shell.clone()),
        ("Inputs", all_inputs(&captured.inputs)),
        ("Commit", captured.commit.clone()),
        ("Source", captured.source.to_string()),
        ("System", captured.system.clone()),
        ("Variables", captured.variables.join(", ")),
    ]
}

/// Every input path of a configuration, the flake files included.
pub fn all_inputs(declared: &[String]) -> String {
    let mut all = String::from("flake.nix, flake.lock");
    for input in declared {
        all.push_str(", ");
        all.push_str(input);
    }
    all
}

/// The start of an environment's identity.
pub fn short_environment(identity: EnvironmentIdentity) -> String {
    short(&identity.to_string())
}

/// The start of a source's identity.
pub fn short_source(source: SourceIdentity) -> String {
    short(&source.to_string())
}

/// Why a remembered command rule does nothing now; `None` when it applies.
pub fn inactive_rule(
    rule: &SessionRuleView,
    active: Option<EnvironmentIdentity>,
) -> Option<Wording> {
    if rule.applies_in(active) {
        return None;
    }
    let detail = match rule.environment {
        Some(identity) => format!(
            "It was allowed in environment {} and applies again only there.",
            short_environment(identity)
        ),
        None => "It was allowed in the master's own environment and applies again only there."
            .to_owned(),
    };
    Some(Wording::label("Inactive: allowed in another environment").with_detail(detail))
}

/// How many of `rules` hold only in another environment; `None` when all apply.
pub fn inactive_rules(
    rules: &[SessionRuleView],
    active: Option<EnvironmentIdentity>,
) -> Option<Wording> {
    let count = rules.iter().filter(|rule| !rule.applies_in(active)).count();
    (count > 0).then(|| {
        Wording::label("Some command rules are inactive").with_detail(format!(
            "{} allowed in another environment.",
            plural(count as u64, "rule was", "rules were")
        ))
    })
}

/// The environment a remembered command rule is bound to; `None` for the baseline and for
/// rules about other effects.
pub fn rule_scope(
    effect: ToolEffect,
    environment: Option<EnvironmentIdentity>,
) -> Option<&'static str> {
    (effect == ToolEffect::RunProcess && environment.is_some())
        .then_some("while the project uses this environment")
}

fn short_commit(commit: &str) -> String {
    short(commit)
}

fn short(text: &str) -> String {
    text.chars().take(SHORT_ID).collect()
}
