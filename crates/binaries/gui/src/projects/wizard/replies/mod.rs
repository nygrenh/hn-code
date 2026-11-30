//! Outcomes of the wizard's requests, matched by intent id; others are ignored.
use crate::prelude::*;

use client_state::view::{ClientEvent, IntentFailure, IntentReply, IntentStatus};

use crate::app::App;
use crate::errors::human_failure;
use crate::wizard::PhaseState;

use super::Job;

const UNSURE: &str = "Tau cannot tell whether it went through. Retry looks for it first.";

impl App {
    pub(crate) fn wizard_event(&mut self, event: &ClientEvent) {
        let ClientEvent::Intent { id, status } = event else {
            return;
        };
        let Some(w) = self
            .catalog
            .wizard
            .as_mut()
            .filter(|w| w.pending == Some(*id))
        else {
            return;
        };
        let Some(index) = w.running() else {
            return;
        };
        let Some(job) = w.jobs.get(index).copied() else {
            return;
        };
        match (status, job) {
            (IntentStatus::Completed(IntentReply::Project(project, _)), Job::Register) => {
                w.project = Some(project.id);
                w.registered = Some(project.id);
                w.folder_error = None;
                self.wizard_phase_done(index);
            }
            (IntentStatus::Completed(IntentReply::Session(row, _)), Job::Create) => {
                w.created = Some(row.id);
                self.wizard_phase_done(index);
            }
            (IntentStatus::Completed(IntentReply::Enqueued(..)), Job::Policy) => {
                self.wizard_phase_done(index);
            }
            (IntentStatus::Completed(_), _) => {
                w.uncertain = true;
                let text = format!("The master answered unexpectedly. {UNSURE}");
                self.wizard_phase_failed(index, text);
            }
            (IntentStatus::Conflict(_), _) => {
                w.conflict = true;
                let text = "Something changed on the master first. Retry applies your choices on top of it, or go Back to drop them.";
                w.flow
                    .submission
                    .set(index, PhaseState::Failed(text.to_owned()));
            }
            (IntentStatus::Failed(failure), job) => self.wizard_failed(index, job, failure),
            _ => {}
        }
    }

    fn wizard_failed(&mut self, index: usize, job: Job, failure: &IntentFailure) {
        let unsure = matches!(
            failure,
            IntentFailure::Timeout | IntentFailure::ConnectionLost | IntentFailure::Abandoned
        );
        let mut text = human_failure(failure);
        if unsure {
            text = format!("{text} {UNSURE}");
        }
        if let Some(w) = self.catalog.wizard.as_mut() {
            w.uncertain = unsure;
            let refused = matches!(
                failure,
                IntentFailure::Rejected(_) | IntentFailure::InvalidRequest { .. }
            );
            if job == Job::Register && refused {
                w.folder_error = Some(text.clone());
            }
        }
        self.wizard_phase_failed(index, text);
    }

    /// The runtime stopped: what was in flight has no known outcome.
    pub(crate) fn wizard_runtime_stopped(&mut self) {
        let Some(w) = self.catalog.wizard.as_mut() else {
            return;
        };
        let (Some(index), Some(_)) = (w.running(), w.pending) else {
            return;
        };
        w.uncertain = true;
        let text = format!("Tau stopped before the master answered. {UNSURE}");
        self.wizard_phase_failed(index, text);
    }
}
