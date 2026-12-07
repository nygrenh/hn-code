//! Outcomes of the wizard's requests, matched by intent id; others are ignored.
use crate::prelude::*;

use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, ReadRequest,
};

use crate::app::App;
use crate::errors::human_failure;
use crate::wizard::PhaseState;

use super::{Job, Kind};

const UNSURE: &str = "hn-code cannot tell whether it went through. Retry looks for it first.";

impl App {
    pub(crate) fn wizard_event(&mut self, event: &ClientEvent) {
        let ClientEvent::Intent { id, status, .. } = event else {
            return;
        };
        if self.wizard_read_event(*id, status) {
            return;
        }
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
            (IntentStatus::Queued | IntentStatus::Uncertain, _) => {}
        }
    }

    /// Answers of the wizard's own reads; true when `id` was one of them.
    fn wizard_read_event(&mut self, id: IntentId, status: &IntentStatus) -> bool {
        let Some(w) = self.catalog.wizard.as_mut() else {
            return false;
        };
        if w.looking == Some(id) {
            self.wizard_looked(status);
            return true;
        }
        if w.rules_read != Some(id) {
            return false;
        }
        match status {
            IntentStatus::Completed(IntentReply::SessionDetail(detail)) => {
                w.rules_read = None;
                w.rules_failed = false;
                w.existing = Some(detail.allow_rules.clone());
            }
            IntentStatus::Completed(_) | IntentStatus::Failed(_) => {
                w.rules_read = None;
                w.rules_failed = true;
            }
            IntentStatus::Queued | IntentStatus::Uncertain | IntentStatus::Conflict(_) => {}
        }
        true
    }

    /// Reads the live allow-rules of the session being changed.
    pub(crate) fn wizard_read_rules(&mut self) {
        let Some(Kind::Settings(session)) = self.catalog.wizard.as_ref().map(|w| w.kind) else {
            return;
        };
        let read = Intent::Read(ReadRequest::GetSession(session));
        let sent = self.sink.as_ref().map(|sink| sink.submit(read));
        if let Some(w) = self.catalog.wizard.as_mut() {
            w.rules_failed = !matches!(sent, Some(Ok(_)));
            w.rules_read = sent.and_then(Result::ok);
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
        let text = format!("hn-code stopped before the master answered. {UNSURE}");
        self.wizard_phase_failed(index, text);
    }
}
