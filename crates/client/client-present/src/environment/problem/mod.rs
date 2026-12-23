//! Why an environment could not be inspected, captured or activated.
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{EnvironmentProblem, IntentFailure};

/// Why an environment is refused and what the user can do.
pub fn environment_problem(problem: EnvironmentProblem) -> Wording {
    match problem {
        EnvironmentProblem::InvalidRequest => {
            Wording::label("The environment settings are not valid")
                .with_detail("Check the dev shell name and the input paths.")
        }
        EnvironmentProblem::Unavailable => Wording::label("Nix is not available on the master")
            .with_detail("Install Nix where the master runs, or restart its daemon, and try again.")
            .with_next(NextStep::Retry),
        EnvironmentProblem::UnsupportedPlatform => {
            Wording::label("The master's system does not support captured environments")
        }
        EnvironmentProblem::UnsupportedVersion => {
            Wording::label("The master's Nix version is not supported")
                .with_detail("Update Nix where the master runs.")
        }
        EnvironmentProblem::DirtySource => Wording::label("The inputs have uncommitted changes")
            .with_detail(
                "Commit or remove the changes to flake.nix, flake.lock and the other inputs.",
            ),
        EnvironmentProblem::UnpinnedSource => {
            Wording::label("The flake uses inputs that are not pinned")
                .with_detail("Lock every input in flake.lock and commit it.")
        }
        EnvironmentProblem::SourceChanged => Wording::label("The source changed")
            .with_detail("Review it and capture again.")
            .with_next(NextStep::Refresh),
        EnvironmentProblem::TooLarge => Wording::label("The inputs or the result are too large")
            .with_detail("Name fewer input files."),
        EnvironmentProblem::Evaluation => Wording::label("Nix could not build the dev shell")
            .with_detail("Try `nix develop` in the project folder to see the whole error."),
        EnvironmentProblem::Secret => Wording::label(
            "The dev shell sets a value that looks like a secret",
        )
        .with_detail("Remove it from the dev shell; captured values are stored on the master."),
        EnvironmentProblem::TimedOut => {
            Wording::label("The capture took too long").with_next(NextStep::Retry)
        }
        EnvironmentProblem::Cancelled => Wording::label("The capture was cancelled"),
        EnvironmentProblem::Interrupted => {
            Wording::label("The master stopped during the capture").with_next(NextStep::Retry)
        }
        EnvironmentProblem::NotKept => {
            Wording::label("This capture is no longer kept on the master")
                .with_detail("Capture again.")
        }
        EnvironmentProblem::Internal => {
            Wording::label("The master could not finish the capture").with_next(NextStep::Retry)
        }
        EnvironmentProblem::Unknown(_) => {
            Wording::label("The environment has an unfamiliar problem")
                .with_next(NextStep::UpdateApp)
        }
    }
}

/// Explains a failed environment request. These are never kept for later, so a lost
/// connection leaves nothing to send.
pub fn environment_failure(problem: &IntentFailure, master: Option<MasterId>) -> Wording {
    let wording = crate::failure(problem, master);
    match problem {
        IntentFailure::NotConnected => {
            wording.with_detail("Nothing was changed. Reconnect, then try again.")
        }
        IntentFailure::ConnectionLost | IntentFailure::Timeout => wording.with_detail(
            "The change may still have happened. Check the state before trying again.",
        ),
        _ => wording,
    }
}
