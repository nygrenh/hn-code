//! Exact request bindings and acknowledged form state.
use crate::prelude::*;

use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, ItemKind, ReadRequest,
    Target,
};

use crate::app::{App, FlowResult};
use crate::form::{Failure, Submission};
use crate::form::{PhaseFailure, Recovery};
use crate::projects::ProfileChoice;

use super::{Job, Kind};

impl App {
    pub(crate) fn wizard_event(&mut self, event: &ClientEvent) -> bool {
        let ClientEvent::Intent { id, status, action } = event else {
            return false;
        };
        if self.wizard_read_event(*id, status) || self.wizard_cleanup_event(*id, status) {
            return true;
        }
        let Some(w) = self.layers.wizard_mut() else {
            return false;
        };
        let Some(binding) = w.binding().filter(|binding| binding.intent.id() == id) else {
            return false;
        };
        let Some(target) = w.frozen.as_ref().map(super::run::FrozenRequest::target) else {
            return false;
        };
        if action
            .as_ref()
            .is_some_and(|action| action.target != target)
        {
            return false;
        }
        let Some(submission) = w.submission.as_mut() else {
            return false;
        };
        let Some((&job, _)) = submission.current() else {
            return false;
        };
        match status {
            IntentStatus::Queued | IntentStatus::Conflict(_) => {}
            IntentStatus::Uncertain => {
                submission.mark_uncertain(&job, binding);
            }
            IntentStatus::Failed(failure) => {
                let replay = matches!(
                    failure,
                    IntentFailure::Timeout
                        | IntentFailure::ConnectionLost
                        | IntentFailure::Abandoned
                        | IntentFailure::UnexpectedResponse { .. }
                        | IntentFailure::MalformedResponse
                );
                let recovery = if replay {
                    Recovery::ReplayRequest
                } else {
                    w.frozen = None;
                    Recovery::Normal
                };
                let cause = PhaseFailure::Request(failure.clone(), recovery);
                submission.failed(&job, binding, Failure::Retry(cause));
            }
            IntentStatus::Completed(reply) => {
                let result = match (target, reply) {
                    (Target::Projects(master), IntentReply::Project(project, _))
                        if master == project.id.master() =>
                    {
                        Some(FlowResult::ProjectCreated(project.id))
                    }
                    (Target::Project(project), IntentReply::Session(row, _))
                        if project.master() == row.id.master() && project.id() == &row.project =>
                    {
                        w.created = Some(row.id);
                        None
                    }
                    (Target::Session(session), IntentReply::Enqueued(item, _))
                        if session.master() == item.id.master()
                            && item.kind == ItemKind::SetPolicy =>
                    {
                        None
                    }
                    (Target::Projects(_), IntentReply::Project(..))
                    | (Target::Project(_), IntentReply::Session(..))
                    | (Target::Session(_), IntentReply::Enqueued(..)) => return true,
                    _ => {
                        submission.failed(
                            &job,
                            binding,
                            Failure::Retry(PhaseFailure::UnexpectedReply),
                        );
                        return true;
                    }
                };
                if !submission.committed(&job, binding) {
                    return true;
                }
                let complete = submission.current().is_none();
                w.frozen = None;
                w.acknowledge();
                let created = w.created;
                if complete {
                    if self.complete_form(binding.owner, result)
                        && let Some(session) = created
                    {
                        self.onboarding_session_started();
                        self.switch_to(session);
                        self.open_active();
                    }
                } else {
                    self.wizard_run();
                }
            }
        }
        true
    }

    fn wizard_read_event(&mut self, id: IntentId, status: &IntentStatus) -> bool {
        let Some(w) = self
            .layers
            .wizard_mut()
            .filter(|w| w.rules_read == Some(id))
        else {
            return false;
        };
        let Kind::Settings(session) = w.kind else {
            return false;
        };
        match status {
            IntentStatus::Completed(IntentReply::SessionDetail(detail))
                if detail.row.id == session =>
            {
                let profile = detail.default_profile.map(|id| {
                    self.catalog
                        .offers
                        .get(&session.master())
                        .and_then(|offers| offers.profiles.iter().find(|row| *row.id.id() == id))
                        .map_or_else(
                            || ProfileChoice::Profile(id, "Current model".into()),
                            super::choice_of,
                        )
                });
                w.rules_read = None;
                w.rules_failed = false;
                w.existing = Some(detail.allow_rules.clone());
                w.inputs_mut().mode = detail.mode;
                w.inputs_mut().profile = profile;
                match detail.approval_timeout {
                    Some(timeout) => {
                        w.inputs_mut().wait = super::Wait::Seconds;
                        w.inputs_mut().wait_text = timeout.as_secs().to_string();
                    }
                    None => {
                        w.inputs_mut().wait = super::Wait::Never;
                        w.inputs_mut().wait_text.clear();
                    }
                }
                w.acknowledge();
            }
            IntentStatus::Completed(_) | IntentStatus::Failed(_) => {
                w.rules_read = None;
                w.rules_failed = true;
            }
            IntentStatus::Queued | IntentStatus::Uncertain | IntentStatus::Conflict(_) => {}
        }
        true
    }

    pub(crate) fn wizard_read_rules(&mut self) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        let Kind::Settings(session) = w.kind else {
            return;
        };
        if w.rules_read.is_some() || w.existing.is_some() {
            return;
        }
        let read = Intent::Read(ReadRequest::GetSession(session));
        let sent = self.sink.as_ref().map(|sink| sink.submit(read));
        w.rules_failed = !matches!(sent, Some(Ok(_)));
        w.rules_read = sent.and_then(Result::ok);
    }

    pub(crate) fn wizard_runtime_stopped(&mut self) {
        let Some(w) = self.layers.wizard_mut() else {
            return;
        };
        if w.cleanup.take().is_some() {
            w.cleanup_failed = true;
        }
        if w.rules_read.take().is_some() {
            w.rules_failed = true;
        }
        let Some(binding) = w.binding() else {
            return;
        };
        if let Some(submission) = w.submission.as_mut()
            && let Some((&job, _)) = submission.current()
        {
            submission.failed(&job, binding, Failure::Retry(PhaseFailure::AppStopped));
        }
    }
}
