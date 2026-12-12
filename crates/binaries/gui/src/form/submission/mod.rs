//! Ordered submission phases with exact ownership and retry rules.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

use client_state::view::{IntentId, Q};

use crate::app::LayerId;

/// The mounted form and exact request that can advance a phase.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Binding {
    pub(crate) owner: LayerId,
    pub(crate) intent: Q<IntentId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Purpose {
    Mutate,
    Verify,
}

/// How the owner resolved a request or a failure to dispatch it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Failure<F> {
    Retry(F),
    Verify(F),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PhaseState<F> {
    Pending,
    Preparing(Purpose),
    Waiting { purpose: Purpose, binding: Binding },
    Uncertain { purpose: Purpose, binding: Binding },
    Failed(Failure<F>),
    Committed,
}

/// Retains committed phases and permits only one active request at a time.
pub(crate) struct Submission<P, F> {
    owner: LayerId,
    phases: Vec<(P, PhaseState<F>)>,
    current: usize,
}

impl<P, F> fmt::Debug for Submission<P, F> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Submission")
            .field("owner", &self.owner)
            .field("phase_count", &self.phases.len())
            .field("committed_count", &self.current)
            .finish()
    }
}

impl<P, F> Submission<P, F> {
    /// The caller orders phases and uses unique keys for work such as edits to
    /// distinct rules. The committed prefix stays available after completion.
    pub(crate) fn new(owner: LayerId, phases: impl IntoIterator<Item = P>) -> Self {
        Self {
            owner,
            phases: phases
                .into_iter()
                .map(|phase| (phase, PhaseState::Pending))
                .collect(),
            current: 0,
        }
    }

    pub(crate) fn phases(&self) -> &[(P, PhaseState<F>)] {
        &self.phases
    }

    pub(crate) fn current(&self) -> Option<(&P, &PhaseState<F>)> {
        self.phases
            .get(self.current)
            .map(|(phase, state)| (phase, state))
    }
}

impl<P: Eq, F> Submission<P, F> {
    /// Reserves only the current phase. A verification gate returns a read
    /// purpose and stays closed until that read proves the outcome.
    pub(crate) fn begin(&mut self, phase: &P) -> Option<Purpose> {
        let state = self.state_mut(phase)?;
        let purpose = match state {
            PhaseState::Pending | PhaseState::Failed(Failure::Retry(_)) => Purpose::Mutate,
            PhaseState::Failed(Failure::Verify(_)) => Purpose::Verify,
            PhaseState::Preparing(_)
            | PhaseState::Waiting { .. }
            | PhaseState::Uncertain { .. }
            | PhaseState::Committed => return None,
        };
        *state = PhaseState::Preparing(purpose);
        Some(purpose)
    }

    pub(crate) fn bind(&mut self, phase: &P, binding: Binding) -> bool {
        if binding.owner != self.owner {
            return false;
        }
        let Some(state) = self.state_mut(phase) else {
            return false;
        };
        let PhaseState::Preparing(purpose) = *state else {
            return false;
        };
        *state = PhaseState::Waiting { purpose, binding };
        true
    }

    /// Records failure before an intent ID exists. A failed verification read
    /// remains a verification gate.
    pub(crate) fn dispatch_failed(&mut self, phase: &P, issue: F) -> bool {
        let Some(state) = self.state_mut(phase) else {
            return false;
        };
        let PhaseState::Preparing(purpose) = *state else {
            return false;
        };
        *state = PhaseState::Failed(match purpose {
            Purpose::Mutate => Failure::Retry(issue),
            Purpose::Verify => Failure::Verify(issue),
        });
        true
    }

    /// The original intent still owns a potentially late acknowledgement.
    pub(crate) fn mark_uncertain(&mut self, phase: &P, binding: Binding) -> bool {
        self.resolve(phase, binding, |purpose| PhaseState::Uncertain {
            purpose,
            binding,
        })
    }

    pub(crate) fn failed(&mut self, phase: &P, binding: Binding, failure: Failure<F>) -> bool {
        self.resolve(phase, binding, |purpose| {
            PhaseState::Failed(match (purpose, failure) {
                (Purpose::Verify, Failure::Retry(issue)) => Failure::Verify(issue),
                (_, failure) => failure,
            })
        })
    }

    /// Accepts a validated mutation reply or a verification that proves the
    /// phase committed. The caller applies acknowledged fields only on `true`.
    pub(crate) fn committed(&mut self, phase: &P, binding: Binding) -> bool {
        if !self.resolve(phase, binding, |_| PhaseState::Committed) {
            return false;
        }
        self.current += 1;
        true
    }

    /// The owner verified that it is safe to dispatch the unresolved phase again.
    pub(crate) fn verified_for_retry(&mut self, phase: &P, binding: Binding) -> bool {
        let Some(state) = self.state_mut(phase) else {
            return false;
        };
        if purpose_for(state, binding) != Some(Purpose::Verify) {
            return false;
        }
        *state = PhaseState::Pending;
        true
    }

    fn resolve(
        &mut self,
        phase: &P,
        binding: Binding,
        next: impl FnOnce(Purpose) -> PhaseState<F>,
    ) -> bool {
        let Some(state) = self.state_mut(phase) else {
            return false;
        };
        let Some(purpose) = purpose_for(state, binding) else {
            return false;
        };
        *state = next(purpose);
        true
    }

    fn state_mut(&mut self, phase: &P) -> Option<&mut PhaseState<F>> {
        let (key, state) = self.phases.get_mut(self.current)?;
        (key == phase).then_some(state)
    }
}

fn purpose_for<F>(state: &PhaseState<F>, binding: Binding) -> Option<Purpose> {
    match state {
        PhaseState::Waiting {
            purpose,
            binding: pending,
        }
        | PhaseState::Uncertain {
            purpose,
            binding: pending,
        } if *pending == binding => Some(*purpose),
        _ => None,
    }
}
