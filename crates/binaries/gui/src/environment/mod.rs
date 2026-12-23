//! A project's command environment: its state, and the steps to capture, use and clear one.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Instant;

use client_state::re_exports::{EnvironmentIdentity, ProjectId};
use client_state::view::{
    EnvironmentProblem, EnvironmentSourceView, IntentFailure, IntentId, ProjectEnvironmentView, Q,
    SourceState, StaleSource,
};

pub(crate) use poll::TICK;
pub(crate) use settings::Settings;
pub(crate) use view::{Props, body, view};

mod poll;
mod settings;
mod update;
mod view;

#[derive(Clone, Debug)]
pub(crate) enum EnvironmentMsg {
    Open(Q<ProjectId>),
    /// Reads the state and the project's files again.
    Refresh,
    /// Leaves the current step.
    Back,
    Configure,
    Shell(String),
    Inputs(String),
    SaveSettings,
    /// Shows what a capture would read.
    ReviewSource,
    Capture,
    CancelCapture,
    /// Shows a capture before it is used.
    ReviewCapture(EnvironmentIdentity, StaleSource),
    Activate,
    AskClear,
    Clear,
    /// Time passed while a capture runs.
    Tick(Instant),
}

/// What the page asks the user now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Overview,
    Settings(Settings),
    /// Approving what a capture reads.
    Source,
    /// Approving what commands will use.
    Capture(EnvironmentIdentity, StaleSource),
    Clear,
}

/// The project's files as last read, or why they cannot be captured.
type Inspected = Result<EnvironmentSourceView, IntentFailure>;

/// The page's state; the environment itself lives on the master.
#[derive(Debug)]
pub(crate) struct EnvironmentPage {
    pub(crate) project: Q<ProjectId>,
    pub(crate) step: Step,
    /// The newest state the master answered with.
    pub(crate) view: Option<ProjectEnvironmentView>,
    pub(crate) inspected: Option<Inspected>,
    reading: Option<IntentId>,
    inspecting: Option<IntentId>,
    /// The change in flight.
    changing: Option<IntentId>,
    /// Why the last request failed.
    pub(crate) failure: Option<IntentFailure>,
    watch: poll::Watch,
    /// The revision the project list showed last.
    listed: Option<u32>,
}

impl EnvironmentPage {
    pub(crate) fn new(project: Q<ProjectId>) -> Self {
        Self {
            project,
            step: Step::Overview,
            view: None,
            inspected: None,
            reading: None,
            inspecting: None,
            changing: None,
            failure: None,
            watch: poll::Watch::default(),
            listed: None,
        }
    }

    pub(crate) const fn busy(&self) -> bool {
        self.changing.is_some()
    }

    pub(crate) const fn inspecting(&self) -> bool {
        self.inspecting.is_some()
    }

    /// Whether settings were typed and not saved.
    pub(crate) fn dirty(&self) -> bool {
        matches!(&self.step, Step::Settings(settings) if settings.dirty())
    }

    /// Whether the project's files still match what commands use.
    pub(crate) fn source_state(&self) -> SourceState {
        let (Some(view), Some(inspected)) = (&self.view, &self.inspected) else {
            return SourceState::Unknown;
        };
        match inspected {
            Ok(source) => view.source_state(Ok(source)),
            Err(failure) => problem(failure).map_or(SourceState::Unknown, |problem| {
                view.source_state(Err(problem))
            }),
        }
    }
}

/// The environment problem a refusal names, if it names one.
const fn problem(failure: &IntentFailure) -> Option<EnvironmentProblem> {
    use client_state::view::{PreconditionView, RpcFailureDetail};
    match failure {
        IntentFailure::Rejected(refusal) | IntentFailure::Conflict(refusal) => {
            match refusal.detail {
                RpcFailureDetail::Precondition(PreconditionView::Environment(problem)) => {
                    Some(problem)
                }
                _ => None,
            }
        }
        _ => None,
    }
}
