//! A multi-phase submission: each phase pending, running, done or failed.
use crate::prelude::*;

pub(crate) use failure::{PhaseFailure, Recovery};

mod failure;

/// Where one phase stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PhaseState {
    Pending,
    Running,
    Done,
    /// Failed, with the cause and planned recovery.
    Failed(PhaseFailure),
}

/// One step of the work a wizard does on submit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Phase {
    pub(crate) label: String,
    pub(crate) state: PhaseState,
}

/// The submission of a wizard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Submission {
    Idle,
    Running(Vec<Phase>),
    Done,
}

impl Submission {
    /// Starts over `labels`, the first phase running.
    pub(crate) fn start(&mut self, labels: &[&str]) {
        let mut phases: Vec<Phase> = labels
            .iter()
            .map(|label| Phase {
                label: (*label).to_owned(),
                state: PhaseState::Pending,
            })
            .collect();
        if let Some(first) = phases.first_mut() {
            first.state = PhaseState::Running;
        }
        *self = Self::Running(phases);
    }

    /// Sets phase `index`; when it is done the next pending one starts running,
    /// and when none is left the submission is done.
    pub(crate) fn set(&mut self, index: usize, state: PhaseState) {
        let Self::Running(phases) = self else { return };
        let done = state == PhaseState::Done;
        if let Some(phase) = phases.get_mut(index) {
            phase.state = state;
        }
        if !done {
            return;
        }
        if let Some(next) = phases.iter_mut().find(|p| p.state == PhaseState::Pending) {
            next.state = PhaseState::Running;
        } else if phases.iter().all(|p| p.state == PhaseState::Done) {
            *self = Self::Done;
        }
    }

    /// Whether a phase is waiting on the master.
    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Running(phases) if phases.iter().any(|p| p.state == PhaseState::Running))
    }

    /// The first failed phase.
    pub(crate) fn failed(&self) -> Option<usize> {
        let Self::Running(phases) = self else {
            return None;
        };
        phases
            .iter()
            .position(|p| matches!(p.state, PhaseState::Failed(_)))
    }

    /// Makes a failed phase run again.
    pub(crate) fn reset_phase(&mut self, index: usize) {
        if let Self::Running(phases) = self
            && let Some(phase) = phases.get_mut(index)
        {
            phase.state = PhaseState::Running;
        }
    }

    pub(crate) fn phases(&self) -> &[Phase] {
        match self {
            Self::Running(phases) => phases,
            _ => &[],
        }
    }
}
