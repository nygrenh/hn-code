//! Multi-phase progress screen.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

/// Where one phase stands.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PhaseState {
    /// Not started.
    Pending,
    /// In progress; shows a spinner.
    Running,
    /// Finished.
    Done,
    /// Failed with a human message; the user can retry.
    Failed(String),
}

/// One named phase, such as "Register project".
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Phase {
    /// What the phase does, in plain words.
    pub label: String,
    /// Current state.
    pub state: PhaseState,
}

/// The phases of a submit, run by the caller in order.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    phases: Vec<Phase>,
}

impl Progress {
    /// A screen with one pending phase per label.
    pub fn new(labels: &[&str]) -> Self {
        Self {
            phases: labels
                .iter()
                .map(|label| Phase {
                    label: (*label).to_owned(),
                    state: PhaseState::Pending,
                })
                .collect(),
        }
    }

    pub(crate) fn phases(&self) -> &[Phase] {
        &self.phases
    }

    pub(crate) fn set(&mut self, index: usize, state: PhaseState) -> bool {
        self.phases.get_mut(index).is_some_and(|phase| {
            phase.state = state;
            true
        })
    }

    pub(crate) fn all_done(&self) -> bool {
        self.phases.iter().all(|p| p.state == PhaseState::Done)
    }

    pub(crate) fn any_running(&self) -> bool {
        self.phases.iter().any(|p| p.state == PhaseState::Running)
    }

    /// Index of the first failed phase.
    pub(crate) fn failed(&self) -> Option<usize> {
        self.phases
            .iter()
            .position(|p| matches!(p.state, PhaseState::Failed(_)))
    }

    /// Index of the first phase that is not done.
    pub(crate) fn first_open(&self) -> Option<usize> {
        self.phases.iter().position(|p| p.state != PhaseState::Done)
    }

    /// Turns failed and running phases back into pending ones.
    pub(crate) fn reset_open(&mut self) {
        for phase in &mut self.phases {
            if phase.state != PhaseState::Done {
                phase.state = PhaseState::Pending;
            }
        }
    }
}
